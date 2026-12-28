//! One reconciliation step. Refetch before making a decision. A lost
//! create reply is recovered by the immutable identity and pinned template.
//! An incomplete observation never extends a dispatch lease.
use super::{queue::Event, template::uid, *};
use http::Method;
use serde_json::json;

fn version(object: &Value) -> Result<&str> {
    object["metadata"]["resourceVersion"]
        .as_str()
        .filter(|v| !v.is_empty())
        .context("missing resource version")
}

pub(super) trait Site {
    fn now(&self) -> i64;
    async fn kube(&self, method: Method, path: &str, body: Value) -> Result<Option<Value>>;
    async fn report(&self, a: &Assignment, event: Event) -> Result<Assignment>;
    async fn denials(&self, namespace: &str) -> Result<()>;
    async fn management(&self, a: &Assignment) -> Result<management::Management>;
    async fn guard(&self, a: &Assignment, pod: Option<&str>, check: &str) -> Result<i64>;

    async fn get(&self, path: &str) -> Result<Option<Value>> {
        self.kube(Method::GET, path, Value::Null).await
    }
    async fn create(&self, collection: &str, body: Value) -> Result<Value> {
        self.kube(Method::POST, collection, body)
            .await?
            .context("create failed")
    }
    async fn delete(&self, path: &str, object: &Value) -> Result<()> {
        let options = json!({"kind":"DeleteOptions","apiVersion":"v1","preconditions":{"uid":uid(object)?,"resourceVersion":version(object)?},"propagationPolicy":"Background"});
        self.kube(Method::DELETE, path, options).await?;
        Ok(())
    }
}

impl Assignment {
    // Reread the operator feed before *each* mutation, even after a partial
    // cleanup. The cluster must independently enforce revision at admission.
    async fn authorize_cleanup(&self, s: &impl Site, suspended: bool) -> Result<()> {
        let fresh = s.management(self).await?;
        ensure!(
            fresh.cleanup
                && !self.awaiting_exit(s.now())
                && fresh.expiry > s.now()
                && match self.grant_revision {
                    Some(rev) => fresh.revision == Some(rev) && fresh.pod.is_some(),
                    None => suspended && fresh.pod.is_none() && self.pod_uid.is_none(),
                },
            "cleanup not authorized by current grant"
        );
        Ok(())
    }

    async fn authorize_create(&self, s: &impl Site) -> Result<()> {
        let current = s.management(self).await?;
        ensure!(
            current.pod.is_none() && current.expiry > s.now() && self.deadline > s.now(),
            "creation withdrawn"
        );
        Ok(())
    }

    async fn cleanup(
        &self,
        s: &impl Site,
        job_path: &str,
        account_path: &str,
        empty: bool,
    ) -> Result<()> {
        let job = s.get(job_path).await?;
        let account = s.get(account_path).await?;
        if let Some(j) = &job {
            self.verify_cleanup_job(j)?;
        }
        let suspended = job.as_ref().is_some_and(|j| j["spec"]["suspend"] == true);
        if let Some(sa) = &account {
            let owner = match job.as_ref() {
                Some(j) => uid(j)?,
                None => self
                    .job_uid
                    .as_deref()
                    .context("unverified account owner")?,
            };
            self.verify_account(sa, owner)?;
            self.authorize_cleanup(s, suspended).await?;
            s.delete(account_path, sa).await?;
        }
        if let Some(mut job) = job {
            if job["metadata"]["finalizers"] == self.job()["metadata"]["finalizers"] {
                let patch = json!([
                    {"op":"test","path":"/metadata/uid","value":uid(&job)?},
                    {"op":"test","path":"/metadata/resourceVersion","value":version(&job)?},
                    {"op":"test","path":"/metadata/finalizers","value":job["metadata"]["finalizers"]},
                    {"op":"remove","path":"/metadata/finalizers"}
                ]);
                self.authorize_cleanup(s, suspended).await?;
                let patched = s
                    .kube(Method::PATCH, job_path, patch)
                    .await?
                    .context("Job vanished")?;
                ensure!(
                    uid(&patched)? == uid(&job)? && patched["spec"] == job["spec"],
                    "Job changed during cleanup"
                );
                self.owned(&patched)?;
                job = patched;
            }
            self.authorize_cleanup(s, suspended).await?;
            s.delete(job_path, &job).await?;
        } else if account.is_none() && empty {
            // API absence is not proof that a disconnected worker stopped.
            // A committed cancellation that won before Starting means
            // no activation permit ever existed. Never infer that fact
            // from a missing Pod, a lost PATCH reply or API absence.
            if !self.activation_withheld {
                s.guard(self, self.pod_uid.as_deref(), "destroyed").await?;
            }
            s.report(self, Event::Cleaned).await?;
        }
        Ok(())
    }

