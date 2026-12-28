//! Administrator-side Kubernetes adapter. Its certificate, assignment
//! channel and database never enter the actor or Job namespaces.
use super::*;
use crate::runner::Placement;
use reqwest::{Certificate, Identity, Method, StatusCode, blocking::Client};
use serde_json::json;
use std::{cell::RefCell, io::Read, path::PathBuf, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Endpoint {
    url: String,
    ca: PathBuf,
    identity: PathBuf,
}

pub(crate) trait Api {
    fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Option<Value>>;
    fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, path, None)?
            .context("missing Kubernetes resource")
    }
    fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.call(Method::POST, path, Some(body))?
            .context("missing review")
    }
}

pub(crate) struct Remote {
    origin: String,
    client: Client,
}

impl Endpoint {
    pub(crate) fn open(&self) -> Result<Remote> {
        let url = reqwest::Url::parse(&self.url)?;
        ensure!(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/",
            "expected an authenticated HTTPS origin"
        );
        let client = Client::builder()
            .https_only(true)
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(3))
            .tls_version_min(reqwest::tls::Version::TLS_1_3)
            .tls_certs_only(Certificate::from_pem_bundle(&std::fs::read(&self.ca)?)?)
            .identity(Identity::from_pem(&std::fs::read(&self.identity)?)?)
            .build()?;
        Ok(Remote {
            origin: self.url.trim_end_matches('/').into(),
            client,
        })
    }
}

impl Api for Remote {
    fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Option<Value>> {
        let mut r = self
            .client
            .request(method.clone(), format!("{}{path}", self.origin));
        if let Some(body) = body {
            if method == Method::PATCH {
                r = r.header("content-type", "application/json-patch+json");
            }
            r = r.json(body);
        }
        let res = r.send().context("verifier connection failed")?;
        if res.status() == StatusCode::NOT_FOUND && method == Method::GET {
            return Ok(None);
        }
        ensure!(
            res.status().is_success(),
            "verifier request refused ({})",
            res.status()
        );
        let mut bytes = Vec::new();
        res.take(4_194_305).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 4_194_304, "oversized verifier response");
        Ok(Some(crate::api::parse_object(&bytes)?))
    }
}

/// Construct only after authenticating the operator or validating a
/// separate, short-lived action authorization from the policy authority.
pub(crate) enum Peer {
    Operator,
    Approved {
        actor: String,
        grant: Box<Grant>,
        action: Action,
        expires: i64,
    },
}

pub(crate) struct Kubernetes<A> {
    pub api: A,
    pub inspector: A,
    pub placement: Placement,
    pub owner: Ownership,
    pub administrator: String,
    // Refreshed solely from the authenticated coordinator channel.
    pub assignments: RefCell<Vec<Assignment>>,
    pub pinned: RefCell<Vec<Pod>>,
}

pub(crate) fn resource(v: &Value, field: &str) -> Result<String> {
    Ok(v["metadata"][field]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing object identity")?
        .to_owned())
}

fn pod_path(p: &Pod) -> Result<String> {
    p.selector()?;
    Ok(format!(
        "/api/v1/namespaces/{}/pods/{}",
        p.namespace, p.name
    ))
}

pub(crate) fn verbs_status(reply: &Value) -> Result<bool> {
    let s = &reply["status"];
    let allowed = s["allowed"]
        .as_bool()
        .context("missing access review status")?;
    ensure!(
        (!allowed || s["denied"] != true)
            && (s["evaluationError"].is_null() || s["evaluationError"] == ""),
        "inconclusive access review"
    );
    Ok(allowed)
}

impl<A: Api> Kubernetes<A> {
    pub fn runner_access(
        &self,
        ns: &str,
        group: &str,
        resource: &str,
        name: &str,
        verb: &str,
    ) -> Result<bool> {
        let (resource, sub) = resource.split_once('/').unwrap_or((resource, ""));
        let request = json!({"apiVersion":"authorization.k8s.io/v1","kind":"SubjectAccessReview",
            "spec":{"user":RUNNER,"groups":["system:authenticated","system:serviceaccounts","system:serviceaccounts:actors-system"],
            "resourceAttributes":{"group":group,"resource":resource,"name":name,"namespace":ns,"verb":verb,"subresource":sub}}});
        verbs_status(&self.api.post(
            "/apis/authorization.k8s.io/v1/subjectaccessreviews",
            &request,
        )?)
    }

