//! A Common Expression Language (CEL) implementation for the expressions
//! Kubernetes evaluates: ValidatingAdmissionPolicy and webhook
//! `matchConditions` (untyped, see [`compile`]) and CRD
//! `x-kubernetes-validations` rules (type-checked against the schema and
//! cost-estimated like the real API server, see [`check`] and [`cost`]).
//!
//! - [`parse`]: lexer and parser, with the source positions cel-go reports
//!   and the standard macros (`has`, `all`, `exists`, `exists_one`, `map`,
//!   `filter`), the two-variable comprehensions (`all(i, v, p)`,
//!   `transformList`, `transformMap`, ...) and optional syntax (`a.?b`,
//!   `m[?k]`).
//! - [`eval`]: the interpreter and the function library: the standard
//!   functions, the cel-go string extensions, and the Kubernetes libraries
//!   (lists, regex, URLs, quantities, semantic versions, IPs and CIDRs, sets,
//!   named formats, optionals, timestamps and durations).
//! - [`check`]: static type checking against declared variable types.
//! - [`cost`]: cel-go's static cost estimate with the Kubernetes size
//!   estimator, which decides whether a CRD rule is admitted.

pub(super) mod authz;
pub mod check;
pub mod cost;
pub mod eval;
pub mod lib;
pub mod parse;

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use serde_json::Value as Json;

pub use eval::Env;
pub use parse::{Expr, Kind, Program};

/// A runtime value.
#[derive(Debug, Clone)]
pub enum Val {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Double(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Val>),
    Map(BTreeMap<String, Val>),
    Object(String, BTreeMap<String, Val>),
    /// A map that returns a default value on lookup (`m[k]` / `m.k`) for
    /// missing keys. `has(m.k)` is true for every field, because the CEL
    /// domain mapper reports that default as found. Membership (`k in m`),
    /// `size()`, and comprehensions stay scoped to the present keys. The
    /// default value is an ordinary map, so a nested `has()` still sees
    /// only keys that are really there. Used for DRA `device.attributes`
    /// and `device.capacity` domain maps.
    DefaultMap(BTreeMap<String, Val>, Box<Val>),
    /// Lazily evaluated admission policy fields supplied by the environment.
    Variables,
    Authz(Box<authz::Value>),
    /// Nanoseconds.
    Duration(i64),
    Timestamp(chrono::DateTime<chrono::Utc>),
    Optional(Option<Box<Val>>),
    /// A type value (`type(x)`, `int`, `string`, ...), by name.
    Type(String),
    Quantity(lib::Quantity),
    Semver(lib::Semver),
    Url(lib::Url),
    Ip(std::net::IpAddr),
    Cidr(std::net::IpAddr, u8),
    Format(String),
}

impl PartialEq for Val {
    fn eq(&self, other: &Val) -> bool {
        eval::equal(self, other)
    }
}

