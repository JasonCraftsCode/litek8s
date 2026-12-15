use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use hyper::body::Bytes;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{OnceCell, OwnedSemaphorePermit, broadcast};

use super::super::crun::guest::GuestCrun;
use super::super::protocol::{Frame, read_control, read_frame_limited, write_control};
use super::super::runtime::{ByteStream, ExecSession, PodRuntime};
use super::stream::{ConnectionLimits, send_confirmed_output, serve_session};
use super::wire::{MAX_CONTROL_FRAME, Operation, Reply, Request, STREAM};

const ROOT: &str = "/run/litek8s/microvm-runtime";
const EXPORTS: &str = "/run/litek8s/microvm-export";

struct Guest {
    boot_id: String,
    runtime: OnceCell<GuestCrun>,
    exits: broadcast::Sender<String>,
    limits: ConnectionLimits,
}

enum Answer {
    Reply(Reply),
    Output(ByteStream),
    Session(ExecSession),
}

impl Guest {
    async fn execution(&self) -> Result<&GuestCrun> {
        self.runtime.get_or_try_init(|| async {
            // A cold virtiofs mount can block while the VMM probes the export.
            // Keep the guest's control reactor available during that call.
            let guest = tokio::task::spawn_blocking(|| {
                std::fs::create_dir_all(ROOT)?;
                std::fs::create_dir_all(EXPORTS)?;
                // SAFETY: all mount arguments are fixed, NUL-terminated strings.
                if unsafe {
                    libc::mount(c"litek8s".as_ptr(), c"/run/litek8s/microvm-export".as_ptr(), c"virtiofs".as_ptr(),
                        libc::MS_NOSUID | libc::MS_NODEV, std::ptr::null())
                } != 0 {
                    return Err(std::io::Error::last_os_error()).context("mount the scoped microVM export");
                }
                let runtime = GuestCrun::open(Path::new(ROOT), Path::new(EXPORTS));
                if runtime.is_err() {
                    // SAFETY: this task owns the mount created above.
                    unsafe { libc::umount(c"/run/litek8s/microvm-export".as_ptr()) };
                }
                runtime
            }).await.context("join guest runtime initialization")??;
            let mut pending = guest.runtime().exits();
            let exits = self.exits.clone();
            tokio::spawn(async move {
                while let Some(id) = pending.next().await {
                    let _ = exits.send(id);
                }
            });
            Ok(guest)
        }).await
    }

