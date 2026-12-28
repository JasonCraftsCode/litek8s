use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::stream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use super::super::crun::attachment::{InputTask, input_pipe};
use super::super::protocol::{Frame, Message, read_control, read_frame, write_control, write_frame};
use super::super::runtime::{ByteStream, ExecSession};
use super::stream::confirmed_output;
use super::wire::{MAX_CONTROL_FRAME, Operation, Reply, Request, STREAM, VERSION};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) struct Client {
    socket: PathBuf,
    boot_id: Option<String>,
}

impl Client {
    pub(super) fn new(socket: &Path, boot_id: Option<&str>) -> Self {
        Self { socket: socket.to_owned(), boot_id: boot_id.map(str::to_owned) }
    }

    async fn connect(&self) -> Result<UnixStream> {
        tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            let mut stream = UnixStream::connect(&self.socket).await
                .with_context(|| format!("connect to {}", self.socket.display()))?;
            stream.write_all(b"CONNECT 1025\n").await?;
            let mut line = Vec::with_capacity(16);
            while line.len() < 64 {
                let byte = stream.read_u8().await?;
                if byte == b'\n' {
                    if line.strip_prefix(b"OK ").is_some_and(|port| {
                        !port.is_empty() && port.iter().all(u8::is_ascii_digit)
                    }) {
                        return Ok(stream);
                    }
                    bail!("Dragonball rejected the guest vsock connection");
                }
                line.push(byte);
            }
            bail!("oversized Dragonball vsock handshake");
        }).await.context("Dragonball vsock handshake timed out")?
    }

    async fn request(&self, operation: Operation, timeout: Duration) -> Result<(UnixStream, Reply)> {
        let name = operation.name();
        let mut stream = self.connect().await.with_context(|| format!("connect for microVM {name}"))?;
        let reply = tokio::time::timeout(timeout, async {
            write_control(&mut stream, &Request { version: VERSION, expected_boot_id: self.boot_id.clone(), operation }).await?;
            read_control::<_, Reply>(&mut stream, MAX_CONTROL_FRAME).await
        }).await.with_context(|| format!("microVM {name} timed out after {timeout:?}"))?
            .with_context(|| format!("exchange microVM {name} request"))?
            .check()?;
        Ok((stream, reply))
    }

    pub(super) async fn call(&self, operation: Operation, timeout: Duration) -> Result<Reply> {
        let (_, reply) = self.request(operation, timeout).await?;
        Ok(reply)
    }

    pub(super) async fn output(&self, operation: Operation) -> Result<ByteStream> {
        let (socket, reply) = self.request(operation, HANDSHAKE_TIMEOUT).await?;
        match reply {
            Reply::Stream { id } if id.is_empty() => Ok(confirmed_output(socket)),
            _ => bail!("unexpected microVM guest response to output request"),
        }
    }

    pub(super) async fn open(&self, operation: Operation) -> Result<ExecSession> {
        let attach = matches!(&operation, Operation::Exec { command, .. } if command.is_empty());
        let (stream, reply) = self.request(operation, HANDSHAKE_TIMEOUT).await?;
        let Reply::Stream { id } = reply else { bail!("unexpected microVM guest response to stream request") };
        // A protocol CloseInput leaves the transport open for output. Dropping
        // both halves instead tells the guest that the entire session ended.
        let (reader, mut writer) = tokio::io::split(stream);
        let (input, mut source, eof) = input_pipe();
        let input_task = InputTask(tokio::spawn(async move {
            let _ = async {
                let mut buffer = [0; 16 * 1024];
                loop {
                    let len = source.read(&mut buffer).await?;
                    if len == 0 {
                        if !attach || eof.load(Ordering::Acquire) {
                            write_frame(&mut writer, &Frame::CloseInput { stream: STREAM }).await?;
                        }
                        return Ok::<(), anyhow::Error>(());
                    }
                    write_frame(&mut writer, &Frame::Data {
                        stream: STREAM, channel: 0, bytes: hyper::body::Bytes::copy_from_slice(&buffer[..len]),
                    }).await?;
                }
            }.await;
        }));
        let output: ByteStream = Box::pin(stream::try_unfold((reader, input_task), |(mut reader, input_task)| async move {
            match read_frame(&mut reader).await? {
                Some(Frame::Data { stream: STREAM, channel: channel @ (1 | 2), bytes }) => Ok(Some(((channel, bytes), (reader, input_task)))),
                Some(Frame::Control(Message::StreamDone { stream: STREAM, error: None, .. })) => Ok(None),
                Some(Frame::Control(Message::StreamDone { stream: STREAM, error: Some(error), .. })) => bail!("microVM stream failed: {error}"),
                None => bail!("microVM guest disconnected before completing the stream"),
                _ => bail!("invalid microVM output frame"),
            }
        }));
        Ok(ExecSession { id, output, input: Box::pin(input) })
    }
}
