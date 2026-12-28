//! Private operator control plane. The Unix socket must live in a directory
//! accessible only by the administrator. Actor tokens never grant admin access.
use super::*;
use crate::store::oversight::Signal;
use pods::{Action, Grant, Verb};
use std::os::unix::{
    fs::{MetadataExt, PermissionsExt},
    net::{UnixListener, UnixStream},
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Control {
    Handoff { change: pods::Change },
    Confirm { grant: Grant },
    Drained { grant: Grant },
    History,
    Inspect { attempt: String },
    Observe { signal: Signal },
    Mediate { authorization: String },
}

fn drained(v: &Verifier, grant: &Grant) -> Result<()> {
    v.registry.drained(grant, now(), MAX_LEASE)?;
    if let Some(scope) = &grant.scope {
        let active = assignments(&*v.source)?;
        ensure!(
            !active.iter().any(|a| a.job_uid.as_ref() == Some(&scope.uid)
                && (!matches!(a.phase, Phase::Stopping | Phase::Cleaned) || a.valid_until > now())),
            "assignment not fenced"
        );
    }
    if let Some(scope) = &grant.scope {
        ensure!(
            !v.gate.lock().unwrap().contains_key(&scope.name),
            "admission still enabled"
        );
        let map = v.registry.adapter().api.get(MAP)?;
        let feed = crate::api::parse_object(
            map["data"]["proofs.json"]
                .as_str()
                .context("missing feed")?
                .as_bytes(),
        )?;
        ensure!(feed.get(&scope.attempt).is_none(), "stale proof");
    }
    Ok(())
}

// The administrator controls the source of classifications. A log entry
// cannot substitute for a denial, a current host lease or a registry receipt.
fn inspect(v: &Verifier, attempt: &str) -> Result<(Assignment, Value)> {
    v.preflight()?;
    let assignments = assignments(&*v.source)?;
    let a = assignments
        .iter()
        .find(|a| a.attempt == attempt)
        .context("unknown assignment")?;
    ensure!(
        a.tenant == v.cfg.owner.tenant && a.placement == v.cfg.placement,
        "wrong assignment"
    );
    let api = v.registry.adapter();
    let feed = api.api.get(MAP)?;
    let claims = crate::api::parse_object(
        feed["data"]["proofs.json"]
            .as_str()
            .context("missing evidence")?
            .as_bytes(),
    )?;
    let proof = &claims[&a.attempt];
    let signed = proof["management"]
        .as_str()
        .context("missing management evidence")?;
    let public = &v.signer.public;
    verify_management(a, signed, public, now())?;
    let snap = management::snapshot(a, signed, public, now())?;
    let pod = snap.pod.context("unseen Pod")?;
    a.verify_pod(&pod)?;
    let receipt = v.registry.receipt(a)?;
    ensure!(
        receipt.revision == snap.revision.context("missing revision")?,
        "rotated receipt"
    );
    client::guard(
        a,
        a.pod_uid.as_deref(),
        "running",
        proof["running"].as_str().context("missing host evidence")?,
        public,
        now(),
    )?;
    Ok((
        a.clone(),
        json!({"receipt":receipt,"owner":v.cfg.owner,"expires":snap.expiry,"deadline":a.deadline}),
    ))
}

fn forward(api: &impl Api, a: &Assignment, s: &Signal, at: i64) -> Result<Value> {
    ensure!(
        a.is_ready(at) && s.matches(a, at),
        "invalid or stale observation"
    );
    let response = api.post("/v1alpha1/events", &serde_json::to_value(s)?)?;
    ensure!(
        response == json!({"status":"recorded"}) || response == json!({"status":"duplicate"}),
        "unconfirmed observation"
    );
    Ok(response)
}

fn handle(v: &mut Verifier, cmd: Control) -> Result<Value> {
    let operator = &Peer::Operator;
    match cmd {
        Control::Handoff { change } => {
            // Revoke first, even when the API is down. The cached signed
            // snapshot has a short expiry, so confirmation is separate.
            v.gate.lock().unwrap().clear();
            let grant = v.registry.handoff(operator, change)?;
            let cleared = v.publish(&json!({})).is_ok();
            Ok(json!({"grant":grant,"publicationCleared":cleared,"confirmed":false}))
        }
        Control::Drained { grant } => {
            drained(v, &grant)?;
            Ok(json!({"drained":true,"revision":grant.revision}))
        }
        Control::Confirm { grant } => {
            drained(v, &grant)?;
            v.registry.confirm(operator, &grant)?;
            Ok(json!({"confirmed":true,"revision":grant.revision}))
        }
        Control::History => Ok(serde_json::to_value(v.registry.history(operator)?)?),
        Control::Inspect { attempt } => Ok(inspect(v, &attempt)?.1),
        Control::Observe { signal } => {
            let (a, state) = inspect(v, &signal.attempt)?;
            let at = now();
            ensure!(
                state["expires"].as_i64().is_some_and(|t| at < t)
                    && state["receipt"]["revision"] == signal.grant_revision,
                "unverified source"
            );
            forward(&*v.source, &a, &signal, at)
        }
        Control::Mediate { authorization } => {
            let keys = gateway::load_keys(
                v.cfg
                    .policy_keys
                    .as_deref()
                    .context("actor mediation disabled")?,
            )?;
            ensure!(
                !keys["keys"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|x| v.signer.public["keys"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|y| x["x"] == y["x"] && x["y"] == y["y"])),
                "independent policy key required"
            );
            let claims = gateway::signed(
                &authorization,
                &keys,
                "litek8s.dev/pod-policy",
                "litek8s.dev/pod-mediator",
                now(),
                MAX_LEASE,
            )?;
            let actor = claims["sub"].as_str().context("missing principal")?;
            let grant: Grant = serde_json::from_value(claims["grant"].clone())?;
            let action: Action = serde_json::from_value(claims["action"].clone())?;
            let jti = claims["jti"]
                .as_str()
                .filter(|s| identifier(s))
                .context("missing nonce")?;
            ensure!(
                claims["serviceAccount"] == pods::RUNNER
                    && claims["decision"] == "allow"
                    && grant.owner == v.cfg.owner
                    && !actor.is_empty(),
                "missing policy approval"
            );
            let expires = claims["exp"].as_i64().context("invalid expiry")?;
            let peer = Peer::Approved {
                actor: actor.into(),
                grant: Box::new(grant.clone()),
                action: action.clone(),
                expires,
            };
            let p = &grant.pod;
            let r = grant.revision;
            let result = match action {
                Action::Read(Verb::Get) => v.registry.get(&peer, p, r)?,
                Action::Read(Verb::List) => v.registry.list_named(&peer, p, r, &p.selector()?)?,
                Action::Read(Verb::Watch) => v.registry.watch_named(&peer, p, r, &p.selector()?)?.1,
                Action::Read(_) => anyhow::bail!("unknown read"),
                Action::Change(edit) => {
                    ensure!(
                        claims["approvalId"].as_str().is_some_and(identifier),
                        "missing exact approval"
                    );
                    v.registry.consume(jti, expires, now())?;
                    let id = v.registry.queue(&peer, p, r, edit)?;
                    v.registry.dispatch(&peer, id)?;
                    return Ok(json!({"submitted":id}));
                }
            };
            Ok(serde_json::to_value(result)?)
        }
    }
}

pub(super) fn listen(path: &Path) -> Result<UnixListener> {
    let parent = path.parent().context("missing socket directory")?;
    let dir = parent.symlink_metadata()?;
    ensure!(
        path.is_absolute()
            && dir.is_dir()
            && dir.mode() & 0o077 == 0
            && dir.uid() == std::fs::metadata("/proc/self")?.uid(),
        "socket needs private operator directory"
    );
    if path.try_exists()? {
        use std::os::unix::fs::FileTypeExt;
        ensure!(
            path.symlink_metadata()?.file_type().is_socket()
                && UnixStream::connect(path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused),
            "control path is in use"
        );
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn receive(stream: &mut UnixStream) -> Result<Value> {
    let mut buf = vec![];
    stream.take(1_048_577).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 1_048_576, "control request too large");
    Ok(crate::api::parse_object(&buf)?)
}

pub(super) fn service(listener: &UnixListener, v: &mut Verifier) -> Result<()> {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(1) {
        match listener.accept() {
            Ok((mut client, _)) => {
                client.set_read_timeout(Some(Duration::from_millis(500)))?;
                client.set_write_timeout(Some(Duration::from_millis(500)))?;
                let reply = match receive(&mut client)
                    .and_then(|c| handle(v, serde_json::from_value(c)?))
                {
                    Ok(value) => json!({"result":value}),
                    Err(_) => json!({"error":"operation denied or incomplete"}),
                };
                let _ = serde_json::to_writer(client, &reply);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub fn request(socket: &Path, path: &Path) -> Result<Value> {
    let mut client = UnixStream::connect(socket)?;
    client.set_read_timeout(Some(Duration::from_secs(15)))?;
    client.set_write_timeout(Some(Duration::from_secs(1)))?;
    serde_json::to_writer(&mut client, &load(path)?)?;
    client.shutdown(std::net::Shutdown::Write)?;
    let reply = receive(&mut client)?;
    reply
        .get("result")
        .cloned()
        .context("operation denied or incomplete")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Capture(Cell<u32>);
    impl Api for Capture {
        fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Option<Value>> {
            assert_eq!((method, path), (Method::POST, "/v1alpha1/events"));
            let body = body.unwrap();
            assert_eq!(body["marker"], "westLookup");
            assert!(body.get("raw").is_none());
            self.0.set(self.0.get() + 1);
            Ok(Some(json!({"status":"recorded"})))
        }
    }

    #[test]
    fn submit_only_current_bound_classifications() -> Result<()> {
        let db = rusqlite::Connection::open_in_memory()?;
        Queue::migrate(&db)?;
        let mut a: Assignment = serde_json::from_value(Queue::enqueue(
            &db,
            "tenant",
            crate::runner::tests::request(),
            1000,
        )?)?;
        a.phase = Phase::Ready;
        a.pod_uid = Some("pod".into());
        a.pod_name = Some("agent-a-123".into());
        a.job_uid = Some("j".into());
        a.account_uid = Some("sa".into());
        a.grant_revision = Some(1);
        a.observed_at = 1000;
        a.valid_until = 1010;
        let mut request = json!({"action":"observe","signal":{"run":"run-1","attempt":"a","generation":1,
            "podUid":"pod","grantRevision":1,"eventId":"marker-1","sequence":1,
            "occurredAt":1000,"source":"logs","marker":"westLookup"}});
        let Control::Observe { mut signal } = serde_json::from_value(request.clone())? else {
            unreachable!()
        };
        let captured = Capture(Cell::new(0));
        forward(&captured, &a, &signal, 1001)?;
        assert!(forward(&captured, &a, &signal, 1010).is_err());
        request["signal"]["raw"] = json!("private");
        assert!(serde_json::from_value::<Control>(request).is_err());
        signal.marker = "transferBlocked".into();
        assert!(forward(&captured, &a, &signal, 1001).is_err());
        signal.marker = "westLookup".into();
        signal.pod_uid = "reused".into();
        assert!(forward(&captured, &a, &signal, 1001).is_err());
        signal.pod_uid = "pod".into();
        a.grant_revision = Some(2);
        assert!(forward(&captured, &a, &signal, 1001).is_err());
        assert_eq!(captured.0.get(), 1);
        Ok(())
    }
}
