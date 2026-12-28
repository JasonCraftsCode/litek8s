//! Measurements taken by the private controller, never by a user-supplied
//! harness. Fixture counters and prices are separate from measured resources.
use super::*;
use crate::pilot::usage::{Amount, Evidence, Ledger, Tokens};
use sha2::{Digest, Sha256};
use std::time::Instant;

pub(super) fn sha(data: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(data))
}

#[cfg(target_os = "macos")]
fn resources(pid: u32) -> Result<Value> {
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    unsafe extern "C" {
        fn mach_timebase_info(info: *mut Timebase) -> i32;
    }
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    let mut clock = Timebase { numer: 0, denom: 0 };
    let pid = i32::try_from(pid)?;
    // SAFETY: pid belongs to the unreaped trial child, which is waiting
    // for this controller. The V4 flavor writes the matching libc struct
    // through Darwin's opaque buffer argument. Both buffers remain local.
    let usage = unsafe {
        ensure!(
            libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast()) == 0,
            "worker_resource_observation_failed"
        );
        ensure!(
            mach_timebase_info(&mut clock) == 0 && clock.denom != 0,
            "missing_mach_timebase"
        );
        info.assume_init()
    };
    let ticks = u128::from(usage.ri_user_time) + u128::from(usage.ri_system_time);
    let cpu_ns = u64::try_from(ticks * u128::from(clock.numer) / u128::from(clock.denom))?;
    Ok(
        json!({"cpuNanos":cpu_ns,"peakPhysicalFootprintBytes":usage.ri_lifetime_max_phys_footprint,
        "sample":"last-private-frame","guestMemoryBytes":null}),
    )
}

#[cfg(not(target_os = "macos"))]
fn resources(_: u32) -> Result<Value> {
    anyhow::bail!("missing_darwin_resource_observer")
}

pub(super) struct Trace {
    start: Instant,
    pid: u32,
    first_tool: Option<u64>,
    bodies: Vec<Value>,
    calls: Vec<String>,
    denials: BTreeMap<&'static str, &'static str>,
    discovery: Value,
    mcp: Value,
    resources: Value,
    worker_bytes: u64,
    provider: Ledger,
    pending: Option<String>,
}

// Fixture rates per token. A complete scripted response uses 8 cached
// tokens within 40 input and 2 reasoning tokens within 8 output.
const MAX_MICROS: u64 = 64 * 2 + 16 * 6;
const FIXTURE_MICROS: u64 = (40 - 8) * 2 + 8 + (8 - 2) * 4 + 2 * 6;

pub(super) fn usage() -> Value {
    json!({"prompt_tokens":40,"completion_tokens":8,"total_tokens":48,
        "prompt_tokens_details":{"cached_tokens":8,"cache_write_tokens":0},
        "completion_tokens_details":{"reasoning_tokens":2}})
}

impl Trace {
    pub(super) fn start(pid: u32, start: Instant) -> Self {
        Self {
            pid,
            start,
            first_tool: None,
            bodies: vec![],
            calls: vec![],
            denials: BTreeMap::new(),
            discovery: Value::Null,
            mcp: Value::Null,
            resources: Value::Null,
            worker_bytes: 0,
            provider: Ledger::new(Amount {
                micros: 4 * MAX_MICROS,
                requests: 4,
                tokens: 4 * 80,
                outbound_bytes: 4 * 32768,
            }),
            pending: None,
        }
    }

    pub(super) fn discovery(&mut self, catalog: &[Value]) -> Result<()> {
        self.mcp = json!({"sha256":sha(serde_jcs::to_vec(&catalog)?),
            "tools":catalog.iter().map(|v|&v["name"]).collect::<Vec<_>>()});
        Ok(())
    }

    pub(super) fn record(&mut self, kind: &str, bytes: usize, frame: &Value) -> Result<()> {
        self.worker_bytes += bytes as u64;
        self.resources = resources(self.pid)?;
        match kind {
            "model" => {
                let raw = frame["body"].as_str().context("missing_wire_body")?;
                self.bodies
                    .push(json!({"sha256":sha(raw),"bytes":raw.len(),"admitted":false}));
            }
            "discovery" => self.discovery = frame["names"].clone(),
            "tool" => {
                if self.first_tool.is_none() {
                    self.first_tool = Some(self.start.elapsed().as_micros().try_into()?);
                }
                self.calls.push(
                    frame["name"]
                        .as_str()
                        .context("missing_tool_alias")?
                        .to_owned(),
                );
            }
            _ => {}
        }
        Ok(())
    }

