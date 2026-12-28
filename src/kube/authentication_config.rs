//! Kubernetes AuthenticationConfiguration for JWT issuers and anonymous paths.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;

use super::cel::{self, Env, Program, Val, check::{Ty, Var}};
use super::rbac::UserInfo;
use super::token_auth::{AuthenticatedToken, Oidc, OidcConfig};

const MAX_FILE: usize = 256 * 1024;
const MAX_EXPRESSION: usize = 4096;
const MAX_RULES: usize = 32;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileConfig {
    api_version: String,
    kind: String,
    #[serde(default)]
    jwt: Vec<Jwt>,
    anonymous: Option<Anonymous>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Anonymous {
    enabled: bool,
    #[serde(default)]
    conditions: Vec<PathCondition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathCondition {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Jwt {
    issuer: Issuer,
    claim_mappings: Mappings,
    #[serde(default)]
    claim_validation_rules: Vec<ClaimRule>,
    #[serde(default)]
    user_validation_rules: Vec<UserRule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Issuer {
    url: String,
    discovery_url: Option<String>,
    certificate_authority: Option<String>,
    audiences: Vec<String>,
    audience_match_policy: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mappings {
    username: Mapping,
    groups: Option<Mapping>,
    uid: Option<Mapping>,
    #[serde(default)]
    extra: Vec<ExtraMapping>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    claim: Option<String>,
    expression: Option<String>,
    prefix: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExtraMapping {
    key: String,
    value_expression: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaimRule {
    claim: Option<String>,
    required_value: Option<String>,
    expression: Option<String>,
    #[serde(rename = "message")]
    _message: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserRule {
    expression: String,
    #[serde(rename = "message")]
    _message: Option<String>,
}

enum ValueMapping {
    Claim { key: String, prefix: String },
    Expression(Program),
}

type Validation = (Vec<(String, String)>, Vec<Program>);

pub(super) struct JwtAuthenticator {
    oidc: Oidc,
    username: ValueMapping,
    groups: Option<ValueMapping>,
    uid: Option<ValueMapping>,
    extra: Vec<(String, Program)>,
    validate_claims: Validation,
    validate_user: Vec<Program>,
    maps_email: bool,
}

pub(super) struct Active {
    issuers: HashMap<String, Arc<JwtAuthenticator>>,
    anonymous: Option<Anonymous>,
}

pub(super) struct Configuration {
    active: RwLock<Arc<Active>>,
    failed: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    checks: std::sync::atomic::AtomicUsize,
}

impl Configuration {
    pub(super) fn load(path: &Path) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            active: RwLock::new(Arc::new(Active::parse(&read_config(path)?)?)),
            failed: false.into(),
            #[cfg(test)]
            checks: Default::default(),
        }))
    }

    pub(super) fn snapshot(&self) -> Arc<Active> {
        self.active.read().unwrap().clone()
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) async fn follow(self: Arc<Self>, path: PathBuf) {
        let mut previous = None;
        use std::os::unix::fs::MetadataExt;
        use std::time::Duration;
        let mut stamp = None;
        let mut watch = crate::changes::Changes::file(&path);
        let mut targets = Vec::new();
        loop {
            let resolved = watch_targets(&path);
            if targets != resolved {
                targets = resolved;
                watch = crate::changes::Changes::files(
                    std::iter::once(path.as_path()).chain(targets.iter().map(PathBuf::as_path)),
                );
                // A link may have changed between resolution and subscription.
                continue;
            }
            #[cfg(test)]
            self.checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let metadata = std::fs::metadata(&path).ok();
            let current = metadata.as_ref().map(|m|
                (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec(), m.mtime(), m.mtime_nsec()));
            let safety = if targets.is_empty() && metadata.as_ref().is_some_and(|m| local_single_file(&path, m)) {
                Duration::from_secs(30)
            } else {
                Duration::from_secs(5)
            };
            if current.is_some() && stamp == current && previous.is_some() {
                watch.wait(Duration::from_secs(5), if self.failed() { Duration::from_secs(5) } else { safety }).await;
                continue;
            }
            stamp = current;
            let config = self.clone();
            let path = path.clone();
            if let Ok(bytes) = tokio::task::spawn_blocking(move || {
                let source = read_config(&path);
                if source.as_ref().is_ok_and(|source| previous.as_ref() == Some(source)) {
                    return previous;
                }
                let result = source.as_ref().map_err(|_| ()).and_then(|bytes| Active::parse(bytes).map_err(|_| ()));
                match result {
                    Ok(active) => {
                        *config.active.write().unwrap() = Arc::new(active);
                        config.failed.store(false, std::sync::atomic::Ordering::Relaxed);
                    }
                    Err(()) => {
                        if !config.failed.swap(true, std::sync::atomic::Ordering::Relaxed) {
                            eprintln!("apiserver: invalid authentication configuration reload; retaining the last valid configuration");
                        }
                    }
                }
                source.ok()
            }).await {
                previous = bytes;
            } else {
                previous = None;
            }
            watch.wait(Duration::from_secs(5), if self.failed() { Duration::from_secs(5) } else { safety }).await;
        }
    }
}

// A directory watch may miss writes through another hard link, a symlinked
// parent or a remote mount. Only relax the backstop for direct local files.
// Changes::wait always uses the short fallback when it cannot arm inotify.
#[cfg(target_os = "linux")]
fn local_single_file(path: &Path, metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    if !metadata.is_file() || metadata.nlink() != 1 || !path.is_absolute() {
        return false;
    }
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path is NUL-terminated and statfs initializes stat on success.
    let kind = unsafe {
        if libc::statfs(path.as_ptr(), stat.as_mut_ptr()) != 0 { return false; }
        stat.assume_init().f_type
    };
    [libc::EXT4_SUPER_MAGIC, libc::XFS_SUPER_MAGIC, libc::BTRFS_SUPER_MAGIC, libc::TMPFS_MAGIC, libc::OVERLAYFS_SUPER_MAGIC]
        .into_iter().any(|local| local as u64 == kind as u64)
}

#[cfg(not(target_os = "linux"))]
fn local_single_file(_: &Path, _: &std::fs::Metadata) -> bool { false }

// canonicalize() alone drops the target as soon as it is deleted. Follow
// the link names too, so creating the missing file wakes the reload task.
fn watch_targets(path: &Path) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    // Bound resolution even for cycles spelled with repeated ../ components.
    for _ in 0..40 {
        let link = targets.last().map_or(path, PathBuf::as_path);
        let Ok(destination) = link.read_link() else { break };
        let target = link.with_file_name(destination);
        if target == path || targets.contains(&target) { break; }
        targets.push(target);
    }
    if let Ok(resolved) = path.canonicalize()
        && resolved != path && !targets.contains(&resolved)
    {
        targets.push(resolved);
    }
    targets
}

fn read_config(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(path).with_context(|| format!("open authentication configuration {}", path.display()))?
        .take((MAX_FILE + 1) as u64).read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_FILE, "authentication configuration is too large");
    Ok(data)
}

impl Active {
    fn parse(data: &[u8]) -> Result<Self> {
        let file: FileConfig = serde_yaml::from_slice(data).map_err(|_| anyhow::anyhow!("invalid AuthenticationConfiguration YAML"))?;
        ensure!(file.api_version == "apiserver.config.k8s.io/v1beta1" && file.kind == "AuthenticationConfiguration",
            "expected apiserver.config.k8s.io/v1beta1 AuthenticationConfiguration");
        ensure!(file.jwt.len() <= 64, "too many JWT issuers");
        if let Some(anonymous) = &file.anonymous {
            ensure!(anonymous.enabled || anonymous.conditions.is_empty(), "disabled anonymous authentication cannot have conditions");
            ensure!(anonymous.conditions.iter().all(|condition| super::authn::is_public(&hyper::Method::GET, &condition.path)),
                "anonymous conditions must name supported public API endpoints");
        }
        let mut issuers = HashMap::new();
        let mut discovery = HashSet::new();
        for jwt in file.jwt {
            let url = jwt.issuer.url.clone();
            ensure!(url != super::sa_token::ISSUER && !issuers.contains_key(&url),
                "duplicate or reserved JWT issuer URL");
            if let Some(discovery_url) = &jwt.issuer.discovery_url {
                ensure!(valid_url(discovery_url) && discovery_url != &url && discovery.insert(discovery_url.clone()),
                    "invalid or duplicate issuer discovery URL");
            }
            issuers.insert(url, Arc::new(JwtAuthenticator::compile(jwt)?));
        }
        Ok(Self { issuers, anonymous: file.anonymous })
    }

    pub(super) fn issuer(&self, url: &str) -> Option<Arc<JwtAuthenticator>> {
        self.issuers.get(url).cloned()
    }

    pub(super) fn anonymous_allowed(&self, path: &str) -> bool {
        self.anonymous.as_ref().is_none_or(|anonymous| {
            anonymous.enabled && (anonymous.conditions.is_empty()
                || anonymous.conditions.iter().any(|condition| condition.path == path))
        })
    }
}

fn valid_url(url: &str) -> bool {
    url.parse::<hyper::Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https") && uri.authority().is_some_and(|authority| !authority.as_str().contains('@'))
        && uri.query().is_none() && !url.contains('#')
    })
}

