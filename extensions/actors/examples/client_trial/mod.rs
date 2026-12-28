//! Disposable loopback client trace. The Python peer independently verifies
//! the order, scope, body and count of all requests, including failure paths.
use crate::Client;
use anyhow::{Context, Result, ensure};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::body::{Body, Bytes};
use serde_json::{Value, json};
use std::{
    io::Write,
    net::Ipv4Addr,
    time::{Duration, Instant},
};

const JOBS: &str = "/apis/batch/v1/namespaces/trial/jobs";
const ACCOUNTS: &str = "/api/v1/namespaces/trial/serviceaccounts";
const PODS: &str = "/api/v1/namespaces/trial/pods";
const NAME: &str = "agent-trial";
const POD: &str = "agent-trial-1";
const LIMIT: usize = 4 * 1024 * 1024;

pub struct Reply(StatusCode, Value);

pub async fn reply<B>(res: Response<B>) -> Result<Reply>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let status = res.status();
    let data = Limited::new(res.into_body(), LIMIT)
        .collect()
        .await
        .map_err(|error| match error.downcast::<LengthLimitError>() {
            Ok(limit) => anyhow::Error::new(*limit),
            Err(other) => anyhow::Error::from_boxed(other),
        })?
        .to_bytes();
    Ok(Reply(status, serde_json::from_slice(&data)?))
}

impl Client {
    async fn api(&self, method: Method, path: &str, body: Value) -> Result<Reply> {
        let content = if method == Method::PATCH {
            "application/json-patch+json"
        } else {
            "application/json"
        };
        let data = if body.is_null() {
            vec![]
        } else {
            serde_json::to_vec(&body)?
        };
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", "Bearer trial-only")
            .header("content-type", content)
            .body(data)?;
        tokio::time::timeout(Duration::from_secs(3), self.send(req)).await?
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let Reply(code, value) = self.api(Method::GET, path, Value::Null).await?;
        ensure!(code == StatusCode::OK, "read refused");
        Ok(value)
    }

    async fn delete(&self, path: &str, uid: &str, version: &str) -> Result<()> {
        let options = json!({"kind":"DeleteOptions","apiVersion":"v1","propagationPolicy":"Background",
            "preconditions":{"uid":uid,"resourceVersion":version}});
        let Reply(code, _) = self.api(Method::DELETE, path, options).await?;
        ensure!(code == StatusCode::OK);
        Ok(())
    }

