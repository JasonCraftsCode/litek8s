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

#[tokio::test]
async fn kubelet_tui_uses_selected_proxy_and_survives_partial_denial() -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    let root = tempfile::tempdir()?;
    let endpoint = Endpoint::unix(root.path().join("api.sock"));
    let listener = UnixListener::bind(root.path().join("api.sock"))?;
    let server = tokio::spawn(async move {
        let mut paths = std::collections::BTreeSet::new();
        for _ in 0..8 {
            let (stream, _) = listener.accept().await?;
            let mut io = BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                ensure!(io.read_line(&mut headers).await? > 0);
            }
            let path = headers
                .lines()
                .next()
                .unwrap()
                .strip_prefix("GET ")
                .unwrap()
                .split(' ')
                .next()
                .unwrap();
            let (status, body) = match path.split('?').next().unwrap() {
                "/api/v1/nodes/n1" => (
                    "200 OK",
                    r#"{"kind":"Node","metadata":{"name":"n1","uid":"a"}}"#,
                ),
                "/api/v1/events" | "/api/v1/pods" => ("200 OK", r#"{"items":[]}"#),
                "/api/v1/nodes/n1/proxy/stats/summary" => (
                    "200 OK",
                    r#"{"node":{"nodeName":"n1","memory":{"workingSetBytes":1048576}}}"#,
                ),
                "/api/v1/nodes/n1/proxy/runningpods/" => ("200 OK", r#"{"items":[{}]}"#),
                "/api/v1/nodes/n1/proxy/metrics/cadvisor"
                | "/api/v1/nodes/n1/proxy/metrics/probes" => ("403 Forbidden", "denied"),
                "/api/v1/nodes/n1/proxy/logs/" => {
                    ensure!(paths.len() == 7 && path.ends_with("?query=worker&tailLines=200"));
                    ("200 OK", "ok\x1b[31m\n")
                }
                _ => anyhow::bail!("unexpected path {path}"),
            };
            ensure!(paths.insert(path.to_owned()));
            io.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
        }
        anyhow::Ok(())
    });
    let obj = super::objects::ObjRef {
        res: super::resources::builtins()
            .into_iter()
            .find(|r| r.kind == "Node")
            .unwrap(),
        ns: String::new(),
        name: "n1".into(),
    };
    tokio::time::timeout(Duration::from_secs(6), async {
        let lines = describe(&endpoint, &obj).await?.join("\n");
        assert!(
            lines.contains("n1") && lines.contains("1Mi") && lines.contains("Running Pods"),
            "{lines}"
        );
        assert!(!lines.contains("Container RSS"));
        let log = logs(&endpoint, "n1", "worker").await?;
        assert!(log[0].contains("ok") && !log[0].contains('\x1b'));
        server.await?
    })
    .await?
}