fn compile(expression: &str, variable: &str, types: &[Ty]) -> Result<Program> {
    ensure!(expression.len() <= MAX_EXPRESSION, "authentication CEL expression is too long");
    let program = cel::compile(expression).map_err(anyhow::Error::msg).context("invalid authentication CEL expression")?;
    let vars = BTreeMap::from([(variable.to_owned(), Var { ty: Ty::Map(Box::new(Ty::Str), Box::new(Ty::Dyn)), decl: None })]);
    let checked = cel::check::check(&program, &vars).map_err(anyhow::Error::msg)?;
    ensure!(matches!(checked.result, Ty::Dyn) || types.iter().any(|ty| ty.name() == checked.result.name()), "invalid authentication CEL result type");
    Ok(program)
}

fn may_read_email(expr: &cel::Expr) -> bool {
    use cel::Kind;
    let is_claims = |expr: &cel::Expr| matches!(&expr.kind, Kind::Ident(name) if name == "claims");
    // A bare map can flow through calls, comprehensions or aliases. Treat it
    // and dynamic keys as potential email accesses.
    match &expr.kind {
        Kind::Ident(name) => name == "claims",
        Kind::Lit(_) => false,
        Kind::Select { operand, field, .. } if is_claims(operand) => field == "email",
        Kind::Select { operand, .. } => may_read_email(operand),
        Kind::Index { operand, index, .. } if is_claims(operand) => {
            !matches!(&index.kind, Kind::Lit(Val::Str(key)) if key != "email")
        }
        Kind::Index { operand, index, .. } => may_read_email(operand) || may_read_email(index),
        Kind::Call { target, args, .. } => target.as_deref().is_some_and(may_read_email) || args.iter().any(may_read_email),
        Kind::List(values) => values.iter().any(may_read_email),
        Kind::Map(entries) => entries.iter().any(|(key, value)| may_read_email(key) || may_read_email(value)),
        Kind::Object { fields, .. } => fields.iter().any(|(_, _, value)| may_read_email(value)),
        Kind::Unary(_, value) => may_read_email(value),
        Kind::Binary(_, left, right) => may_read_email(left) || may_read_email(right),
        Kind::Cond(test, yes, no) => [test, yes, no].into_iter().any(|expr| may_read_email(expr)),
        Kind::Comp(comp) => may_read_email(&comp.range) || comp.args.iter().any(may_read_email),
        Kind::Bind { init, result, .. } => may_read_email(init) || may_read_email(result),
    }
}