    pub(super) async fn reconcile(&self, s: &impl Site) -> Result<()> {
        self.validate()?;
        let p = &self.placement;
        let ns_path = format!("/api/v1/namespaces/{}", p.namespace);
        let jobs = format!("/apis/batch/v1/namespaces/{}/jobs", p.namespace);
        let accounts = format!("{ns_path}/serviceaccounts");
        let job_path = format!("{jobs}/{}", self.name());
        let account_path = format!("{accounts}/{}", self.name());
        let cluster = s
            .get("/api/v1/namespaces/kube-system")
            .await?
            .context("missing cluster identity")?;
        let namespace = s.get(&ns_path).await?.context("missing namespace")?;
        if uid(&cluster)? != p.cluster_uid || uid(&namespace)? != p.namespace_uid {
            if self.phase != Phase::Stopping {
                s.report(self, Event::Fence).await?;
            }
            anyhow::bail!("different cluster or namespace");
        }
        let management = match s.management(self).await {
            Ok(m) => m,
            Err(e) if self.phase == Phase::Ready => {
                s.report(self, Event::Fence).await?;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        if self.phase != Phase::Stopping {
            if self.verify_namespace(&cluster, &namespace).is_err() || self.deadline <= s.now() {
                s.report(self, Event::Fence).await?;
                return Ok(());
            }
            if matches!(self.phase, Phase::Assigned | Phase::Registered) {
                management::permissions(s, p).await?;
                s.denials(&p.namespace).await?;
            }
            if self.phase == Phase::Assigned {
                ensure!(
                    management.pod.is_none(),
                    "unexpected Pod before registration"
                );
                let job = match s.get(&job_path).await? {
                    Some(j) => j,
                    None => {
                        self.authorize_create(s).await?;
                        s.create(&jobs, self.job()).await?
                    }
                };
                self.verify_job(&job, true)?;
                let job_uid = uid(&job)?;
                let sa = match s.get(&account_path).await? {
                    Some(sa) => sa,
                    None => {
                        self.authorize_create(s).await?;
                        s.create(&accounts, self.account(job_uid)).await?
                    }
                };
                self.verify_account(&sa, job_uid)?;
                s.report(
                    self,
                    Event::Registered {
                        job_uid: job_uid.into(),
                        account_uid: uid(&sa)?.into(),
                    },
                )
                .await?;
                return Ok(());
            }
        }
        if self.phase == Phase::Stopping {
            return self
                .cleanup(s, &job_path, &account_path, management.pod.is_none())
                .await;
        }
        let (Some(job), Some(sa)) = (s.get(&job_path).await?, s.get(&account_path).await?) else {
            s.report(self, Event::Fence).await?;
            return Ok(());
        };
        let activate = self.phase == Phase::Registered;
        if self.verify_job(&job, activate).is_err()
            || self.verify_account(&sa, uid(&job)?).is_err()
            || (activate && management.pod.is_some())
        {
            s.report(self, Event::Fence).await?;
            return Ok(());
        }
        if activate {
            let expires = s.guard(self, None, "activate").await?;
            // Only this observed transition may issue the activation PATCH.
            // If its reply was lost, a suspended Job is fenced on restart.
            let ack = s.report(self, Event::Starting).await?;
            let now = s.now();
            ensure!(
                ack.phase == Phase::Starting
                    && ack.revision == self.revision + 1
                    && ack.template_digest == self.template_digest
                    && ack.job_uid == self.job_uid
                    && ack.account_uid == self.account_uid
                    && now < expires
                    && now < self.deadline,
                "activation no longer authorized"
            );
            let version = version(&job)?;
            let patch = json!([
                {"op":"test","path":"/metadata/uid","value":uid(&job)?},
                {"op":"test","path":"/metadata/resourceVersion","value":version},
                {"op":"test","path":"/spec/suspend","value":true},
                {"op":"replace","path":"/spec/activeDeadlineSeconds","value":self.deadline-now},
                {"op":"replace","path":"/spec/suspend","value":false}
            ]);
            ensure!(
                s.management(self).await?.pod.is_none() && s.now() < expires,
                "activation withdrawn"
            );
            s.kube(Method::PATCH, &job_path, patch)
                .await?
                .context("Job vanished")?;
            return Ok(());
        }
        let Some(pod) = &management.pod else {
            if self.phase == Phase::Ready || !job["status"]["completionTime"].is_null() {
                s.report(self, Event::Fence).await?;
            }
            return Ok(());
        };
        if self.phase == Phase::Starting
            && matches!(pod["status"]["phase"].as_str(), None | Some("Pending"))
        {
            return Ok(());
        }
        if self.verify_pod(pod).is_err() {
            s.report(self, Event::Fence).await?;
            return Ok(());
        }
        let statuses = pod["status"]["containerStatuses"].as_array();
        let state = &pod["status"]["containerStatuses"][0]["state"];
        let event = match pod["status"]["phase"].as_str() {
            Some("Succeeded" | "Failed") => Event::Exited {
                success: pod["status"]["phase"] == "Succeeded"
                    && state["terminated"]["exitCode"] == 0,
            },
            Some("Running")
                if statuses.is_some_and(|v| v.len() == 1 && v[0]["name"] == "agent")
                    && state["running"].is_object()
                    && job["status"]["completionTime"].is_null()
                    && !job["status"]["conditions"].as_array().is_some_and(|v| {
                        v.iter().any(|c| {
                            c["status"] == "True"
                                && matches!(c["type"].as_str(), Some("Complete" | "Failed"))
                        })
                    }) =>
            {
                let id = uid(pod)?;
                let Ok(guard_expiry) = s.guard(self, Some(id), "running").await else {
                    if self.phase == Phase::Ready {
                        s.report(self, Event::Fence).await?;
                    }
                    return Ok(());
                };
                Event::Running {
                    pod_uid: id.into(),
                    pod_name: pod["metadata"]["name"]
                        .as_str()
                        .context("missing Pod name")?
                        .into(),
                    guard_expiry: guard_expiry.min(management.expiry),
                    grant_revision: management.revision.context("missing management grant")?,
                    access: crate::pods::Access::FullControl,
                }
            }
            _ => Event::Fence,
        };
        s.report(self, event).await?;
        Ok(())
    }
}
