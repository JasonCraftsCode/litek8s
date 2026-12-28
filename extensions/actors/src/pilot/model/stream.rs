//! Narrow OpenAI-compatible chat stream. Require an operator-enrolled route
//! with independently enforced maxima and separate signed billing evidence.
//! Text only. Tool calls and provider-hosted operations have no dispatch path.
use super::*;
use reqwest::{Certificate, Client, header, redirect, retry, tls};
use std::{future::Future, time::Duration};
use tokio::time::interval;

const MAX_WIRE: usize = 256 * 1024;
const MAX_EVENT: usize = 16 * 1024;

/// An authenticated coordinator boundary. The connector gets no database
/// handle or ability to issue another permit when a connection drops.
pub trait Guard {
    fn check(&self, scope: &str) -> Result<()>;
    fn observe(&self, observation: Observation<'_>) -> Result<()>;
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation<'a> {
    pub(super) operation: &'a str,
    pub(super) scope: &'a str,
    pub(super) provider: &'a str,
    pub(super) counters: Tokens,
    pub(super) reported_total: Option<u64>,
}

pub struct Connector {
    route: Route,
    client: Client,
    auth: header::HeaderValue,
}

impl Connector {
    /// Credential and CA are injected by the private connector deployment.
    /// The worker cannot choose URLs, provider identities, headers or options.
    pub fn new(route: Route, ca: &[u8], credential: &str) -> Result<Self> {
        route.validate()?;
        ensure!(
            hex::encode(Sha256::digest(ca)) == route.ca_sha256,
            "wrong_model_ca"
        );
        ensure!(
            !credential.is_empty()
                && credential.len() <= 4096
                && credential.bytes().all(|b| b.is_ascii_graphic()),
            "missing_model_credential"
        );
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {credential}"))?;
        auth.set_sensitive(true);
        let roots = Certificate::from_pem_bundle(ca)?;
        ensure!(!roots.is_empty(), "missing_model_ca");
        let client = Client::builder()
            .https_only(true)
            .http1_only()
            .tls_version_min(tls::Version::TLS_1_3)
            .tls_certs_only(roots)
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .pool_max_idle_per_host(2)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            route,
            client,
            auth,
        })
    }

    /// Release each bounded delta synchronously to a nonblocking downstream
    /// consumer only while its scope is live. Also poll when an upstream is
    /// silent, including DNS, connect and response-header waits.
    pub async fn stream(
        &self,
        permit: Permit,
        guard: &impl Guard,
        mut deliver: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            permit.route == digest(&self.route)?
                && permit.request == hex::encode(Sha256::digest(&permit.body)),
            "model_route_changed"
        );
        guard.check(&permit.scope)?;
        let request = self
            .client
            .post(format!("{}/v1/chat/completions", self.route.origin))
            .header(header::AUTHORIZATION, self.auth.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "text/event-stream")
            .header("idempotency-key", &permit.operation)
            .body(permit.body);
        let mut response = guarded(request.send(), guard, &permit.scope).await??;
        let headers = response.headers();
        ensure!(
            response.status() == 200
                && headers.get_all(header::CONTENT_TYPE).iter().count() == 1
                && headers[header::CONTENT_TYPE].to_str()?.split(';').next()
                    == Some("text/event-stream")
                && !headers.contains_key(header::CONTENT_ENCODING)
                && response
                    .content_length()
                    .is_none_or(|n| n <= MAX_WIRE as u64),
            "invalid_model_response"
        );
        let mut stream = Stream {
            route: &self.route,
            provider: None,
            stopped: false,
            usage: false,
            done: false,
            output: 0,
            operation: &permit.operation,
            scope: &permit.scope,
        };
        let mut line = Vec::new();
        let mut remaining = MAX_WIRE;
        while let Some(chunk) = guarded(response.chunk(), guard, &permit.scope).await?? {
            remaining = remaining
                .checked_sub(chunk.len())
                .context("oversize_model_stream")?;
            for byte in chunk {
                if byte != b'\n' {
                    ensure!(line.len() < MAX_EVENT, "oversize_model_event");
                    line.push(byte);
                    continue;
                }
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if !line.is_empty() && line.first() != Some(&b':') {
                    let payload = line
                        .strip_prefix(b"data: ")
                        .context("invalid_model_frame")?;
                    stream.event(payload, guard, &mut deliver)?;
                }
                line.clear();
            }
        }
        ensure!(stream.done && line.is_empty(), "truncated_model_stream");
        guard.check(&permit.scope)
    }
}