impl ValueMapping {
    fn compile(mapping: Mapping, types: &[Ty]) -> Result<Self> {
        match (mapping.claim, mapping.expression, mapping.prefix) {
            (Some(key), None, prefix) if !key.is_empty() => Ok(Self::Claim { key, prefix: prefix.unwrap_or_default() }),
            (None, Some(expression), None) => Ok(Self::Expression(compile(&expression, "claims", types)?)),
            _ => anyhow::bail!("an identity mapping needs exactly one claim or CEL expression"),
        }
    }

    fn may_read_email(&self) -> bool {
        match self {
            Self::Claim { key, .. } => key == "email",
            Self::Expression(program) => may_read_email(&program.root),
        }
    }

    fn resolve(&self, claims: &Value, env: &mut Env<'_>, budget: &mut u64) -> Result<Val, String> {
        match self {
            Self::Expression(program) => env.eval_budgeted(program, budget),
            Self::Claim { key, prefix } => {
                let prefix = |value| match value {
                    Val::Str(value) => Val::Str(format!("{prefix}{value}")),
                    value => value,
                };
                Ok(match claims.get(key).map(Val::from_json).unwrap_or(Val::Null) {
                    Val::List(values) => Val::List(values.into_iter().map(prefix).collect()),
                    value => prefix(value),
                })
            }
        }
    }
}