    async fn command(&self, request: Request) -> Result<Answer> {
        if request.version == super::wire::VERSION {
            request.check_boot(&self.boot_id)?;
        }
        if request.version != super::wire::VERSION || matches!(request.operation, Operation::Hello) {
            return Ok(Answer::Reply(super::hello(request.version, &self.boot_id)));
        }
        match request.operation {
            Operation::GuestStats => {
                let memory = super::training::memory()?;
                return Ok(Answer::Reply(Reply::GuestStats { memory }));
            }
            Operation::TrainingProfile { boot_id } => {
                ensure!(boot_id == self.boot_id, "training request belongs to a different guest boot");
                let output = super::training::snapshot()?
                    .chunks(16 * 1024)
                    .map(|chunk| Ok((1, Bytes::copy_from_slice(chunk))))
                    .collect::<Vec<_>>();
                return Ok(Answer::Output(Box::pin(futures_util::stream::iter(output))));
            }
            _ => {}
        }
        let guest = self.execution().await?;
        let runtime = guest.runtime();
        let answer = match request.operation {
            Operation::Hello | Operation::GuestStats | Operation::TrainingProfile { .. } => unreachable!(),
            Operation::RunSandbox { id, spec, network, pool } => {
                Reply::Sandbox { sandbox: guest.run_sandbox(&id, &spec, &network, pool).await? }
            }
            Operation::RunContainer { sandbox, id, spec, image, image_id, policy } => {
                Reply::Container { id: guest.run_container(&sandbox, &id, &spec, &image, &image_id, policy).await? }
            }
            Operation::Inventory => Reply::Inventory { containers: guest.inventory().await? },
            Operation::WatchExits => {
                let output = futures_util::stream::try_unfold(self.exits.subscribe(), |mut events| async move {
                    let bytes = match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
                        Ok(event) => Bytes::from(event.context("guest exit stream lost its place")?),
                        Err(_) => Bytes::new(),
                    };
                    Ok(Some(((1, bytes), events)))
                });
                return Ok(Answer::Output(Box::pin(output)));
            }
            Operation::Inspect { id } => Reply::Inspection { info: guest.inspect(checked_id(&id)?).await? },
            Operation::Stop { id, grace_millis } => {
                guest.stop(checked_id(&id)?, Duration::from_millis(grace_millis)).await?;
                Reply::Ok
            }
            Operation::Remove { id } => {
                guest.remove(checked_id(&id)?).await?;
                Reply::Ok
            }
            Operation::Stats { id } => Reply::Stats { values: runtime.stats(checked_id(&id)?).await? },
            Operation::Logs { id, options } => return Ok(Answer::Output(runtime.logs(checked_id(&id)?, options))),
            Operation::Exec { id, command, tty, stdin } => {
                return Ok(Answer::Session(guest.exec(checked_id(&id)?, command, tty, stdin).await?));
            }
            Operation::ExecResult { id } => Reply::ExecResult { code: guest.exec_exit_code(&id).await? },
            Operation::ResizeExec { id, width, height } => {
                guest.resize_exec(&id, width, height).await?;
                Reply::Ok
            }
            Operation::Forward { sandbox, port } => {
                ensure!(port != 0, "port-forward requires a nonzero port");
                let conn = runtime.connect(checked_id(&sandbox)?, port).await?.context("guest sandbox cannot forward the port")?;
                let (reader, writer) = conn.into_split();
                let output = futures_util::stream::try_unfold(reader, |mut reader| async move {
                    let mut buffer = vec![0; 16 * 1024];
                    let size = reader.read(&mut buffer).await?;
                    buffer.truncate(size);
                    let read: Result<_> = Ok((size > 0).then_some(((1, Bytes::from(buffer)), reader)));
                    read
                });
                return Ok(Answer::Session(ExecSession {
                    id: String::new(), output: Box::pin(output), input: Box::pin(writer),
                }));
            }
        };
        Ok(Answer::Reply(answer))
    }

    async fn serve(&self, mut conn: UnixStream, intake: OwnedSemaphorePermit) -> Result<()> {
        let request: Request = tokio::time::timeout(Duration::from_secs(5), read_control(&mut conn, MAX_CONTROL_FRAME))
            .await.context("guest request timed out")??;
        let name = request.operation.name();
        let streaming = request.version == super::wire::VERSION && request.operation.is_streaming();
        let Ok(_active) = self.limits.classified_request(&request.operation) else {
            let kind = if streaming { "stream" } else { "control request" };
            let reply = Reply::Error { message: format!("microVM guest {kind} limit reached") };
            return tokio::time::timeout(Duration::from_secs(5), write_control(&mut conn, &reply)).await?;
        };
        drop(intake);
        let start = std::time::Instant::now();
        let answer = self.command(request).await.unwrap_or_else(|error| Answer::Reply(Reply::Error { message: format!("{error:#}") }));
        let elapsed = start.elapsed();
        if elapsed >= Duration::from_secs(2) {
            eprintln!("microvm-guest: {name} took {elapsed:?}");
        }
        self.respond(conn, answer).await.with_context(|| format!("{name} response after {elapsed:?}"))
    }

    async fn respond(&self, mut conn: UnixStream, answer: Answer) -> Result<()> {
        match answer {
            Answer::Reply(reply) => {
                write_control(&mut conn, &reply).await?;
                super::stream::wait_for_reader_close(conn).await
            }
            Answer::Output(output) => {
                write_control(&mut conn, &Reply::Stream { id: String::new() }).await?;
                send_confirmed_output(conn, output).await
            }
            Answer::Session(session) => {
                write_control(&mut conn, &Reply::Stream { id: session.id }).await?;
                let (reader, writer) = tokio::io::split(conn);
                serve_session(writer, session.output, receive_input(reader, session.input)).await
            }
        }
    }
}