async fn guarded<F: Future>(request: F, guard: &impl Guard, scope: &str) -> Result<F::Output> {
    tokio::pin!(request);
    let mut tick = interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            biased;
            _=tick.tick()=>guard.check(scope)?,
            result=&mut request=>return Ok(result),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chunk {
    id: String,
    object: String,
    model: String,
    #[serde(rename = "created")]
    _created: u64,
    #[serde(rename = "system_fingerprint")]
    _fingerprint: Option<String>,
    choices: Vec<Choice>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    index: u32,
    delta: Delta,
    finish_reason: Option<String>,
    #[serde(default, rename = "logprobs")]
    _logprobs: Option<()>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    role: Option<String>,
    content: Option<String>,
    #[serde(default, rename = "refusal")]
    _refusal: Option<()>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
    prompt_tokens_details: Option<Input>,
    completion_tokens_details: Option<Output>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    cached_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    audio_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    reasoning_tokens: Option<u64>,
    audio_tokens: Option<u64>,
    accepted_prediction_tokens: Option<u64>,
    rejected_prediction_tokens: Option<u64>,
}

impl Usage {
    fn counters(&self, route: &Route) -> Result<Tokens> {
        let input = self.prompt_tokens_details.as_ref();
        let output = self.completion_tokens_details.as_ref();
        ensure!(
            [
                input.and_then(|d| d.audio_tokens),
                output.and_then(|d| d.audio_tokens),
                output.and_then(|d| d.accepted_prediction_tokens),
                output.and_then(|d| d.rejected_prediction_tokens)
            ]
            .into_iter()
            .flatten()
            .all(|n| n == 0),
            "unapproved_usage_dimension"
        );
        let native = Tokens {
            input: self.prompt_tokens,
            output: self.completion_tokens,
            reasoning: output.and_then(|d| d.reasoning_tokens),
            cache_read: input.and_then(|d| d.cached_tokens),
            cache_write: input.and_then(|d| d.cache_write_tokens),
            reasoning_in_output: route.reasoning_in_output,
            cache_in_input: route.cache_in_input,
        };
        if let (Some(total), Some(expected)) = (native.total()?, self.total_tokens) {
            ensure!(total == expected, "usage_total_conflict");
        }
        Ok(native)
    }
}

struct Stream<'a> {
    route: &'a Route,
    operation: &'a str,
    scope: &'a str,
    provider: Option<String>,
    stopped: bool,
    usage: bool,
    done: bool,
    output: u64,
}

impl Stream<'_> {
    fn event(
        &mut self,
        bytes: &[u8],
        guard: &impl Guard,
        deliver: &mut impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        ensure!(!self.done, "event_after_final");
        if bytes == b"[DONE]" {
            ensure!(self.stopped, "missing_model_stop");
            self.done = true;
            return Ok(());
        }
        let chunk: Chunk = serde_json::from_slice(bytes)?;
        ensure!(
            chunk.object == "chat.completion.chunk"
                && chunk.model == self.route.model
                && label(&chunk.id)
                && self.provider.as_ref().is_none_or(|id| id == &chunk.id),
            "model_stream_changed"
        );
        if self.provider.is_none() {
            guard.observe(Observation {
                operation: self.operation,
                scope: self.scope,
                provider: &chunk.id,
                reported_total: None,
                counters: Tokens {
                    reasoning_in_output: self.route.reasoning_in_output,
                    cache_in_input: self.route.cache_in_input,
                    ..Default::default()
                },
            })?;
            self.provider = Some(chunk.id.clone());
        }
        if let Some(usage) = chunk.usage {
            ensure!(
                self.stopped && !self.usage && chunk.choices.is_empty(),
                "invalid_usage_event"
            );
            guard.observe(Observation {
                operation: self.operation,
                scope: self.scope,
                provider: &chunk.id,
                reported_total: usage.total_tokens,
                counters: usage.counters(self.route)?,
            })?;
            self.usage = true;
            return Ok(());
        }
        let [choice] = chunk.choices.as_slice() else {
            anyhow::bail!("unexpected_model_choices")
        };
        ensure!(
            !self.stopped
                && choice.index == 0
                && choice
                    .delta
                    .role
                    .as_deref()
                    .is_none_or(|s| s == "assistant")
                && choice.finish_reason.as_deref().is_none_or(|s| s == "stop"),
            "invalid_model_delta"
        );
        self.stopped = choice.finish_reason.is_some();
        if let Some(text) = &choice.delta.content {
            self.output = self
                .output
                .checked_add(text.len() as u64)
                .context("output_overflow")?;
            ensure!(
                self.output <= self.route.max_output_bytes,
                "model_output_limit"
            );
            guard.check(self.scope)?;
            deliver(text)?;
        }
        Ok(())
    }
}
