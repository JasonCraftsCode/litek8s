//! Optional kubelet reads for Node describe and the service log pager.
//! Only use the selected API endpoint and its credentials.
use crate::ui::{
    client::{Endpoint, enc},
    generic,
    log_text::printable,
    model::ibytes,
};
use anyhow::{Context, Result, ensure};
use http_body_util::{BodyExt, Limited};
use hyper::Method;
use serde_json::Value;
use std::time::Duration;

async fn read(ep: &Endpoint, node: &str, suffix: &str) -> Result<String> {
    let path = format!("/api/v1/nodes/{}/proxy/{suffix}", enc(node));
    tokio::time::timeout(Duration::from_secs(5), async {
        let response = ep.send(Method::GET, &path, None, Vec::new()).await?;
        ensure!(
            response.status().is_success(),
            "kubelet request failed ({})",
            response.status()
        );
        let body = Limited::new(response.into_body(), 4 * 1024 * 1024)
            .collect()
            .await
            .map_err(|_| anyhow::anyhow!("node response too large or incomplete"))?
            .to_bytes();
        Ok(String::from_utf8(body.to_vec())?)
    })
    .await
    .context("kubelet request timed out")?
}

pub(super) async fn logs(ep: &Endpoint, node: &str, unit: &str) -> Result<Vec<String>> {
    let text = read(
        ep,
        node,
        &format!("logs/?query={}&tailLines=200", enc(unit)),
    )
    .await?;
    Ok(text
        .lines()
        .map(|line| printable(line.as_bytes()))
        .collect())
}

/// Supplement desired Pod assignments only on explicit describe. RBAC or a
/// missing route must not hide the Node object or the remaining readings.
pub(super) async fn describe(ep: &Endpoint, obj: &super::objects::ObjRef) -> Result<Vec<String>> {
    if obj.res.kind != "Node" || obj.res.plural != "nodes" || !obj.res.group.is_empty() {
        return super::ops::describe(ep, obj).await;
    }
    let name = &obj.name;
    let (base, summary, running, cadvisor, probes) = tokio::join!(
        super::ops::describe(ep, obj),
        read(ep, name, "stats/summary"),
        read(ep, name, "runningpods/"),
        read(ep, name, "metrics/cadvisor"),
        read(ep, name, "metrics/probes")
    );
    let mut lines = base?;
    let json = |data: Result<String>| {
        data.ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .unwrap_or_default()
    };
    let extra = details(
        name,
        &json(summary),
        &json(running),
        &cadvisor.unwrap_or_default(),
        &probes.unwrap_or_default(),
    );
    if !extra.is_empty() {
        lines.push(String::new());
        lines.push("Kubelet".into());
        lines.extend(extra);
    }
    Ok(lines)
}

fn details(
    name: &str,
    summary: &Value,
    running: &Value,
    cadvisor: &str,
    probes: &str,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(items) = running["items"].as_array() {
        lines.push(format!("  Running Pods       {}", items.len()));
    }
    if summary["node"]["nodeName"] == name {
        if let Some(working) = summary["node"]["memory"]["workingSetBytes"].as_u64() {
            lines.push(format!("  Working set        {}", ibytes(working)));
        }
        if let Some((used, size)) = generic::summary_fs(summary).filter(|(used, size)| used <= size)
        {
            lines.push(format!(
                "  Node filesystem    {} / {}",
                ibytes(used),
                ibytes(size)
            ));
        }
    }
    let mut rss = 0.;
    let mut observed = false;
    for (labels, value) in crate::obs::expo::parse(cadvisor).samples {
        let has = |key: &str, val: &str| labels.iter().any(|(k, v)| k == key && v == val);
        if has("__name__", "container_memory_rss")
            && labels
                .iter()
                .any(|(k, v)| k == "container" && !v.is_empty() && v != "POD")
            && value.is_finite()
            && value >= 0.
        {
            rss += value;
            observed = true;
        }
    }
    if observed {
        lines.push(format!("  Container RSS      {}", ibytes(rss as u64)))
    }
    let (mut total, mut failed) = (0., 0.);
    for (labels, value) in crate::obs::expo::parse(probes).samples {
        if !labels
            .iter()
            .any(|(k, v)| k == "__name__" && v == "prober_probe_total")
            || !value.is_finite()
            || value < 0.
        {
            continue;
        }
        total += value;
        if labels.iter().any(|(k, v)| k == "result" && v == "failed") {
            failed += value
        }
    }
    if total > 0. {
        lines.push(format!(
            "  Probe failures     {failed:.0} of {total:.0} observations"
        ))
    }
    lines
}

#[test]
fn kubelet_details_separate_running_from_assigned_and_skip_missing_samples() {
    use serde_json::json;
    let summary = json!({"node":{"nodeName":"n1","memory":{"workingSetBytes":1048576},"fs":{"capacityBytes":2048,"usedBytes":1024}}});
    let lines = details(
        "n1",
        &summary,
        &json!({"items":[]}),
        "container_memory_rss{container=\"POD\"} 1024\ncontainer_memory_rss{container=\"app\"} 2048\ncontainer_memory_rss{} 4096",
        "prober_probe_total{result=\"successful\"} 9\nprober_probe_total{result=\"failed\"} 2",
    );
    assert_eq!(
        lines,
        [
            "  Running Pods       0",
            "  Working set        1Mi",
            "  Node filesystem    1Ki / 2Ki",
            "  Container RSS      2Ki",
            "  Probe failures     2 of 11 observations"
        ]
    );
    assert!(details("other", &summary, &Value::Null, "", "").is_empty());
}