    fn verify_ns(&self, p: &Pod) -> Result<()> {
        p.key()?;
        ensure!(
            p.cluster_uid == self.placement.cluster_uid
                && (p.namespace == self.placement.namespace || self.pinned.borrow().contains(p)),
            "Pod outside selected scope"
        );
        for (name, uid) in [
            ("kube-system", &p.cluster_uid),
            (p.namespace.as_str(), &p.namespace_uid),
        ] {
            let object = self.api.get(&format!("/api/v1/namespaces/{name}"))?;
            ensure!(
                object["metadata"]["name"] == name
                    && object["metadata"]["uid"] == *uid
                    && object["metadata"]["deletionTimestamp"].is_null(),
                "cluster or namespace changed"
            );
        }
        Ok(())
    }

    fn rights(&self, p: &Pod) -> Result<Vec<Verb>> {
        let mut verbs = vec![];
        for verb in Access::FullControl.verbs() {
            let wire = serde_json::to_value(verb)?;
            let v = wire.as_str().context("invalid verb")?;
            ensure!(
                !self.runner_access(&p.namespace, "", "pods", &p.name, v)?,
                "direct Pod access"
            );
            let request = json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview",
                "spec":{"resourceAttributes":{"namespace":p.namespace,"group":"","resource":"pods","name":p.name,"verb":wire}}});
            if verbs_status(&self.api.post(
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                &request,
            )?)? {
                verbs.push(*verb);
            }
        }
        Ok(verbs)
    }
}