impl Val {
    /// A value from JSON without a schema (admission policies).
    pub fn from_json(v: &Json) -> Val {
        match v {
            Json::Null => Val::Null,
            Json::Bool(b) => Val::Bool(*b),
            Json::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
                (Some(i), _, _) => Val::Int(i),
                (None, Some(u), _) => Val::Uint(u),
                (_, _, Some(f)) => Val::Double(f),
                _ => Val::Null,
            },
            Json::String(s) => Val::Str(s.clone()),
            Json::Array(a) => Val::List(a.iter().map(Val::from_json).collect()),
            Json::Object(m) => Val::Map(m.iter().map(|(k, v)| (k.clone(), Val::from_json(v))).collect()),
        }
    }

    pub fn type_name(&self) -> String {
        match self {
            Val::Null => "null_type".into(),
            Val::Bool(_) => "bool".into(),
            Val::Int(_) => "int".into(),
            Val::Uint(_) => "uint".into(),
            Val::Double(_) => "double".into(),
            Val::Str(_) => "string".into(),
            Val::Bytes(_) => "bytes".into(),
            Val::List(_) => "list".into(),
            Val::Map(_) | Val::DefaultMap(..) => "map".into(),
            Val::Object(name, _) => name.clone(),
            Val::Variables => "variables".into(),
            Val::Authz(value) => value.kind().name(),
            Val::Duration(_) => "google.protobuf.Duration".into(),
            Val::Timestamp(_) => "google.protobuf.Timestamp".into(),
            Val::Optional(_) => "optional_type".into(),
            Val::Type(_) => "type".into(),
            Val::Quantity(_) => "kubernetes.Quantity".into(),
            Val::Semver(_) => "kubernetes.Semver".into(),
            Val::Url(_) => "kubernetes.URL".into(),
            Val::Ip(_) => "net.IP".into(),
            Val::Cidr(..) => "net.CIDR".into(),
            Val::Format(_) => "kubernetes.NamedFormat".into(),
        }
    }
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Val::Null => write!(f, "null"),
            Val::Bool(b) => write!(f, "{b}"),
            Val::Int(i) => write!(f, "{i}"),
            Val::Uint(u) => write!(f, "{u}"),
            Val::Double(d) => write!(f, "{}", eval::format_double(*d)),
            Val::Str(s) => write!(f, "{s}"),
            Val::Bytes(b) => write!(f, "{}", String::from_utf8_lossy(b)),
            Val::List(l) => {
                write!(f, "[")?;
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, "]")
            }
            Val::Map(m) | Val::DefaultMap(m, _) | Val::Object(_, m) => {
                write!(f, "{{")?;
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                write!(f, "}}")
            }
            Val::Variables => write!(f, "variables"),
            Val::Authz(value) => write!(f, "{}", value.kind().name()),
            Val::Duration(d) => write!(f, "{}", eval::duration_string(*d)),
            Val::Timestamp(t) => write!(f, "{}", eval::timestamp_string(t)),
            Val::Optional(None) => write!(f, "optional.none()"),
            Val::Optional(Some(v)) => write!(f, "optional.of({v})"),
            Val::Type(t) => write!(f, "{t}"),
            Val::Quantity(q) => write!(f, "{}", q.raw),
            Val::Semver(v) => write!(f, "{v}"),
            Val::Url(u) => write!(f, "{}", u.raw),
            Val::Ip(ip) => write!(f, "{ip}"),
            Val::Cidr(ip, bits) => write!(f, "{ip}/{bits}"),
            Val::Format(n) => write!(f, "{n}"),
        }
    }
}

/// Parse an expression for untyped evaluation. Syntax errors only.
pub fn compile(src: &str) -> Result<Program, String> {
    parse::parse(src).map_err(|e| e.render(src))
}

/// Result required of an admission expression.
#[derive(Clone, Copy)]
pub enum AdmissionResult {
    /// Validations and match conditions.
    Bool,
    /// `messageExpression`.
    String,
    ApplyConfiguration,
    JsonPatch,
    /// Variables, and evaluation of an expression already stored.
    Any,
}

/// Optional declarations vary by admission expression site.
#[derive(Clone, Copy)]
pub struct AdmissionEnv<'a> {
    pub params: bool,
    pub variables: Option<&'a BTreeMap<String, check::Ty>>,
}

fn admission_object(name: &str, fields: impl IntoIterator<Item = (String, check::Ty)>) -> check::Var {
    use check::{Decl, DeclKind};
    let fields = fields.into_iter().map(|(name, ty)| {
        let decl = Rc::new(Decl {
            name: ty.name(),
            kind: DeclKind::Scalar(ty),
            max_elements: check::MAX_REQUEST_SIZE_BYTES as u64,
            min_size: 1,
        });
        (name, decl)
    }).collect();
    let decl = Rc::new(Decl { name: name.into(), kind: DeclKind::Object(fields), max_elements: 0, min_size: 1 });
    check::Var { ty: decl.ty(), decl: Some(decl) }
}

fn admission_request() -> check::Var {
    use check::Ty::*;
    let object = |name, fields: &[(&str, check::Ty)]| {
        admission_object(name, fields.iter().map(|(key, ty)| (key.to_string(), ty.clone())))
    };
    let kind = object("kubernetes.GroupVersionKind", &[("group", Str), ("version", Str), ("kind", Str)]).ty;
    let resource = object("kubernetes.GroupVersionResource", &[("group", Str), ("version", Str), ("resource", Str)]).ty;
    let user = object("kubernetes.UserInfo", &[
        ("username", Str), ("uid", Str), ("groups", List(Box::new(Str))),
        ("extra", Map(Box::new(Str), Box::new(List(Box::new(Str))))),
    ]).ty;
    object("kubernetes.AdmissionRequest", &[
        ("kind", kind.clone()), ("requestKind", kind), ("resource", resource.clone()), ("requestResource", resource),
        ("subResource", Str), ("requestSubResource", Str), ("name", Str), ("namespace", Str),
        ("operation", Str), ("userInfo", user), ("dryRun", Bool), ("options", Dyn),
    ])
}

