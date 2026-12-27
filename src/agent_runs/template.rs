//! One fixed template. Never merge a caller's Pod, command, credentials or mounts.
//! The mock uses dryRun=All. A live route requires namespace approval.
use serde_json::{Value, json};

use super::Run;

const IMAGE: &str = "mock.invalid/agent@sha256:0000000000000000000000000000000000000000000000000000000000000000";
pub(super) const ROUTE: &str = "agent-mock";

impl Run {
    pub(super) fn template(&self) -> Value {
        let name = format!("agent-{}", self.attempt_id);
        let namespace = &self.owner.namespace;
        let mut annotations = json!({
            "litek8s.dev/run-id": self.run_id,
            "litek8s.dev/attempt-id": self.attempt_id,
        });
        let limits = json!({"cpu":"250m", "memory":"128Mi", "ephemeral-storage":"64Mi"});
        let account = json!({
            "apiVersion":"v1", "kind":"ServiceAccount",
            "metadata":{"namespace":namespace, "name":name},
            "automountServiceAccountToken":false,
        });
        let mut volumes = vec![json!({"name":"workspace","emptyDir":{"sizeLimit":"64Mi"}})];
        let mut mounts = vec![json!({"name":"workspace","mountPath":"/workspace"})];
        let mut pod_meta = json!({});
        // Run annotations on Pods require a dedicated VM. A trusted OCI
        // Pod gets only the route. Its verified Job supplies attempt identity.
        let image = self.live.as_ref().map_or(IMAGE, |live| live.image.as_str());
        if self.live.is_none() {
            annotations["litek8s.dev/egress-route"] = json!(ROUTE);
            pod_meta["annotations"] = annotations.clone();
        } else if let Some(route) = self.live.as_ref().and_then(|live| live.route.as_ref()) {
            pod_meta["annotations"] = json!({"litek8s.dev/egress-route":route});
        }
        if pod_meta["annotations"].get("litek8s.dev/egress-route").is_some() {
            let audience = if self.live.as_ref().is_some_and(|live| live.shared_gateway) {
                "litek8s.dev/agentgateway"
            } else {
                "litek8s.dev/egress"
            };
            volumes.push(json!({"name":"gateway","projected":{"sources":[{"serviceAccountToken":{
                "audience":audience,"expirationSeconds":600,"path":"token"
            }}]}}));
            mounts.push(json!({"name":"gateway","mountPath":"/var/run/litek8s/egress","readOnly":true}));
        }
        let pod = json!({
            "restartPolicy":"Never", "dnsPolicy":"ClusterFirst",
            "serviceAccountName":name, "automountServiceAccountToken":false, "enableServiceLinks":false,
            "securityContext":{"runAsNonRoot":true,"runAsUser":65532,"runAsGroup":65532,"fsGroup":65532,
                "seccompProfile":{"type":"RuntimeDefault"}},
            "containers":[{
                "name":"agent", "image":image, "workingDir":"/workspace",
                "resources":{"requests":limits,"limits":limits},
                "securityContext":{"readOnlyRootFilesystem":true,"allowPrivilegeEscalation":false,
                    "privileged":false,"capabilities":{"drop":["ALL"]}},
                "volumeMounts":mounts
            }],
            "volumes":volumes
        });
        let mut job = json!({
            "apiVersion":"batch/v1","kind":"Job",
            "metadata":{"namespace":namespace, "name":name, "annotations":annotations},
            "spec":{
                "suspend":true, "completions":1,"parallelism":1,"backoffLimit":0,
                "activeDeadlineSeconds":self.deadline - self.attempt_started,
                "ttlSecondsAfterFinished":300,
                "template":{"metadata":pod_meta,"spec":pod}
            }
        });
        if self.live.is_some() {
            job["metadata"]["finalizers"] = json!([super::live::FINALIZER]);
        }
        json!({"service_account":account,"job":job})
    }
}
