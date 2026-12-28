//! Pin the complete Pod spec including litek8s defaults. Additional
//! containers, mounts, commands, credentials and mutable route inputs fail.
use super::*;
use serde_json::json;

const ROUTE: &str = "litek8s.dev/egress-route";
const RUN: &str = "litek8s.dev/run-id";
const ATTEMPT: &str = "litek8s.dev/attempt-id";
const GENERATION: &str = "actors.litek8s.dev/generation";
const FINALIZER: &str = "actors.litek8s.dev/result";

impl Assignment {
    pub(super) fn job(&self) -> Value {
        let limits = json!({"cpu":"250m","memory":"128Mi","ephemeral-storage":"64Mi"});
        let pod = json!({
            "restartPolicy":"Never","dnsPolicy":"ClusterFirst","schedulerName":"default-scheduler",
            "terminationGracePeriodSeconds":5,
            "serviceAccountName":self.name(),"automountServiceAccountToken":false,"enableServiceLinks":false,
            "securityContext":{"runAsNonRoot":true,"runAsUser":65532,"runAsGroup":65532,"fsGroup":65532,
                "seccompProfile":{"type":"RuntimeDefault"},"appArmorProfile":{"type":"RuntimeDefault"}},
            "containers":[{
                "name":"agent","image":self.placement.image,"imagePullPolicy":"IfNotPresent",
                "args":["worker","--attempt",self.attempt,"--deadline",self.deadline.to_string(),"--bridge",self.placement.bridge.to_string()],
                "terminationMessagePath":"/dev/termination-log","terminationMessagePolicy":"File",
                "workingDir":"/workspace","resources":{"requests":limits,"limits":limits},
                "securityContext":{"readOnlyRootFilesystem":true,"allowPrivilegeEscalation":false,
                    "privileged":false,"capabilities":{"drop":["ALL"]}},
                "volumeMounts":[{"name":"workspace","mountPath":"/workspace"},
                    {"name":"gateway","mountPath":"/var/run/litek8s/egress","readOnly":true}]
            }],
            "volumes":[{"name":"workspace","emptyDir":{"sizeLimit":"64Mi"}},
                {"name":"gateway","projected":{"sources":[{"serviceAccountToken":{
                    "audience":AUDIENCE,"expirationSeconds":600,"path":"token"
                }}]}}]
        });
        json!({
            "apiVersion":"batch/v1","kind":"Job",
            "metadata":{"namespace":self.placement.namespace,"name":self.name(),"finalizers":[FINALIZER],
                "annotations":{(RUN):self.run,(ATTEMPT):self.attempt,(GENERATION):self.generation.to_string()}},
            "spec":{"suspend":true,"completions":1,"parallelism":1,"backoffLimit":0,
                "activeDeadlineSeconds": MAX_DURATION, "completionMode":"NonIndexed","podReplacementPolicy":"Failed",
                "template":{"metadata":{"annotations":{(ROUTE):self.placement.route}},"spec":pod}}
        })
    }

    pub(super) fn account(&self, job_uid: &str) -> Value {
        json!({"apiVersion":"v1","kind":"ServiceAccount","automountServiceAccountToken":false,
            "metadata":{"namespace":self.placement.namespace,"name":self.name(),
                "ownerReferences":[{"apiVersion":"batch/v1","kind":"Job","name":self.name(),"uid":job_uid}]}})
    }

    pub(super) fn verify_namespace(&self, cluster: &Value, ns: &Value) -> Result<()> {
        let p = &self.placement;
        let a = &ns["metadata"]["annotations"];
        ensure!(
            uid(cluster)? == p.cluster_uid
                && cluster["metadata"]["name"] == "kube-system"
                && uid(ns)? == p.namespace_uid
                && ns["metadata"]["name"] == p.namespace
                && cluster["metadata"]["deletionTimestamp"].is_null()
                && ns["metadata"]["deletionTimestamp"].is_null(),
            "cluster or namespace changed"
        );
        let isolation = &ns["metadata"]["labels"]["litek8s.dev/isolation"];
        ensure!(
            (isolation.is_null() || isolation == "trusted")
                && a["litek8s.dev/trusted-agent-gateway"] == "agentgateway"
                && a["litek8s.dev/trusted-agent-route"] == p.route
                && a["litek8s.dev/trusted-agent-image"] == p.image,
            "trusted Job approval missing or withdrawn"
        );
        Ok(())
    }

    pub(super) fn owned(&self, job: &Value) -> Result<()> {
        ensure!(
            self.job_uid
                .as_deref()
                .is_none_or(|id| job["metadata"]["uid"] == id)
                && job["metadata"]["name"] == self.name()
                && job["metadata"]["namespace"] == self.placement.namespace
                && job["metadata"]["annotations"] == self.job()["metadata"]["annotations"],
            "different Job owns this name"
        );
        uid(job)?;
        Ok(())
    }

    pub(super) fn verify_cleanup_job(&self, job: &Value) -> Result<()> {
        ensure!(self.phase == Phase::Stopping, "unexpected cleanup");
        if self.activation_withheld || self.job_uid.is_none() {
            // A finalizer removal can commit just before a crash. Still
            // require the exact suspended Job before resuming its deletion.
            let mut candidate = job.clone();
            let finalizers = &mut candidate["metadata"]["finalizers"];
            if finalizers.is_null() || *finalizers == json!([]) {
                *finalizers = self.job()["metadata"]["finalizers"].take();
            }
            self.verify_job(&candidate, true)
        } else {
            self.owned(job)
        }
    }