impl JwtAuthenticator {
    fn compile(jwt: Jwt) -> Result<Self> {
        let issuer = jwt.issuer;
        ensure!(valid_url(&issuer.url), "JWT issuer must be an HTTPS URL");
        ensure!(!issuer.audiences.is_empty() && issuer.audiences.iter().all(|a| !a.is_empty()),
            "JWT issuers require nonempty audiences");
        ensure!(issuer.audiences.iter().collect::<HashSet<_>>().len() == issuer.audiences.len(),
            "JWT issuer audiences must be unique");
        ensure!(match issuer.audience_match_policy.as_deref() {
            Some("MatchAny") => true,
            None => issuer.audiences.len() == 1,
            _ => false,
        }, "multiple JWT audiences require audienceMatchPolicy MatchAny");
        ensure!(jwt.claim_validation_rules.len() <= MAX_RULES && jwt.user_validation_rules.len() <= MAX_RULES
            && jwt.claim_mappings.extra.len() <= MAX_RULES, "too many authentication rules");
        let mut required = Vec::new();
        let mut claim_rules = Vec::new();
        for rule in jwt.claim_validation_rules {
            match (rule.claim, rule.required_value, rule.expression) {
                (Some(key), Some(value), None) if !key.is_empty() => required.push((key, value)),
                (None, None, Some(expression)) => claim_rules.push(compile(&expression, "claims", &[Ty::Bool])?),
                _ => anyhow::bail!("invalid JWT claim validation rule"),
            }
        }
        let user_rules = jwt.user_validation_rules.into_iter()
            .map(|rule| compile(&rule.expression, "user", &[Ty::Bool])).collect::<Result<_>>()?;
        let mappings = jwt.claim_mappings;
        ensure!(mappings.username.claim.is_none() || mappings.username.prefix.is_some(),
            "JWT username claim mappings require an explicit prefix");
        ensure!(mappings.groups.as_ref().is_none_or(|mapping| mapping.claim.is_none() || mapping.prefix.is_some()),
            "JWT group claim mappings require an explicit prefix");
        ensure!(mappings.uid.as_ref().is_none_or(|mapping| mapping.prefix.is_none()),
            "JWT UID mappings do not support prefixes");
        let many = [Ty::Str, Ty::List(Box::new(Ty::Str)), Ty::List(Box::new(Ty::Dyn))];
        let mut keys = HashSet::new();
        let extra: Vec<(String, Program)> = mappings.extra.into_iter().map(|extra| {
            let key = extra.key;
            ensure!(key.split_once('/').is_some_and(|(prefix, suffix)| !prefix.is_empty() && !suffix.is_empty()
                && prefix != "kubernetes.io" && prefix != "k8s.io" && !prefix.ends_with(".kubernetes.io") && !prefix.ends_with(".k8s.io"))
                && key == key.to_ascii_lowercase() && keys.insert(key.clone()), "invalid or duplicate JWT extra key");
            Ok((key, compile(&extra.value_expression, "claims", &many)?))
        }).collect::<Result<_>>()?;
        let mut config = OidcConfig::new(&issuer.url, &issuer.audiences[0]);
        config.signing_algs = super::token_auth::SUPPORTED_ALGS.iter().map(|a| (*a).to_owned()).collect();
        let oidc = Oidc::structured(config, issuer.audiences, issuer.certificate_authority, issuer.discovery_url)?;
        let username = ValueMapping::compile(mappings.username, &[Ty::Str])?;
        let groups = mappings.groups.map(|mapping| ValueMapping::compile(mapping, &many)).transpose()?;
        let uid = mappings.uid.map(|mapping| ValueMapping::compile(mapping, &[Ty::Str])).transpose()?;
        let maps_email = [&username].into_iter().chain(groups.as_ref()).chain(uid.as_ref()).any(ValueMapping::may_read_email)
            || extra.iter().any(|(_, program)| may_read_email(&program.root));
        Ok(Self {
            oidc, username, groups, uid, maps_email,
            extra,
            validate_claims: (required, claim_rules),
            validate_user: user_rules,
        })
    }