impl<A: Api> Cluster for Kubernetes<A> {
    type Peer = Peer;
    fn administrator(&self, peer: &Peer) -> Result<String> {
        ensure!(matches!(peer, Peer::Operator), "administrator required");
        Ok(self.administrator.clone())
    }
    fn accepted(&self, owner: &Ownership) -> Result<()> {
        ensure!(owner == &self.owner, "owner not accepted by site");
        Ok(())
    }
    fn approved(&self, s: &Scope) -> Result<()> {
        self.accepted(&s.owner)?;
        let assignments = self.assignments.borrow();
        let a = assignments
            .iter()
            .find(|a| a.attempt == s.attempt)
            .context("no verified assignment")?;
        ensure!(
            a.tenant == s.owner.tenant
                && a.placement == self.placement
                && s.kind == Controller::Job
                && s.cluster_uid == a.placement.cluster_uid
                && s.namespace_uid == a.placement.namespace_uid
                && s.namespace == a.placement.namespace
                && s.name == format!("agent-{}", a.attempt)
                && a.job_uid.as_ref() == Some(&s.uid),
            "wrong controller assignment"
        );
        let job = self.api.get(&format!(
            "/apis/batch/v1/namespaces/{}/jobs/{}",
            s.namespace, s.name
        ))?;
        let meta = &job["metadata"];
        ensure!(
            meta["uid"] == s.uid
                && meta["namespace"] == s.namespace
                && meta["name"] == s.name
                && meta["annotations"]["litek8s.dev/run-id"] == a.run
                && meta["annotations"]["litek8s.dev/attempt-id"] == a.attempt
                && meta["deletionTimestamp"].is_null(),
            "different controller"
        );
        Ok(())
    }
    fn observe(&self, p: &Pod) -> Result<Observation> {
        self.verify_ns(p)?;
        let verbs = self.rights(p)?;
        let mut indirect = vec![];
        if p.namespace != self.placement.namespace {
            for verb in Access::FullControl.verbs() {
                let review = json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview",
                    "spec":{"resourceAttributes":{"namespace":p.namespace,"group":"","resource":"pods","verb":verb}}});
                ensure!(
                    !verbs_status(&self.api.post(
                        "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                        &review
                    )?)?,
                    "unscoped access in external namespace"
                );
            }
        }
        // An observation without access is only used for confirmation.
        // Operator inspection remains independent of the mediated identity.
        let pod = self.inspector.get(&pod_path(p)?)?;
        let meta = &pod["metadata"];
        if meta["ownerReferences"]
            .as_array()
            .is_some_and(|o| !o.is_empty())
        {
            indirect.push(Exposure::GarbageCollection);
            for parent in meta["ownerReferences"].as_array().unwrap() {
                if parent["kind"] == "Job" {
                    let name = parent["name"].as_str().context("unknown controller")?;
                    if self.runner_access(&p.namespace, "batch", "jobs", name, "patch")? {
                        indirect.push(Exposure::ParentUpdate);
                    }
                    if self.runner_access(&p.namespace, "batch", "jobs", name, "delete")? {
                        indirect.push(Exposure::ParentDelete);
                    }
                    indirect.push(Exposure::JobExpiry);
                }
            }
        }
        if !meta["annotations"]["meta.helm.sh/release-name"].is_null() {
            indirect.push(Exposure::ReleaseReconciliation);
        }
        Ok(Observation {
            pod,
            replica_set: None,
            verbs,
            guarded: true,
            indirect,
        })
    }
    fn authorize(&self, peer: &Peer, grant: &Grant, action: &Action) -> Result<Caller> {
        let Peer::Approved {
            actor,
            grant: approved,
            action: permitted,
            expires,
        } = peer
        else {
            anyhow::bail!("actor policy required")
        };
        ensure!(
            !actor.is_empty()
                && &**approved == grant
                && permitted == action
                && time::OffsetDateTime::now_utc().unix_timestamp() < *expires,
            "expired or changed policy approval"
        );
        Ok(Caller {
            service_account: RUNNER.into(),
            actor: actor.clone(),
        })
    }
    fn send(&self, _: i64, grant: &Grant, version: &str, edit: &Edit) -> Result<()> {
        let p = &grant.pod;
        let path = pod_path(p)?;
        let mut obj = self.api.get(&path)?;
        ensure!(
            obj["metadata"]["uid"] == p.uid
                && obj["metadata"]["resourceVersion"] == version
                && obj["metadata"]["deletionTimestamp"].is_null(),
            "stale mutation"
        );
        let (method, body) = match edit {
            Edit::Delete => (
                Method::DELETE,
                json!({"apiVersion":"v1","kind":"DeleteOptions",
                "preconditions":{"uid":p.uid,"resourceVersion":version},"propagationPolicy":"Orphan"}),
            ),
            Edit::UpdateNote(note) | Edit::PatchNote(note) => {
                ensure!(
                    note.len() <= 512 && !note.chars().any(char::is_control),
                    "invalid note"
                );
                let mut annotations = obj["metadata"]["annotations"].take();
                ensure!(
                    annotations.is_null() || annotations.is_object(),
                    "invalid annotations"
                );
                annotations["actors.litek8s.dev/note"] = json!(note);
                if matches!(edit, Edit::PatchNote(_)) {
                    (
                        Method::PATCH,
                        json!([
                        {"op":"test","path":"/metadata/uid","value":p.uid},
                        {"op":"test","path":"/metadata/resourceVersion","value":version},
                        {"op":"add","path":"/metadata/annotations","value":annotations}]),
                    )
                } else {
                    obj["metadata"]["annotations"] = annotations;
                    (Method::PUT, obj)
                }
            }
        };
        let reply = self
            .api
            .call(method, &path, Some(&body))?
            .context("lost mutation response")?;
        if let Edit::UpdateNote(note) | Edit::PatchNote(note) = edit {
            ensure!(
                reply["metadata"]["uid"] == p.uid
                    && reply["metadata"]["annotations"]["actors.litek8s.dev/note"] == *note
                    && reply["metadata"]["resourceVersion"].is_string(),
                "unconfirmed Pod mutation"
            );
        }
        Ok(())
    }
    fn acknowledged(&self, edit: &Edit) -> bool {
        !matches!(edit, Edit::Delete)
    }
    fn settled(&self, _: i64, _: &Pod) -> Result<bool> {
        // Never infer settlement after a lost API reply.
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[derive(Default)]
    struct Fake {
        bypass: Cell<bool>,
        replacement: Cell<bool>,
        edits: RefCell<Vec<(Method, Value)>>,
    }
    impl Api for Fake {
        fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Option<Value>> {
            if path.ends_with("subjectaccessreviews") {
                let spec = &body.unwrap()["spec"];
                if path.ends_with("/subjectaccessreviews") {
                    assert_eq!(spec["user"], RUNNER);
                    assert_eq!(spec["groups"].as_array().unwrap().len(), 3);
                    return Ok(Some(json!({"status":{"allowed":self.bypass.get()}})));
                }
                return Ok(Some(json!({"status":{"allowed":true}})));
            }
            if path.ends_with("/actors-jobs") || path.ends_with("/kube-system") {
                return Ok(Some(
                    json!({"metadata":{"name":path.rsplit('/').next(),"uid":if path.ends_with("system"){"cluster-1"}else{"ns-1"}}}),
                ));
            }
            assert_eq!(path, "/api/v1/namespaces/actors-jobs/pods/approved");
            if let Some(body) = body {
                self.edits.borrow_mut().push((method, body.clone()));
            }
            Ok(Some(
                json!({"metadata":{"name":"approved","uid":if self.replacement.get(){"p2"}else{"p"},"namespace":"actors-jobs",
                "resourceVersion":"7","annotations":{"actors.litek8s.dev/note":"ready"}}}),
            ))
        }
    }
    #[test]
    fn actual_requests_pin_verb_uid_and_resource_version() -> Result<()> {
        let p = Pod {
            cluster_uid: "cluster-1".into(),
            namespace_uid: "ns-1".into(),
            namespace: "actors-jobs".into(),
            uid: "p".into(),
            name: "approved".into(),
        };
        let k = Kubernetes {
            api: Fake::default(),
            inspector: Fake::default(),
            placement: Placement {
                cluster_uid: "cluster-1".into(),
                namespace_uid: "ns-1".into(),
                namespace: "actors-jobs".into(),
                route: "inventory".into(),
                image: "image".into(),
                node: "worker".into(),
                bridge: "10.42.0.1:9443".parse()?,
            },
            owner: Ownership {
                tenant: "tenant".into(),
                human: "Mira".into(),
            },
            administrator: "operator".into(),
            assignments: RefCell::default(),
            pinned: RefCell::default(),
        };
        let g = Grant {
            owner: k.owner.clone(),
            pod: p.clone(),
            scope: None,
            revision: 1,
            access: Access::FullControl,
        };
        let obs = k.observe(&p)?;
        obs.verify(&p, g.access, None)?;
        k.api.bypass.set(true);
        assert!(k.observe(&p).is_err());
        k.api.bypass.set(false);
        k.api.replacement.set(true);
        assert!(k.send(1, &g, "7", &Edit::Delete).is_err());
        k.api.replacement.set(false);
        assert!(k.send(1, &g, "6", &Edit::Delete).is_err());
        assert!(k.api.edits.borrow().is_empty());
        k.send(2, &g, "7", &Edit::PatchNote("ready".into()))?;
        k.send(3, &g, "7", &Edit::UpdateNote("ready".into()))?;
        k.send(4, &g, "7", &Edit::Delete)?;
        let calls = k.api.edits.borrow();
        assert_eq!(calls[0].0, Method::PATCH);
        assert_eq!(
            calls[0].1[0],
            json!({"op":"test","path":"/metadata/uid","value":"p"})
        );
        assert_eq!(
            calls[0].1[1],
            json!({"op":"test","path":"/metadata/resourceVersion","value":"7"})
        );
        assert_eq!(calls[1].0, Method::PUT);
        assert_eq!(calls[1].1["metadata"]["resourceVersion"], "7");
        assert_eq!(calls[2].0, Method::DELETE);
        assert_eq!(
            calls[2].1["preconditions"],
            json!({"uid":"p","resourceVersion":"7"})
        );
        Ok(())
    }
}
