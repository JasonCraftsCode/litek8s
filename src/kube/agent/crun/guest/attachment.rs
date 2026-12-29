//! Relay microVM attach sessions to the container's guest-local shim.

use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::super::attachment::{attach_attempt, resize, session};
use super::super::super::runtime::{ContainerSpec, ExecSession, PodRuntime};
use super::super::{GUEST_ATTACH_SOCKET, read_json, write_json};
use super::{GuestCrun, validate_id};
use crate::docker::attach;

const ATTACH_CONFIG: &str = "attach.json";

#[derive(Deserialize, Serialize)]
struct AttachOptions {
    #[serde(default)]
    keep_stdin_open: bool,
    stdin: bool,
    tty: bool,
}

pub(super) fn prepare(dir: &Path, spec: &ContainerSpec) -> Result<()> {
    write_json(&dir.join(ATTACH_CONFIG), &AttachOptions {
        stdin: spec.stdin, tty: spec.tty, keep_stdin_open: spec.stdin && !spec.stdin_once,
    })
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
        Ok(session(id, connection, stdin, options.keep_stdin_open))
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