fn admission_namespace() -> check::Var {
    use check::Ty::*;
    let object = |name, fields: &[(&str, check::Ty)]| {
        admission_object(name, fields.iter().map(|(key, ty)| (key.to_string(), ty.clone())))
    };
    let strings = List(Box::new(Str));
    let labels = Map(Box::new(Str), Box::new(Str));
    let metadata = object("kubernetes.NamespaceMetadata", &[
        ("name", Str), ("generateName", Str), ("namespace", Str),
        ("labels", labels.clone()), ("annotations", labels), ("UID", Str),
        ("creationTimestamp", Timestamp), ("deletionTimestamp", Timestamp),
        ("deletionGracePeriodSeconds", Int), ("generation", Int), ("resourceVersion", Str),
        ("finalizers", strings.clone()),
    ]).ty;
    let spec = object("kubernetes.NamespaceSpec", &[("finalizers", strings)]).ty;
    let condition = object("kubernetes.NamespaceCondition", &[
        ("status", Str), ("type", Str), ("lastTransitionTime", Timestamp), ("message", Str), ("reason", Str),
    ]).ty;
    let status = object("kubernetes.NamespaceStatus", &[("phase", Str), ("conditions", List(Box::new(condition)))]).ty;
    object("kubernetes.Namespace", &[("metadata", metadata), ("spec", spec), ("status", status)])
}

pub fn compile_admission(src: &str, semver: check::SemverLib, result: AdmissionResult, env: AdmissionEnv<'_>) -> Result<(Program, check::Ty), String> {
    compile_with_types(src, semver, result, env, None, None)
}

/// Policy status can narrow object and params to one concrete resource
/// schema. Admission itself must still compile with dynamic objects.
pub(super) fn compile_with_types(
    src: &str, semver: check::SemverLib, result: AdmissionResult, env: AdmissionEnv<'_>,
    object: Option<&check::Var>, params: Option<&check::Var>,
) -> Result<(Program, check::Ty), String> {
    use check::{Ty, Var};

    let patches = matches!(result, AdmissionResult::ApplyConfiguration | AdmissionResult::JsonPatch);
    let program = if patches { parse::parse_patch(src) } else { parse::parse(src) }.map_err(|e| e.render(src))?;
    let mut vars = BTreeMap::new();
    for name in ["object", "oldObject"] {
        vars.insert(name.into(), object.cloned().unwrap_or(Var { ty: Ty::Dyn, decl: None }));
    }
    if !matches!(result, AdmissionResult::String) {
        vars.insert("authorizer".into(), Var { ty: Ty::Authz(authz::Kind::Authorizer), decl: None });
    }
    if env.params {
        vars.insert("params".into(), params.cloned().unwrap_or(Var { ty: Ty::Dyn, decl: None }));
    }
    vars.insert("request".into(), admission_request());
    vars.insert("namespaceObject".into(), admission_namespace());
    if let Some(fields) = env.variables {
        vars.insert("variables".into(), admission_object("variables", fields.clone()));
    }
    let checked = check::check_with(&program, &vars, semver)?;
    let ok = match result {
        AdmissionResult::Any => true,
        AdmissionResult::Bool => matches!(checked.result, Ty::Bool),
        AdmissionResult::String => matches!(checked.result, Ty::Str),
        AdmissionResult::ApplyConfiguration => checked.result.name() == "Object",
        AdmissionResult::JsonPatch => matches!(&checked.result, Ty::List(item) if matches!(**item, Ty::Dyn) || item.name() == "JSONPatch"),
    };
    if !ok {
        let want = match result {
            AdmissionResult::Bool => "bool",
            AdmissionResult::String => "string",
            AdmissionResult::Any => "dyn",
            AdmissionResult::ApplyConfiguration => "Object",
            AdmissionResult::JsonPatch => "list(JSONPatch)",
        };
        return Err(format!("must evaluate to {want} but got {}", checked.result.name()));
    }
    Ok((program, checked.result))
}

#[cfg(test)]
mod tests;
