//! An explicit stdin close is distinct from dropping the stream on disconnect.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use futures_util::{StreamExt, stream};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, SemaphorePermit, TryAcquireError};

use super::super::protocol::{Frame, Message, read_frame, write_frame};
use super::super::runtime::ByteStream;
use super::wire::{Operation, STREAM};

/// Output-only streams end with StreamDone followed by this byte from the reader.
const OUTPUT_ACK: u8 = 0x06;
const ACK_TIMEOUT: Duration = Duration::from_secs(2);

/// An active stream holds no intake permit and cannot consume lifecycle capacity.
pub(super) struct ConnectionLimits {
    intake: Arc<Semaphore>,
    lifecycle: Semaphore,
    graceful_stops: Semaphore,
    streams: Semaphore,
}

impl ConnectionLimits {
    pub(super) fn new() -> Self {
        Self {
            intake: Arc::new(Semaphore::new(16)),
            lifecycle: Semaphore::new(16),
            graceful_stops: Semaphore::new(16),
            streams: Semaphore::new(48),
        }
    }

    pub(super) fn initial_request(&self) -> Result<OwnedSemaphorePermit, TryAcquireError> {
        self.intake.clone().try_acquire_owned()
    }

    pub(super) fn classified_request(&self, request: &Operation) -> Result<SemaphorePermit<'_>, TryAcquireError> {
        // A disconnected client can leave a TERM wait behind. Keep forced
        // stops, inventory and removal available even at full concurrency.
        match request {
            Operation::Stop { grace_millis, .. } if *grace_millis > 2_000 => &self.graceful_stops,
            operation if operation.is_streaming() => &self.streams,
            _ => &self.lifecycle,
        }.try_acquire()
    }
}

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

/// Keep the vsock transport open until the client has consumed StreamDone.
/// The input future retains partial frames across the output completion race.
pub(super) async fn serve_session(
    writer: impl AsyncWrite + Unpin,
    output: ByteStream,
    input: impl Future<Output = Result<()>>,
) -> Result<()> {
    tokio::pin!(input);
    tokio::select! {
        result = send_output(writer, output) => {
            result?;
            tokio::time::timeout(ACK_TIMEOUT, input).await.unwrap_or(Ok(()))
        }
        result = &mut input => result,
    }
}

async fn send_output(mut writer: impl AsyncWrite + Unpin, mut output: ByteStream) -> Result<()> {
    let error = loop {
        match output.next().await {
            Some(Ok((channel, bytes))) => write_frame(&mut writer, &Frame::Data { stream: STREAM, channel, bytes }).await?,
            Some(Err(error)) => break Some(format!("{error:#}")),
            None => break None,
        }
    };
    write_frame(&mut writer, &Frame::Control(Message::StreamDone { stream: STREAM, exit_code: None, error })).await
}

/// One-shot callers drop their connection after consuming the reply. Closing
/// the guest end first can discard queued bytes in the hybrid vsock backend.
/// Bound the wait even for peers that keep an idle connection open.
pub(super) async fn wait_for_reader_close(mut reader: impl AsyncRead + Unpin) -> Result<()> {
    match tokio::time::timeout(ACK_TIMEOUT, reader.read_u8()).await {
        Err(_) => Ok(()),
        Ok(Err(error)) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
        Ok(Err(error)) => Err(error.into()),
        Ok(Ok(_)) => bail!("unexpected trailing microVM request data"),
    }
}