    pub(super) async fn authenticate(&self, token: &str, wanted: Option<&[&str]>) -> Result<AuthenticatedToken, String> {
        let claims = self.oidc.verified_claims(token).await?;
        self.oidc.check_claims(&claims, super::token_auth::now())?;
        let audiences = self.oidc.matched_audiences(&claims, wanted);
        if audiences.is_empty() {
            return Err("JWT is not valid for the requested audiences".into());
        }
        Ok(AuthenticatedToken { user: self.map_identity(&claims)?, audiences })
    }

    fn map_identity(&self, claims: &Value) -> Result<UserInfo, String> {
        for (key, value) in &self.validate_claims.0 {
            if claims.get(key).and_then(Value::as_str) != Some(value) {
                return Err("JWT required claim mismatch".into());
            }
        }
        let mut env = Env { vars: BTreeMap::from([("claims".into(), Val::from_json(claims))]), ..Default::default() };
        let mut budget = cel::eval::MATCH_BUDGET;
        for rule in &self.validate_claims.1 {
            if !matches!(env.eval_budgeted(rule, &mut budget), Ok(Val::Bool(true))) {
                return Err("JWT claim validation failed".into());
            }
        }
        if self.maps_email && claims.get("email").is_some_and(|email| !email.is_null())
            && claims.get("email_verified") != Some(&Value::Bool(true))
        {
            return Err("JWT email is not verified".into());
        }
        let mut resolve = |mapping: &ValueMapping| mapping.resolve(claims, &mut env, &mut budget);
        let Val::Str(username) = resolve(&self.username)? else {
            return Err("JWT username must be a string".into());
        };
        if username.is_empty() || username.starts_with("system:") {
            return Err("JWT username is empty or reserved".into());
        }
        let uid = match self.uid.as_ref().map(&mut resolve).transpose()? {
            Some(Val::Str(uid)) => uid,
            None => String::new(),
            _ => return Err("JWT UID must be a string".into()),
        };
        let groups = strings(self.groups.as_ref().map(&mut resolve).transpose()?.unwrap_or(Val::Null))?;
        if groups.iter().any(|group| group.starts_with("system:")) {
            return Err("JWT group is reserved".into());
        }
        let mut extra = BTreeMap::new();
        for (key, expression) in &self.extra {
            let values = strings(env.eval_budgeted(expression, &mut budget)?)?;
            if !values.is_empty() {
                extra.insert(key.to_owned(), values);
            }
        }
        let user = UserInfo { username, uid, groups, extra, ..Default::default() };
        let mapped = serde_json::json!({
            "username": user.username, "uid": user.uid, "groups": user.groups, "extra": user.extra,
        });
        let mut env = Env { vars: BTreeMap::from([("user".into(), Val::from_json(&mapped))]), ..Default::default() };
        for rule in &self.validate_user {
            if !matches!(env.eval_budgeted(rule, &mut budget), Ok(Val::Bool(true))) {
                return Err("JWT user validation failed".into());
            }
        }
        Ok(user.authenticated())
    }
}

