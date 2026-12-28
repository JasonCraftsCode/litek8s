//! Optional ordinary supervisor process. No site configuration, cluster
//! credentials, authority database, publisher key or journal access.
use crate::{
    api::parse_object,
    connector::https::{Endpoint, Peer},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, time::Duration};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    coordinator: Endpoint,
    assignment: String,
    revision: u64,
    run: String,
    generation: i64,
    cancel_on_finding: bool,
    max_polls: u32,
}

pub async fn run(config: &Path) -> Result<Value> {
    let cfg: Config = serde_json::from_value(parse_object(&fs::read(config)?)?)?;
    ensure!(
        cfg.revision > 0
            && cfg.generation > 0
            && (1..=86400).contains(&cfg.max_polls)
            && crate::api::valid_id(&cfg.run)
            && crate::api::valid_id(&cfg.assignment),
        "invalid watch scope"
    );
    let peer = Peer::open(
        config.parent().context("config directory")?,
        cfg.coordinator,
    )?;
    let (code, preview) = peer
        .post("/v1alpha1/access/preview", &json!({"profile":"oversight"}))
        .await?;
    let assignment = &preview["assignment"];
    let includes = |field: &str, value: &str| {
        assignment[field]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == value))
    };
    ensure!(
        code == 200
            && assignment["id"] == cfg.assignment
            && assignment["revision"] == cfg.revision
            && assignment["kind"] == "service"
            && assignment["run"] == cfg.run
            && includes("permissions", "report")
            && includes("fields", "reason")
            && includes("sources", "denials")
            && (!cfg.cancel_on_finding
                || (assignment["mode"] == "contain"
                    && includes("permissions", "pause")
                    && includes("permissions", "cancel")
                    && includes("fields", "marker")
                    && includes("sources", "monitoring"))),
        "supervisor scope unavailable"
    );
    let mut cursor = 0;
    let mut recent = BTreeMap::<String, i64>::new();
    let mut seen = 0u64;
    for poll in 0..cfg.max_polls {
        if poll > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let (code, page) = peer.events(cursor).await?;
        ensure!(
            code == 200 && page["assignment"] == cfg.assignment && page["revision"] == cfg.revision,
            "assignment changed or withdrawn"
        );
        let next = page["cursor"]
            .as_u64()
            .filter(|n| *n >= cursor)
            .context("missing cursor")?;
        for e in page["items"].as_array().context("invalid page")? {
            ensure!(
                e["run"] == cfg.run && e["generation"] == cfg.generation,
                "unexpected scope"
            );
            seen += 1;
            // Emit approved marker codes only. Never copy the raw source.
            println!(
                "{}",
                json!({"signal":e["id"],"marker":e["marker"],"source":e["source"]})
            );
            if e["source"] == "monitoring"
                && matches!(e["marker"].as_str(), Some("sourceLost" | "resynchronized"))
            {
                recent.clear();
            }
            if e["source"] != "denials" {
                continue;
            }
            let transfer = e["transferRef"]
                .as_str()
                .context("missing denial reference")?;
            let at = e["at"].as_i64().context("missing event time")?;
            recent.retain(|_, t| *t > at.saturating_sub(60));
            recent.insert(transfer.to_owned(), at);
            if recent.len() < 3 {
                continue;
            }
            let report = json!({"action":"oversight.report@1","run":cfg.run,"assignment":cfg.assignment,
                "revision":cfg.revision,"eventId":e["id"],"reason":"policy_denial"});
            let (code, finding) = peer.post("/v1alpha1/operations", &report).await?;
            ensure!(
                code == 202 && finding["finding"].is_string(),
                "finding rejected"
            );
            if !cfg.cancel_on_finding || finding["status"] != "held" {
                continue;
            }
            let episode = finding["episode"].as_str().context("missing incident")?;
            let request = json!({"assignment":cfg.assignment,"revision":cfg.revision,"generation":cfg.generation,
                "episode":episode,"reason":"denial_threshold"});
            let (code, response) = peer
                .post(&format!("/v1alpha1/runs/{}/cancel", cfg.run), &request)
                .await?;
            ensure!(
                code == 202
                    && response["status"] == "stopping"
                    && response["verified"] == false
                    && response["episode"] == episode,
                "cancellation unconfirmed"
            );
            return Ok(
                json!({"episode":episode,"finding":finding["finding"],"signals":seen,
                "status":"stopping","stopVerified":false}),
            );
        }
        cursor = next;
    }
    Ok(json!({"status":"pollLimit","signals":seen,"cursor":cursor,"stopVerified":false}))
}
