//! The scripted worker runs in a fresh process, with no shared catalog,
//! account settings, inherited credentials or provider connection. Capture
//! both directions over a private socket pair with bounded frames.
use anyhow::{Result, ensure};
use litek8s_actors::harness::ScriptedGateway;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Command, Stdio},
    time::Duration,
};

const CHILD: &str = "LITEK8S_TEST_WORKER";
const LIMIT: usize = 65536;

fn receive(mut input: impl Read) -> Result<Vec<u8>> {
    let mut prefix = [0; 4];
    input.read_exact(&mut prefix)?;
    let length = u32::from_be_bytes(prefix) as usize;
    ensure!(length <= LIMIT, "oversize_frame");
    let mut frame = vec![0; length];
    input.read_exact(&mut frame)?;
    Ok(frame)
}

fn send(mut out: impl Write, message: &[u8]) -> Result<()> {
    ensure!(message.len() <= LIMIT, "oversize_frame");
    out.write_all(&(message.len() as u32).to_be_bytes())?;
    out.write_all(message)?;
    out.flush()?;
    Ok(())
}

fn worker() -> Result<()> {
    let mut reader = io::stdin().lock();
    let mut writer = io::stderr().lock();
    // Only the driver revision and a filtered MCP response reach this
    // worker. Build the model bytes independently of the reference mapper.
    let adapter = receive(&mut reader)?;
    let prefix = match adapter.as_slice() {
        b"goose@1" => "workspace__",
        b"rig@1" => "",
        b"pi@1" => "workspace_",
        _ => anyhow::bail!("unexpected_adapter"),
    };
    let list =
        serde_jcs::to_vec(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))?;
    send(&mut writer, &list)?;
    let discovery: Value = serde_json::from_slice(&receive(&mut reader)?)?;
    let definitions = discovery["result"]["tools"].as_array().unwrap();
    let tools = definitions
        .iter()
        .map(|tool| {
            let name = tool["name"].as_str().unwrap();
            json!({"name":format!("{prefix}{name}"),"parameters":tool["inputSchema"]})
        })
        .collect::<Vec<_>>();
    let model = json!({"model":"code-review","tools":tools});
    let mut hidden = model.clone();
    hidden["tools"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"load_skill","parameters":{"type":"object"}}));
    send(&mut writer, &serde_jcs::to_vec(&hidden)?)?;
    let cached = serde_jcs::to_vec(&model)?;
    send(&mut writer, &cached)?;
    // Wait for revocation, then replay the same previously valid bytes.
    ensure!(receive(&mut reader)? == b"revoked", "missing_fence");
    send(&mut writer, &list)?;
    send(&mut writer, &cached)?;
    // An excessive length must be rejected before reading any payload.
    writer.write_all(&((LIMIT + 1) as u32).to_be_bytes())?;
    writer.flush()?;
    Ok(())
}

fn capture(adapter: &str, empty: bool, mut socket: UnixStream) -> Result<()> {
    let mut gate = ScriptedGateway::new(adapter, empty)?;
    send(&mut socket, adapter.as_bytes())?;
    let discovery = gate.list_tools(&receive(&mut socket)?)?;
    let surface: Value = serde_json::from_slice(&discovery)?;
    let names = surface["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    if empty {
        assert!(names.is_empty())
    } else {
        assert_eq!(names, ["read_file", "propose_patch", "request_test"]);
    }
    send(&mut socket, &discovery)?;
    let hidden = receive(&mut socket)?;
    ensure!(
        gate.model(&hidden).is_err() && gate.model_calls() == 0,
        "hidden_tool_admitted"
    );
    let valid = receive(&mut socket)?;
    gate.model(&valid)?;
    gate.revoke();
    send(&mut socket, b"revoked")?;
    ensure!(
        gate.list_tools(&receive(&mut socket)?).is_err(),
        "stale_discovery"
    );
    let replay = receive(&mut socket)?;
    ensure!(
        valid == replay && gate.model(&replay).is_err() && gate.model_calls() == 1,
        "stale_model_request"
    );
    assert_eq!(
        receive(&mut socket).unwrap_err().to_string(),
        "oversize_frame"
    );
    Ok(())
}

#[test]
fn capture_scripted_worker_on_private_channel() -> Result<()> {
    if env::var_os(CHILD).is_some() {
        return worker();
    }
    for adapter in ["goose@1", "rig@1", "pi@1"] {
        for empty in [false, true] {
            let (local, remote) = UnixStream::pair()?;
            for socket in [&local, &remote] {
                socket.set_read_timeout(Some(Duration::from_secs(10)))?;
                socket.set_write_timeout(Some(Duration::from_secs(10)))?;
            }
            // Keep the test runner's own stdout separate from the wire.
            let directory = tempfile::tempdir()?;
            let mut child = Command::new(env::current_exe()?)
                .args([
                    "--exact",
                    "capture_scripted_worker_on_private_channel",
                    "--nocapture",
                ])
                .current_dir(directory.path())
                .env_clear()
                .env(CHILD, "1")
                .stdin(Stdio::from(OwnedFd::from(remote.try_clone()?)))
                .stderr(Stdio::from(OwnedFd::from(remote)))
                .stdout(Stdio::null())
                .spawn()?;
            let captured = capture(adapter, empty, local);
            if captured.is_err() {
                let _ = child.kill();
            }
            let status = child.wait()?;
            captured?;
            ensure!(status.success(), "scripted worker failed {status}");
        }
    }
    Ok(())
}