fn strings(value: Val) -> Result<Vec<String>, String> {
    match value {
        Val::Null => Ok(Vec::new()),
        Val::Str(value) => Ok(vec![value]),
        Val::List(values) => values.into_iter().map(|value| match value {
            Val::Str(value) => Ok(value),
            _ => Err("JWT mapping must return strings".into()),
        }).collect(),
        _ => Err("JWT mapping must return a string or list of strings".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn spec18_quiet_auth() -> Result<()> {
        use std::sync::atomic::Ordering;
        use std::time::Duration;
        let dir = tempfile::tempdir()?;
        let path = dir.path().canonicalize()?.join("auth.yaml");
        let yaml = "apiVersion: apiserver.config.k8s.io/v1beta1\nkind: AuthenticationConfiguration\nanonymous:\n  enabled: true\n";
        std::fs::write(&path, yaml)?;
        let config = Configuration::load(&path)?;
        let task = tokio::spawn(config.clone().follow(path.clone()));
        tokio::time::timeout(Duration::from_secs(2), async {
            while config.checks.load(Ordering::Relaxed) == 0 { tokio::task::yield_now().await; }
        }).await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        config.checks.store(0, Ordering::Relaxed);
        tokio::time::sleep(crate::kube::agent::quiet_tests::window()).await;
        let checks = config.checks.load(Ordering::Relaxed);
        let start = std::time::Instant::now();
        let next = path.with_extension("next");
        std::fs::write(&next, yaml.replace("true", "false"))?;
        std::fs::rename(next, &path)?;
        tokio::time::timeout(Duration::from_secs(6), async {
            while config.snapshot().anonymous.as_ref().unwrap().enabled {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }).await?;
        println!("spec18-quiet {}", json!({"case":"auth","metadata_checks":checks,"reload_us":start.elapsed().as_micros()}));
        task.abort();
        Ok(())
    }

    #[test]
    fn authentication_reload_keeps_fast_checks_for_hard_links_and_relative_paths() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().canonicalize()?.join("auth.yaml");
        std::fs::write(&path, "test")?;
        assert!(!local_single_file(Path::new("auth.yaml"), &path.metadata()?));
        std::fs::hard_link(&path, path.with_extension("other"))?;
        assert!(!local_single_file(&path, &path.metadata()?));
        Ok(())
    }

    #[test]
    fn reload_watches_the_missing_target_of_a_relative_link_chain() -> Result<()> {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let config = root.join("auth.yaml");
        let current = root.join("current");
        let target = root.join("policy.yaml");
        symlink("current", &config)?;
        symlink(&target, &current)?;
        std::fs::write(&target, "first")?;
        let expected = vec![current.clone(), target.clone()];
        assert_eq!(watch_targets(&config), expected);
        std::fs::remove_file(&target)?;
        assert_eq!(watch_targets(&config), expected);
        std::fs::remove_file(&current)?;
        symlink("auth.yaml", &current)?;
        assert_eq!(watch_targets(&config), [current]);
        Ok(())
    }

    #[test]
    fn issuer_mappings_cannot_create_admin_groups_and_see_complete_user_fields() {
        let active = Active::parse(br#"
apiVersion: apiserver.config.k8s.io/v1beta1
kind: AuthenticationConfiguration
jwt:
- issuer:
    url: https://issuer.example
    audiences: [cli, extension]
    audienceMatchPolicy: MatchAny
  claimMappings:
    username: {expression: '"external:" + claims.sub'}
    groups: {claim: groups, prefix: ''}
  userValidationRules:
  - expression: "user.uid == '' && size(user.extra) == 0"
"#).unwrap();
        let issuer = active.issuer("https://issuer.example").unwrap();
        let claims = json!({"sub": "alice", "groups": ["operators"], "aud": ["cli", "other"], "email": "ignored@example.test"});
        let user = issuer.map_identity(&claims).unwrap();
        assert_eq!(user.username, "external:alice");
        assert_eq!(issuer.oidc.matched_audiences(&claims, Some(&["other", "cli"])), ["cli"]);
        assert!(issuer.oidc.matched_audiences(&claims, Some(&["other", "extension"])).is_empty());
        assert!(issuer.map_identity(&json!({
            "sub": "alice", "groups": [crate::kube::tls::ADMIN_GROUP],
        })).is_err());
    }
}
