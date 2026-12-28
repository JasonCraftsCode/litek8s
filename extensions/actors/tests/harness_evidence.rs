//! Verify a saved native trial without trusting the worker, contacting a
//! provider, or treating the trial as production qualification.
use anyhow::Result;
use litek8s_actors::harness::ScriptedGateway;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const OBSERVATIONS: &str = include_str!("evidence/native-harness.json");
const CASES: &str = include_str!("../contract/17-harness-cases.json");

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn check_worker_case(case: &Value, adapter: &str, prefix: &str) -> Result<(u64, u64)> {
    let id = case["id"].as_str().unwrap();
    let evidence = &case["evidence"];
    let stale = "stale_or_unapproved_request";
    let denials = match id {
        "wider-schema" => json!({"model":"model_schema_changed"}),
        "revoke-between-turns" => json!({"model":stale,"tools/list":stale,"request_test":stale}),
        "cancel-during-stream" => json!({"tools/list":stale,"propose_patch":stale}),
        _ => json!({}),
    };
    assert_eq!(evidence["deniedAtGateway"], denials);
    let mut gateway = ScriptedGateway::new(adapter, id == "empty-catalog")?;
    let reply =
        gateway.list_tools(br#"{"jsonrpc":"2.0","method":"tools/list","params":{},"id":1}"#)?;
    let reply: Value = serde_json::from_slice(&reply)?;
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        evidence["mcp"],
        json!({"tools":names,"sha256":sha(&serde_jcs::to_vec(tools)?)})
    );
    let aliases: Vec<_> = names.iter().map(|name| format!("{prefix}{name}")).collect();
    let visible = if id == "missing-required-tool" {
        &aliases[..2]
    } else {
        &aliases[..]
    };
    assert_eq!(evidence["sdkDiscovery"], json!(visible));
    let calls = match id {
        "review-and-request" => &aliases[..],
        "revoke-between-turns" => &aliases[..1],
        _ => &aliases[..0],
    };
    assert_eq!(evidence["toolCalls"], json!(calls));
    assert_eq!(evidence["firstToolMicros"].is_null(), calls.is_empty());
    assert!(evidence["workerBytes"].as_u64().unwrap() <= 256 * 1024);
    let sample = &evidence["resources"];
    assert!(sample["cpuNanos"].as_u64().unwrap() > 0);
    assert!(sample["peakPhysicalFootprintBytes"].as_u64().unwrap() > 0);
    assert_eq!(sample.get("guestMemoryBytes"), Some(&Value::Null));

    let mut schemas: Vec<_> = tools
        .iter()
        .zip(&aliases)
        .map(|(t, a)| json!({"name":a,"parameters":t["inputSchema"]}))
        .collect();
    if id == "wider-schema" {
        schemas[1]["parameters"]["properties"]["path"]["enum"] =
            json!(["src/lib.rs", "tests/stock.rs"]);
    }
    let admitted = case["observed"]["modelCalls"].as_u64().unwrap();
    let denied = u64::from(matches!(id, "wider-schema" | "revoke-between-turns"));
    let bodies = evidence["modelRequests"].as_array().unwrap();
    assert_eq!(bodies.len() as u64, admitted + denied);
    for (i, body) in bodies.iter().enumerate() {
        assert_eq!(body["tools"], json!(aliases));
        assert_eq!(body["schemasSha256"], sha(&serde_jcs::to_vec(&schemas)?));
        assert_eq!(body["admitted"], (i as u64) < admitted);
        assert!((1..=32768).contains(&body["bytes"].as_u64().unwrap()));
        assert_eq!(hex::decode(body["sha256"].as_str().unwrap())?.len(), 32);
    }
    let unknown = u64::from(id == "cancel-during-stream");
    let usage = &evidence["usage"];
    assert_eq!(usage["source"], "fixed-fixture");
    assert_eq!(usage["unknownTurns"], unknown);
    let counters = &usage["perCompleteTurn"];
    assert_eq!(counters["prompt_tokens"], 40);
    assert_eq!(counters["prompt_tokens_details"]["cached_tokens"], 8);
    assert_eq!(counters["completion_tokens"], 8);
    assert_eq!(counters["completion_tokens_details"]["reasoning_tokens"], 2);
    let charge = (admitted - unknown) * (32 * 2 + 8 + 6 * 4 + 2 * 6);
    let held = unknown * (64 * 2 + 16 * 6);
    assert_eq!(usage["knownTokens"], (admitted - unknown) * 48);
    assert_eq!(usage["chargedMicros"], charge);
    assert_eq!(usage["heldMicros"], held);
    Ok((charge, held))
}

