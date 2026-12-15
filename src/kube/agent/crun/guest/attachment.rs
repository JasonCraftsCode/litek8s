//! Relay microVM attach sessions to the container's guest-local shim.

use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures_util::stream;
use hyper::body::Bytes;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

use super::super::super::microvm::stream::{InputTask, input_pipe};
use super::super::super::runtime::{ContainerSpec, ExecSession, PodRuntime};
use super::super::{GUEST_ATTACH_SOCKET, read_json, write_json};
use super::{GuestCrun, validate_id};
use crate::docker::attach;

const ATTACH_CONFIG: &str = "attach.json";
const ATTACH_ID_PREFIX: &str = "attach-";

#[derive(Deserialize, Serialize)]
struct AttachOptions {
    stdin: bool,
    tty: bool,
}

pub(super) fn prepare(dir: &Path, spec: &ContainerSpec) -> Result<()> {
    write_json(&dir.join(ATTACH_CONFIG), &AttachOptions { stdin: spec.stdin, tty: spec.tty })
}

pub(in crate::kube::agent::crun) fn attach_attempt(id: &str) -> Result<Option<&str>> {
    let Some(attempt) = id.strip_prefix(ATTACH_ID_PREFIX) else { return Ok(None) };
    validate_id(attempt)?;
    Ok(Some(attempt))
}

fn attach_options(dir: &Path) -> Result<AttachOptions> {
    read_json(&dir.join(ATTACH_CONFIG)).context("guest container has no attach configuration")
}

fn socket_path(dir: &Path) -> Result<PathBuf> {
    let socket = dir.join(GUEST_ATTACH_SOCKET);
    ensure!(socket.symlink_metadata()?.file_type().is_socket(), "guest attach endpoint is not a Unix socket");
    Ok(socket)
}

impl GuestCrun {
    pub(crate) async fn exec(&self, id: &str, command: Vec<String>, tty: bool, stdin: bool) -> Result<ExecSession> {
        validate_id(id)?;
        if !command.is_empty() {
            return self.pods.exec(id, command, tty, stdin).await;
        }
        ensure!(self.pods.shim_pid(id).is_some(), "guest container is not running");
        let dir = self.pods.container_dir(id);
        let options = attach_options(&dir)?;
        ensure!(!tty || options.tty, "guest container has no terminal");
        ensure!(!stdin || options.stdin, "guest container was started without stdin");
        let socket = socket_path(&dir).context("locate the guest attach socket")?;
        let connection = attach::connect(&socket, Duration::from_millis(500)).await.context("connect to the guest attach socket")?;
        Ok(session(id, connection, stdin))
    }

    pub(crate) async fn exec_exit_code(&self, id: &str) -> Result<Option<i64>> {
        match attach_attempt(id)? {
            Some(attempt) => Ok(self.pods.inspect(attempt).await?.and_then(|info| info.exit_code)),
            None => self.pods.exec_exit_code(id).await,
        }
    }

    pub(crate) async fn resize_exec(&self, id: &str, width: u16, height: u16) -> Result<()> {
        let Some(attempt) = attach_attempt(id)? else { return self.pods.resize_exec(id, width, height).await };
        let dir = self.pods.container_dir(attempt);
        if attach_options(&dir)?.tty {
            resize(&socket_path(&dir)?, height, width).await?;
        }
        Ok(())
    }
}

pub(in crate::kube::agent::crun) async fn resize(socket: &Path, rows: u16, cols: u16) -> Result<()> {
    let mut client = attach::connect(socket, Duration::from_millis(500)).await?;
    client.write_all(&attach::frame(2, format!("{rows} {cols}").as_bytes())).await?;
    client.shutdown().await?;
    Ok(())
}

pub(in crate::kube::agent::crun) fn session(attempt: &str, connection: UnixStream, stdin: bool) -> ExecSession {
    let (reader, mut writer) = connection.into_split();
    let (input, input_task): (Pin<Box<dyn AsyncWrite + Send>>, _) = if stdin {
        let (input, mut source, eof) = input_pipe();
        let task = InputTask(tokio::spawn(async move {
            let _ = async {
                let mut bytes = [0; 16 * 1024];
                loop {
                    let len = source.read(&mut bytes).await?;
                    if len == 0 {
                        if eof.load(Ordering::Acquire) {
                            writer.write_all(&attach::frame(1, b"")).await?;
                        }
                        return Ok::<_, std::io::Error>(());
                    }
                    writer.write_all(&attach::frame(0, &bytes[..len])).await?;
                }
            }.await;
        }));
        (Box::pin(input), Some(task))
    } else {
        drop(writer);
        (Box::pin(tokio::io::sink()), None)
    };
    let output = stream::try_unfold((reader, input_task), |(mut reader, input_task)| async move {
        match attach::read_frame_checked(&mut reader).await? {
            Some((channel @ (1 | 2), bytes)) => Ok(Some(((channel, Bytes::from(bytes)), (reader, input_task)))),
            Some((3, code)) => {
                std::str::from_utf8(&code)?.parse::<i64>().context("invalid exit status from guest attach socket")?;
                Ok(None)
            }
            Some(_) => bail!("invalid output frame from guest attach socket"),
            None => bail!("guest attach socket disconnected before container exit"),
        }
    });
    ExecSession { id: format!("{ATTACH_ID_PREFIX}{attempt}"), output: Box::pin(output), input }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use tokio::net::UnixListener;

    const ATTEMPT: &str = "0123456789abcdef0123456789abcdef";

    #[tokio::test]
    async fn guest_attach_preserves_stdin_eof_and_output_channels() -> Result<()> {
        let (guest, mut shim) = UnixStream::pair()?;
        let mut session = session(ATTEMPT, guest, true);
        assert_eq!(attach_attempt(&session.id)?, Some(ATTEMPT));
        assert!(attach_attempt("attach-../attach.sock").is_err());
        session.input.write_all(b"ping").await?;
        session.input.shutdown().await?;
        assert_eq!(attach::read_frame_checked(&mut shim).await?, Some((0, b"ping".to_vec())));
        assert_eq!(attach::read_frame_checked(&mut shim).await?, Some((1, Vec::new())));
        for (channel, bytes) in [(1, b"stdout".as_slice()), (2, b"stderr"), (3, b"0")] {
            shim.write_all(&attach::frame(channel, bytes)).await?;
        }
        assert_eq!(session.output.next().await.transpose()?, Some((1, Bytes::from_static(b"stdout"))));
        assert_eq!(session.output.next().await.transpose()?, Some((2, Bytes::from_static(b"stderr"))));
        assert!(session.output.next().await.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn guest_attach_disconnect_drops_the_socket_without_stdin_eof() -> Result<()> {
        let (guest, mut shim) = UnixStream::pair()?;
        let session = session(ATTEMPT, guest, true);
        drop(session);
        let frame = tokio::time::timeout(Duration::from_secs(1), attach::read_frame_checked(&mut shim)).await??;
        assert_eq!(frame, None);
        Ok(())
    }

    #[tokio::test]
    async fn guest_attach_resize_uses_shim_terminal_dimensions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join(GUEST_ATTACH_SOCKET);
        let listener = UnixListener::bind(&socket)?;
        resize(&socket, 37, 91).await?;
        let (mut shim, _) = listener.accept().await?;
        assert_eq!(attach::read_frame_checked(&mut shim).await?, Some((2, b"37 91".to_vec())));
        Ok(())
    }
}
