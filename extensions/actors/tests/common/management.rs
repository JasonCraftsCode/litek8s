//! The cluster verifier is a separate trust domain from the gateway signer.
use anyhow::Result;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};

pub fn signed_snapshot(
    a: &Value,
    revision: u64,
    now: i64,
    verifier: &EncodingKey,
) -> Result<Value> {
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("verifier".into());
    let p = &a["placement"];
    let receipt = json!({"tenant":a["tenant"], "attempt":a["attempt"],
        "clusterUid":p["clusterUid"],"namespaceUid":p["namespaceUid"],"namespace":p["namespace"],
        "controllerUid":a["jobUid"],"name":a["podName"],"uid":a["podUid"],"revision":revision,
        "access":"fullControl","verbs":["get","list","watch","patch","update","delete"]});
    let subject = json!({"tenant":a["tenant"],"placement":p,"attempt":a["attempt"],
        "generation":a["generation"], "templateDigest":a["templateDigest"],"jobUid":a["jobUid"],
        "accountUid":a["accountUid"],"podUid":null});
    let token = encode(
        &header,
        &json!({"iss":"litek8s.dev/site-verifier","aud":["litek8s.dev/actors/runner"],
        "nbf":now,"iat":now,"exp":now+10,"subject":subject,"check":"management",
        "runner":"system:serviceaccount:actors-system:litek8s-actors-runner",
        "controllerAuthorized":true,"exclusiveController":true,"noDirectPodAccess":true,
        "checkedDenials":true,"revisionEnforced":true,"ownerAccepted":true,"cleanupAuthorized":false,
        "pods":[{"receipt":receipt,"pod":{"metadata":{"name":a["podName"],"uid":a["podUid"],"namespace":p["namespace"]},
        "status":{"phase":"Running","containerStatuses":[{"name":"agent","state":{"running":{}}}]}}}]}),
        verifier,
    )?;
    Ok(json!({a["attempt"].as_str().unwrap():{"management":token}}))
}