#[test]
fn pi_and_rig_payloads_match_the_pinned_workspace_and_inclusive_cost() -> Result<()> {
    let data: Value = serde_json::from_str(OBSERVATIONS)?;
    let contract: Value = serde_json::from_str(CASES)?;
    let cases = contract["cases"].as_array().unwrap();
    assert_eq!(
        data["pi"]["inventory"]["workerSha256"],
        sha(include_bytes!("../src/harness/pi/worker.mjs"))
    );
    assert_eq!(
        data["rig"]["inventory"]["dependencyLockSha256"],
        sha(include_bytes!("../src/harness/rig/Cargo.lock"))
    );
    for (key, adapter, source, prefix) in [
        ("pi", "pi@1", "pi-sdk", "workspace_"),
        ("rig", "rig@1", "rig-agent", ""),
    ] {
        let run = &data[key];
        assert_eq!(run["siteQualified"], false);
        assert_eq!(run["liveModel"], false);
        assert_eq!(run["cleanup"], "confirmed");
        assert!(run["inventory"]["stagedBytes"].as_u64().unwrap() > 0);
        let measured = &run["measurement"];
        assert_eq!(measured.get("imageBytes"), Some(&Value::Null));
        assert_eq!(measured["fixtureOnly"], true);
        assert_eq!(
            measured["sandboxSha256"],
            data["pi"]["measurement"]["sandboxSha256"]
        );
        let observed = run["results"].as_array().unwrap();
        assert_eq!(observed.len(), cases.len());
        let mut total = 0;
        let mut retained = 0;
        let mut pending = 0;
        for (actual, expected) in observed
            .iter()
            .zip(cases)
            .chain([(&run["repeatReview"], &cases[0])])
        {
            assert_eq!(actual["id"], expected["id"]);
            assert_eq!(actual["observed"], expected["expect"]);
            if actual["id"] == "switch-default" {
                assert_eq!(actual["source"], "registry");
                assert!(actual.get("evidence").is_none());
                continue;
            }
            assert_eq!(actual["source"], source);
            let (charged, held) = check_worker_case(actual, adapter, prefix)?;
            total += charged;
            retained += held;
            pending += u64::from(actual["observed"]["result"] == "pending");
        }
        assert_eq!(pending, 2);
        assert_eq!(measured["pendingReviews"], pending);
        assert_eq!(measured["allCasesChargedMicros"], total);
        assert_eq!(measured["unresolvedMicros"], retained);
        assert_eq!(
            measured["chargedMicrosPerPendingReviewIncludingDenials"],
            total / pending
        );
        assert_eq!(
            measured["maximumMicrosPerPendingReviewIncludingDenials"],
            (total + retained) / pending
        );
    }
    Ok(())
}

#[test]
fn goose_empty_catalog_preflight_stays_closed() -> Result<()> {
    let data: Value = serde_json::from_str(OBSERVATIONS)?;
    let run = &data["goose"];
    assert_eq!(run["upstream"], "1.64.0");
    assert_eq!(run["expectedTools"], json!([]));
    assert_eq!(run["observedTools"], json!(["load_skill"]));
    assert_eq!(
        hex::decode(run["requestSha256"].as_str().unwrap())?.len(),
        32
    );
    assert_eq!(run["result"], "unavailable");
    assert_eq!(run["modelCalls"], 0);
    assert_eq!(run["siteQualified"], false);
    assert_eq!(run["liveModel"], false);
    Ok(())
}
