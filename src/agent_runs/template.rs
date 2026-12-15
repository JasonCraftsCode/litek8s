//! One fixed template. Never merge a caller's Pod, command, credentials or mounts.
//! Only the mock profile renders the gateway contract, always with dryRun=All.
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
        let image = if let Some(live) = &self.live {
            // Run annotations on Pods require a dedicated VM. An explicitly
            // trusted batch Job uses only Job ownership, never a gateway grant.
            live.image.as_str()
        } else {
            annotations["litek8s.dev/egress-route"] = json!(ROUTE);
            pod_meta["annotations"] = annotations.clone();
            volumes.push(json!({"name":"gateway","projected":{"sources":[{"serviceAccountToken":{
                "audience":"litek8s.dev/egress","expirationSeconds":600,"path":"token"
            }}]}}));
            mounts.push(json!({"name":"gateway","mountPath":"/var/run/litek8s/egress","readOnly":true}));
            IMAGE
        };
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