    pub(super) fn verify_job(&self, job: &Value, suspended: bool) -> Result<()> {
        self.owned(job)?;
        let expected = self.job();
        let spec = &job["spec"];
        let deadline = spec["activeDeadlineSeconds"]
            .as_i64()
            .context("missing Job deadline")?;
        ensure!(
            job["metadata"]["deletionTimestamp"].is_null()
                && job["metadata"]["finalizers"] == expected["metadata"]["finalizers"]
                && spec["suspend"] == suspended
                && (1..=MAX_DURATION).contains(&deadline)
                && spec["template"]["spec"] == expected["spec"]["template"]["spec"]
                && spec["template"]["metadata"]["annotations"]
                    == expected["spec"]["template"]["metadata"]["annotations"]
                && spec["selector"]
                    == json!({"matchLabels":{"batch.kubernetes.io/controller-uid":uid(job)?}})
                && spec["manualSelector"].is_null()
                && [
                    "backoffLimit",
                    "parallelism",
                    "completions",
                    "completionMode",
                    "podReplacementPolicy"
                ]
                .iter()
                .all(|key| spec[*key] == expected["spec"][*key]),
            "unexpected Job or template mutation"
        );
        Ok(())
    }

    pub(super) fn verify_account(&self, sa: &Value, job_uid: &str) -> Result<()> {
        uid(sa)?;
        ensure!(
            self.account_uid
                .as_deref()
                .is_none_or(|id| sa["metadata"]["uid"] == id)
                && sa["metadata"]["name"] == self.name()
                && sa["metadata"]["namespace"] == self.placement.namespace
                && sa["metadata"]["ownerReferences"]
                    == self.account(job_uid)["metadata"]["ownerReferences"]
                && sa["automountServiceAccountToken"] == false
                && sa["metadata"]["deletionTimestamp"].is_null()
                && sa["secrets"].is_null()
                && sa["imagePullSecrets"].is_null(),
            "unexpected ServiceAccount"
        );
        Ok(())
    }

    pub(super) fn verify_pod(&self, pod: &Value) -> Result<()> {
        let p = &self.placement;
        let meta = &pod["metadata"];
        let job = self.job_uid.as_deref().context("unregistered Job")?;
        let account = self
            .account_uid
            .as_deref()
            .context("unregistered account")?;
        let owners = meta["ownerReferences"]
            .as_array()
            .context("missing Pod owner")?;
        ensure!(
            owners.len() == 1
                && owners[0]["apiVersion"] == "batch/v1"
                && owners[0]["kind"] == "Job"
                && owners[0]["name"] == self.name()
                && owners[0]["uid"] == job
                && owners[0]["controller"] == true
                && meta["namespace"] == p.namespace
                && meta["deletionTimestamp"].is_null()
                && self.pod_uid.as_deref().is_none_or(|old| meta["uid"] == old)
                && self
                    .pod_name
                    .as_deref()
                    .is_none_or(|name| meta["name"] == name),
            "unexpected Pod owner or replacement"
        );
        uid(pod)?;
        let a = &meta["annotations"];
        let binding = json!([p.namespace_uid, account, job, self.run, self.attempt]).to_string();
        ensure!(
            a["litek8s.dev/isolation"] == "untrusted"
                && a[ROUTE] == p.route
                && a["litek8s.dev/egress-endpoint"] == p.bridge.to_string()
                && a["litek8s.dev/agentgateway-binding"] == binding
                && a[RUN].is_null()
                && a[ATTEMPT].is_null(),
            "missing admitted guard or bridge binding"
        );

        let mut expected = self.job()["spec"]["template"]["spec"].take();
        expected["nodeSelector"] = json!({"kubernetes.io/hostname":p.node});
        expected["nodeName"] = json!(p.node);
        expected["priority"] = json!(0);
        expected["preemptionPolicy"] = json!("PreemptLowerPriority");
        expected["serviceAccount"] = json!(self.name());
        // DefaultTolerationSeconds is configurable per site. No other
        // scheduling, runtime or credential changes are allowed.
        let mut actual = pod["spec"].clone();
        let tolerations = actual
            .as_object_mut()
            .context("missing Pod")?
            .remove("tolerations");
        if let Some(tolerations) = tolerations {
            let values = tolerations.as_array().context("invalid tolerations")?;
            ensure!(
                values.len() <= 2
                    && values.iter().all(|v| {
                        matches!(
                            v["key"].as_str(),
                            Some("node.kubernetes.io/not-ready" | "node.kubernetes.io/unreachable")
                        ) && v["operator"] == "Exists"
                            && v["effect"] == "NoExecute"
                            && v["tolerationSeconds"].is_u64()
                    }),
                "unexpected toleration"
            );
        }
        ensure!(
            actual == expected,
            "effective Pod spec differs from the pinned template"
        );
        Ok(())
    }
}

pub(super) fn uid(object: &Value) -> Result<&str> {
    object["metadata"]["uid"]
        .as_str()
        .filter(|s| identifier(s))
        .context("missing resource UID")
}