    async fn trace(&self, mode: &str) -> Result<Option<u128>> {
        let clock = Instant::now();
        let job_path = format!("{JOBS}/{NAME}");
        let account_path = format!("{ACCOUNTS}/{NAME}");
        let template = json!({"serviceAccountName":NAME,"automountServiceAccountToken":false,
            "restartPolicy":"Never","containers":[{"name":"agent","image":format!("trial.invalid/worker@sha256:{}", "a".repeat(64))}]});
        let job = json!({"apiVersion":"batch/v1","kind":"Job","metadata":{"name":NAME},
            "spec":{"suspend":true,"parallelism":1,"backoffLimit":0,"template":{"spec":template}}});
        let current = if mode == "recover" {
            // A new process has only its stable attempt key. Never repeat the POST.
            self.get(&job_path).await?
        } else {
            let answer = self.api(Method::POST, JOBS, job.clone()).await;
            if mode == "lost" {
                ensure!(answer.is_err(), "expected a dropped create reply");
                return Ok(None);
            }
            let Reply(code, value) = answer?;
            ensure!(code == StatusCode::CREATED);
            value
        };
        ensure!(current["spec"] == job["spec"] && named(&current, NAME, "job-1"));
        let owner = json!({"kind":"Job","apiVersion":"batch/v1","name":NAME,"uid":"job-1"});
        let sa = json!({"apiVersion":"v1","kind":"ServiceAccount",
            "metadata":{"name":NAME,"ownerReferences":[owner]},"automountServiceAccountToken":false});
        let Reply(code, created) = self.api(Method::POST, ACCOUNTS, sa).await?;
        ensure!(code == StatusCode::CREATED && named(&created, NAME, "sa-1"));
        // Local registration barrier only. No real workload is activated.
        let observed = self.get(&job_path).await?;
        if !named(&observed, NAME, "job-1") {
            return Ok(None);
        }
        ensure!(observed == current && self.get(&account_path).await? == created);
        let patch = json!([
            {"op":"test","path":"/metadata/uid","value":"job-1"},
            {"op":"test","path":"/metadata/resourceVersion","value":"2"},
            {"op":"test","path":"/spec/suspend","value":true},
            {"op":"test","path":"/spec/template","value":job["spec"]["template"]},
            {"op":"replace","path":"/spec/suspend","value":false}
        ]);
        let Reply(code, active) = self.api(Method::PATCH, &job_path, patch).await?;
        ensure!(
            code == StatusCode::OK
                && named(&active, NAME, "job-1")
                && active["spec"]["suspend"] == false
        );

        // Field-selector relisting is a transport probe. The deployed runner
        // gets approved Pod identities from the verifier, not a Pod cache.
        let scope = format!("{PODS}?fieldSelector=metadata.name%3D{POD}&limit=1");
        let mut list = self
            .api(
                Method::GET,
                &format!("{scope}&resourceVersion=1"),
                Value::Null,
            )
            .await?;
        if list.0 == StatusCode::GONE {
            list = self.api(Method::GET, &scope, Value::Null).await?;
        }
        ensure!(
            list.0 == StatusCode::OK && list.1["items"].as_array().is_some_and(|v| v.len() == 1)
        );
        let pod = &list.1["items"][0];
        ensure!(named(pod, POD, "pod-1") && pod["metadata"]["ownerReferences"] == json!([owner]));
        let path = format!("{PODS}/{POD}");
        let observation = self.get(&path).await?;
        if !ready(&observation, pod) {
            ensure!(named(&observation, POD, "pod-1") && ready(&self.get(&path).await?, pod));
        }
        let ready_us = clock.elapsed().as_micros();

        // Cancellation follows a second check against the registered UIDs.
        if self.get(&job_path).await? != active || self.get(&account_path).await? != created {
            return Ok(Some(ready_us)); // fence cleanup when either object changes
        }
        self.delete(&account_path, "sa-1", "3").await?;
        self.delete(&job_path, "job-1", "4").await?;
        ensure!(self.api(Method::GET, &job_path, Value::Null).await?.0 == StatusCode::NOT_FOUND);
        if mode == "recover" {
            ensure!(self.api(Method::GET, &path, Value::Null).await?.0 == StatusCode::FORBIDDEN);
            ensure!(
                self.get(&path)
                    .await
                    .is_err_and(|e| e.is::<LengthLimitError>()),
                "expected a response exceeding the 4 MiB limit"
            );
        }
        Ok(Some(ready_us))
    }
}

fn named(value: &Value, name: &str, uid: &str) -> bool {
    let m = &value["metadata"];
    m["name"] == name && m["uid"] == uid && m["deletionTimestamp"].is_null()
}

fn ready(value: &Value, pod: &Value) -> bool {
    value["metadata"] == pod["metadata"]
        && value["status"]["phase"] == "Running"
        && value["status"]["conditions"] == json!([{"type":"Ready","status":"True"}])
}

#[tokio::main(flavor = "current_thread")]
pub async fn run() -> Result<()> {
    ensure!(
        cfg!(all(actors_optimized_release, not(debug_assertions))),
        "measurements require an optimized --release build"
    );
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().context("loopback port")?.parse()?;
    let ca = std::fs::read(args.next().context("temporary root DER")?)?;
    let mode = args.next().context("trace")?;
    ensure!(
        matches!(
            mode.as_str(),
            "normal" | "lost" | "recover" | "replace" | "swap"
        ) && args.next().is_none()
    );
    let client = Client::new((Ipv4Addr::LOCALHOST, port).into(), ca)?;
    let ready = client.trace(&mode).await?;
    println!(
        "{}",
        json!({"client":Client::NAME,"mode":mode,"readyUs":ready,"release":!cfg!(debug_assertions)})
    );
    std::io::stdout().flush()?;
    // Keep a warm client and its runtime alive while the parent samples /proc.
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(660), async {
        use tokio::io::AsyncBufReadExt;
        tokio::io::BufReader::new(tokio::io::stdin())
            .read_line(&mut line)
            .await
    })
    .await??;
    ensure!(line == "stop\n");
    drop(client);
    Ok(())
}