fn checked_id(id: &str) -> Result<&str> {
    ensure!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')), "invalid guest runtime ID");
    Ok(id)
}

async fn receive_input(mut reader: impl AsyncRead + Unpin, input: impl AsyncWrite + Unpin) -> Result<()> {
    // Client::open sends chunks of at most 16 KiB. The frame prefix and channel add six bytes.
    const INPUT_FRAME_LIMIT: usize = 16 * 1024 + 6;
    let mut input = Some(input);
    loop {
        match read_frame_limited(&mut reader, INPUT_FRAME_LIMIT).await? {
            Some(Frame::Data { stream: STREAM, channel: 0, bytes }) => {
                if let Some(input) = &mut input {
                    input.write_all(&bytes).await?;
                }
            }
            Some(Frame::CloseInput { stream: STREAM }) => {
                if let Some(mut input) = input.take() {
                    input.shutdown().await?;
                }
            }
            None => return Ok(()),
            _ => bail!("invalid microVM input frame"),
        }
    }
}

pub(super) fn main(args: &[String]) -> Result<()> {
    ensure!(args.is_empty() && std::process::id() == 1, "microvm-guest must run as guest PID 1 without arguments");
    let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").context("read guest boot ID")?;
    let boot_id = boot_id.trim().to_owned();
    ensure!(!boot_id.is_empty(), "empty guest boot ID");
    std::fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").context("read guest cgroup v2 controllers")?;
    let crun = std::fs::metadata("/usr/bin/crun").context("stat the bundled guest crun")?;
    ensure!(crun.is_file() && crun.permissions().mode() & 0o111 != 0, "guest crun is not executable");

    let listener = super::vsock::bind().context("listen on guest vsock")?;
    // PID 1 reaps orphaned shims. The service keeps ownership of its Tokio
    // children, whose exit statuses must stay with their original waiters.
    // SAFETY: this entry point is still single-threaded.
    let service = unsafe { libc::fork() };
    if service < 0 {
        return Err(std::io::Error::last_os_error()).context("fork microVM guest service");
    }
    if service > 0 {
        drop(listener);
        return reap(service);
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(async {
        // SAFETY: the nonblocking descriptor is owned by AsyncFd until deregistration.
        let listener = unsafe { tokio::io::unix::AsyncFd::register(listener)? };
        let (exits, _) = broadcast::channel(256);
        let guest = Arc::new(Guest { boot_id, runtime: OnceCell::new(), exits, limits: ConnectionLimits::new() });
        loop {
            let mut ready = listener.readable().await?;
            let Ok(conn) = ready.try_io(|fd| super::vsock::accept(fd.get_ref())) else { continue };
            let Some(conn) = conn.context("accept guest vsock connection")? else { continue };
            let Ok(intake) = guest.limits.initial_request() else { continue };
            let conn = UnixStream::from_std(conn)?;
            let guest = guest.clone();
            tokio::spawn(async move {
                if let Err(error) = guest.serve(conn, intake).await {
                    eprintln!("microvm-guest: {error:#}");
                }
            });
        }
    })
}

fn reap(service: libc::pid_t) -> Result<()> {
    loop {
        let mut status = 0;
        // SAFETY: this process is guest PID 1 and status is writable.
        let child = unsafe { libc::waitpid(-1, &mut status, 0) };
        if child == service {
            bail!("microVM guest service exited with wait status {status}");
        }
        if child < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error).context("reap microVM guest child");
            }
        }
    }
}