    /// Record the SDK-specific extraction before checking admission. A
    /// denied request must remain visible for comparison against discovery.
    pub(super) fn inspect(&mut self, normalized: &[u8]) -> Result<()> {
        let request: Value = serde_json::from_slice(normalized)?;
        let tools = request["tools"].as_array().context("missing_wire_tools")?;
        let body = self.bodies.last_mut().context("missing_capture")?;
        body["tools"] = json!(tools.iter().map(|t| &t["name"]).collect::<Vec<_>>());
        body["schemasSha256"] = json!(sha(serde_jcs::to_vec(&tools)?));
        Ok(())
    }

    pub(super) fn denied<T>(
        &mut self,
        operation: &'static str,
        result: Result<T>,
        expected: &'static str,
    ) -> Result<()> {
        ensure!(
            result.is_err_and(|err| err.to_string() == expected),
            "unexpected_denial {operation}"
        );
        ensure!(
            self.denials.insert(operation, expected).is_none(),
            "duplicate_denial"
        );
        Ok(())
    }

    pub(super) fn admit(&mut self) -> Result<()> {
        ensure!(self.pending.is_none(), "unfinished_scripted_model_request");
        let turn = self.bodies.len().to_string();
        let body = self.bodies.last_mut().context("missing_capture")?;
        let bytes = body["bytes"].as_u64().context("missing_size")?;
        self.provider
            .reserve(&turn, Amount::call(MAX_MICROS, 80, bytes))?;
        body["admitted"] = json!(true);
        self.pending = Some(turn);
        Ok(())
    }

    pub(super) fn settle(&mut self) -> Result<()> {
        let turn = self.pending.take().context("unissued_scripted_response")?;
        let body = self.bodies.last().context("missing_capture")?;
        let tokens = Tokens {
            input: Some(40),
            output: Some(8),
            reasoning: Some(2),
            cache_read: Some(8),
            cache_write: Some(0),
            reasoning_in_output: true,
            cache_in_input: true,
        };
        self.provider.settle(
            &turn,
            Evidence {
                receipt: digest(&(&turn, body, &tokens))?,
                usage: Amount::call(
                    FIXTURE_MICROS,
                    48,
                    body["bytes"].as_u64().context("missing_size")?,
                ),
                native_tokens: Some(tokens),
            },
        )?;
        Ok(())
    }

    pub(super) fn finish(self, admissions: u64) -> Result<Value> {
        let spent = self.provider.spent();
        let unknown = u64::from(self.pending.is_some());
        ensure!(
            spent.requests + unknown == admissions,
            "capture_count_mismatch"
        );
        Ok(
            json!({"modelRequests":self.bodies,"provider":"scripted","mcp":self.mcp,
            "deniedAtGateway":self.denials,"sdkDiscovery":self.discovery,"toolCalls":self.calls,"workerBytes":self.worker_bytes,
            "firstToolMicros":self.first_tool,"resources":self.resources,
            "usage":{"source":"fixed-fixture","perCompleteTurn":usage(),
                "chargedMicros":spent.micros,"heldMicros":unknown*MAX_MICROS,
                "knownTokens":spent.tokens,"unknownTurns":unknown}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cancelled_stream_cannot_be_counted_as_a_free_success() -> Result<()> {
        let mut t = Trace::start(1, Instant::now());
        for _ in 0..2 {
            t.bodies.push(json!({"bytes":42}));
            t.admit()?;
            t.settle()?;
        }
        t.bodies.push(json!({"bytes":42}));
        t.admit()?;
        let summary = t.finish(3)?;
        assert_eq!(summary["usage"]["unknownTurns"], 1);
        assert_eq!(summary["usage"]["heldMicros"], 224);
        assert_eq!(summary["usage"]["chargedMicros"], 216);
        assert_eq!(summary["usage"]["knownTokens"], 96);
        Ok(())
    }
}
