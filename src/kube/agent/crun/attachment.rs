//! Container attach sessions shared by ordinary crun nodes and microVM guests.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use futures_util::{StreamExt, stream};
use hyper::body::Bytes;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::net::UnixStream;

use super::super::runtime::ExecSession;
use crate::docker::attach;

const ATTACH_ID_PREFIX: &str = "attach-";

pub(super) fn validate_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == 32 && id.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "invalid guest object ID {id:?}"
    );
    Ok(())
}

pub(super) fn attach_attempt(id: &str) -> Result<Option<&str>> {
    let Some(attempt) = id.strip_prefix(ATTACH_ID_PREFIX) else { return Ok(None) };
    validate_id(attempt)?;
    Ok(Some(attempt))
}

/// Only an explicit stdin shutdown sends EOF. A disconnected client drops the pipe.
pub(in crate::kube::agent) struct InputPipe {
    pipe: DuplexStream,
    eof: Arc<AtomicBool>,
}

pub(in crate::kube::agent) fn input_pipe() -> (InputPipe, DuplexStream, Arc<AtomicBool>) {
    let (pipe, reader) = tokio::io::duplex(16 * 1024);
    let eof = Arc::new(AtomicBool::new(false));
    (InputPipe { pipe, eof: eof.clone() }, reader, eof)
}

impl AsyncWrite for InputPipe {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.pipe).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.eof.store(true, Ordering::Release);
        Pin::new(&mut self.pipe).poll_shutdown(cx)
    }
}

/// Tie the independent input pump to the output stream's lifetime.
pub(in crate::kube::agent) struct InputTask(pub tokio::task::JoinHandle<()>);

impl Drop for InputTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) async fn resize(socket: &Path, rows: u16, cols: u16) -> Result<()> {
    let mut client = attach::connect(socket, Duration::from_millis(500)).await?;
    client.write_all(&attach::frame(2, format!("{rows} {cols}").as_bytes())).await?;
    client.shutdown().await?;
    Ok(())
}

pub(super) fn session(attempt: &str, connection: UnixStream, stdin: bool, keep_stdin_open: bool) -> ExecSession {
    let (reader, mut writer) = connection.into_split();
    let detach = Arc::new(tokio::sync::Notify::new());
    let (input, input_task): (Pin<Box<dyn AsyncWrite + Send>>, _) = if stdin {
        let (input, mut source, eof) = input_pipe();
        let detach = detach.clone();
        let task = InputTask(tokio::spawn(async move {
            let _ = async {
                let mut bytes = [0; 16 * 1024];
                loop {
                    let len = source.read(&mut bytes).await?;
                    if len == 0 {
                        if eof.load(Ordering::Acquire) {
                            if keep_stdin_open {
                                // Detach only after forwarding all buffered bytes. The
                                // container can then accept stdin from another session.
                                detach.notify_one();
                            } else {
                                writer.write_all(&attach::frame(1, b"")).await?;
                            }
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
    let output = output.take_until(detach.notified_owned());
    ExecSession { id: format!("{ATTACH_ID_PREFIX}{attempt}"), output: Box::pin(output), input }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::GUEST_ATTACH_SOCKET;
    use tokio::net::UnixListener;

    const ATTEMPT: &str = "0123456789abcdef0123456789abcdef";

    #[tokio::test]
    async fn persistent_stdin_attach_drains_input_then_detaches_without_container_eof() -> Result<()> {
        let (client, mut shim) = UnixStream::pair()?;
        let mut session = session(ATTEMPT, client, true, true);
        tokio::time::timeout(Duration::from_secs(2), async {
            session.input.write_all(b"hello").await?;
            session.input.shutdown().await?;
            assert_eq!(attach::read_frame_checked(&mut shim).await?, Some((0, b"hello".to_vec())));
            assert_eq!(attach::read_frame_checked(&mut shim).await?, None, "sent EOF to the container");
            assert!(session.output.next().await.is_none(), "attach waited for container exit");
            Ok::<_, anyhow::Error>(())
        }).await?
    }

    #[tokio::test]
    async fn guest_attach_preserves_stdin_eof_and_output_channels() -> Result<()> {
        let (guest, mut shim) = UnixStream::pair()?;
        let mut session = session(ATTEMPT, guest, true, false);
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
        let session = session(ATTEMPT, guest, true, false);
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