pub(super) async fn send_confirmed_output(socket: impl AsyncRead + AsyncWrite + Unpin, output: ByteStream) -> Result<()> {
    let (mut reader, writer) = tokio::io::split(socket);
    let send = send_output(writer, output);
    let receive_ack = async {
        match reader.read_u8().await {
            Ok(ack) => ensure!(ack == OUTPUT_ACK, "invalid microVM output confirmation"),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    };
    tokio::pin!(send, receive_ack);
    tokio::select! {
        biased;
        result = &mut send => {
            result?;
            // Keep the transport open until the peer has consumed the final frame.
            tokio::time::timeout(ACK_TIMEOUT, receive_ack).await.unwrap_or(Ok(()))
        }
        // A reader that stops following output may close while the producer is quiet.
        result = &mut receive_ack => result,
    }
}

pub(super) fn confirmed_output(socket: impl AsyncRead + AsyncWrite + Unpin + Send + 'static) -> ByteStream {
    Box::pin(stream::try_unfold(socket, |mut socket| async move {
        match read_frame(&mut socket).await? {
            Some(Frame::Data { stream: STREAM, channel: channel @ (1 | 2), bytes }) => Ok(Some(((channel, bytes), socket))),
            Some(Frame::Control(Message::StreamDone { stream: STREAM, error, .. })) => {
                // The consumer already has the entire output, even if its acknowledgement cannot be delivered.
                let _ = tokio::time::timeout(ACK_TIMEOUT, socket.write_u8(OUTPUT_ACK)).await;
                match error {
                    Some(error) => bail!("microVM stream failed: {error}"),
                    None => Ok(None),
                }
            }
            None => bail!("microVM guest disconnected before completing the stream"),
            _ => bail!("invalid microVM output frame"),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn session_completion_waits_for_peer_close_and_cancels_quiet_output() -> Result<()> {
        for quiet in [false, true] {
            let (guest, mut host) = tokio::io::duplex(1024);
            let (reader, writer) = tokio::io::split(guest);
            let output: ByteStream = if quiet { Box::pin(stream::pending()) } else { Box::pin(stream::empty()) };
            let task = tokio::spawn(serve_session(writer, output, wait_for_reader_close(reader)));
            if !quiet {
                assert!(matches!(read_frame(&mut host).await?, Some(Frame::Control(Message::StreamDone { .. }))));
            }
            tokio::task::yield_now().await;
            assert!(!task.is_finished());
            drop(host);
            tokio::time::timeout(Duration::from_secs(1), task).await???;
        }
        Ok(())
    }

    #[tokio::test]
    async fn one_shot_response_stays_open_until_the_reader_closes() -> Result<()> {
        let (mut guest, mut host) = tokio::io::duplex(64);
        guest.write_all(b"ok").await?;
        let task = tokio::spawn(wait_for_reader_close(guest));
        let mut reply = [0; 2];
        host.read_exact(&mut reply).await?;
        assert_eq!(&reply, b"ok");
        tokio::task::yield_now().await;
        assert!(!task.is_finished());
        drop(host);
        tokio::time::timeout(Duration::from_secs(1), task).await???;

        let (guest, mut host) = tokio::io::duplex(64);
        host.write_u8(1).await?;
        assert!(wait_for_reader_close(guest).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn explicit_stdin_close_survives_the_pipe_and_disconnect_does_not_signal_eof() -> io::Result<()> {
        let (mut writer, mut reader, eof) = input_pipe();
        writer.write_all(b"input").await?;
        writer.shutdown().await?;
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        assert_eq!(bytes, b"input");
        assert!(eof.load(Ordering::Acquire));

        let (writer, mut reader, eof) = input_pipe();
        drop(writer);
        assert_eq!(reader.read_u8().await.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert!(!eof.load(Ordering::Acquire));
        Ok(())
    }

    #[tokio::test]
    async fn output_is_buffered_until_the_reader_confirms_completion() -> Result<()> {
        use futures_util::TryStreamExt;
        use hyper::body::Bytes;

        let (guest, host) = tokio::io::duplex(1024);
        let expected = vec![(1, Bytes::from(vec![0x5a; 16 * 1024])); 16];
        let producer = Box::pin(stream::iter(expected.clone().into_iter().map(Ok)));
        let output = confirmed_output(host).try_collect::<Vec<_>>();
        let ((), actual) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(send_confirmed_output(guest, producer), output)
        }).await??;
        assert_eq!(actual, expected);
        Ok(())
    }

    #[tokio::test]
    async fn guest_waits_for_confirmation_after_the_output_end_frame() -> Result<()> {
        let (guest, mut host) = tokio::io::duplex(256);
        let task = tokio::spawn(send_confirmed_output(guest, Box::pin(stream::empty())));
        assert!(matches!(read_frame(&mut host).await?, Some(Frame::Control(Message::StreamDone { stream: STREAM, .. }))));
        assert!(!task.is_finished(), "guest closed before the reader confirmed completion");
        host.write_u8(OUTPUT_ACK).await?;
        tokio::time::timeout(Duration::from_secs(1), task).await???;
        Ok(())
    }

    #[tokio::test]
    async fn dropping_a_quiet_output_client_releases_the_guest_stream() -> Result<()> {
        let (guest, host) = tokio::io::duplex(64);
        drop(confirmed_output(host));
        tokio::time::timeout(Duration::from_secs(1), send_confirmed_output(guest, Box::pin(stream::pending()))).await??;
        Ok(())
    }

    #[test]
    fn saturated_graceful_stops_leave_force_and_cleanup_available() -> Result<()> {
        let limits = ConnectionLimits::new();
        let stop = |grace_millis| Operation::Stop { id: "attempt".into(), grace_millis };
        let waits: Vec<_> = (0..16).map(|_| limits.classified_request(&stop(90_000))).collect::<Result<_, _>>()?;
        assert!(limits.classified_request(&stop(90_000)).is_err());
        let _forced = limits.classified_request(&stop(2_000))?;
        let _remove = limits.classified_request(&Operation::Remove { id: "attempt".into() })?;
        let _inventory = limits.classified_request(&Operation::Inventory)?;
        drop(waits);
        assert!(limits.classified_request(&stop(90_000)).is_ok());
        Ok(())
    }

    #[test]
    fn full_stream_pool_leaves_intake_and_lifecycle_slots_available() -> Result<()> {
        let limits = ConnectionLimits::new();
        let streams: Vec<_> = (0..48).map(|_| limits.classified_request(&Operation::WatchExits)).collect::<Result<_, _>>()?;
        assert!(limits.classified_request(&Operation::WatchExits).is_err());
        let mut intake: Vec<_> = (0..16).map(|_| limits.initial_request()).collect::<Result<_, _>>()?;
        assert!(limits.initial_request().is_err());
        let lifecycle: Vec<_> = (0..16).map(|_| limits.classified_request(&Operation::Inventory)).collect::<Result<_, _>>()?;
        assert!(limits.classified_request(&Operation::Inventory).is_err());
        drop(intake.pop());
        assert!(limits.initial_request().is_ok());
        drop(streams);
        assert!(limits.classified_request(&Operation::WatchExits).is_ok());
        drop(lifecycle);
        assert!(limits.classified_request(&Operation::Inventory).is_ok());
        Ok(())
    }
}
