//! Resolve fileKeyRef at container creation, after earlier init containers wrote the file.
use std::{collections::HashMap, fs::File, io::Read, path::Path};

use anyhow::{Result, ensure};
use serde_json::Value;

use super::{PodRuntime, Prepared, s};
use crate::kube::{agent::crun::beneath, validation};

pub(in crate::kube::agent) async fn resolve(
    runtime: &impl PodRuntime,
    pod: &Value,
    prepared: Option<&HashMap<String, Prepared>>,
    selector: &Value,
) -> Result<Option<String>, String> {
    let name = s(selector, "/volumeName");
    let key = s(selector, "/key");
    let path = s(selector, "/path");
    let declared = pod["spec"]["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|volume| volume["name"] == name && validation::is_empty_dir_volume(volume));
    let Some(Prepared::Named {
        volume,
        claim: None,
        ..
    }) = prepared
        .and_then(|volumes| volumes.get(name))
        .filter(|_| declared)
    else {
        return Err(format!(
            "fileKeyRef requires a prepared emptyDir volume {name:?}"
        ));
    };
    let root = runtime
        .volume_path(volume)
        .ok_or_else(|| format!("emptyDir volume {name:?} is not available on this node"))?;
    let (relative, requested) = (path.to_owned(), key.to_owned());
    // Never include file contents or runtime paths in a Pod status message.
    let value = tokio::task::spawn_blocking(move || read(&root, &relative, &requested))
        .await
        .map_err(|_| "unable to read env file")?
        .map_err(|_| "couldn't parse env file")?;
    if value.is_empty() {
        if selector["optional"] == true {
            return Ok(None);
        }
        return Err(format!(
            "environment variable key {key:?} not found in file {path:?}"
        ));
    }
    Ok(Some(value))
}

fn read(root: &Path, path: &str, key: &str) -> Result<String> {
    ensure!(
        !path.is_empty() && Path::new(path).is_relative(),
        "expected a relative file path"
    );
    #[cfg(target_os = "linux")]
    let opened = beneath::open_projection(root, path)?;
    #[cfg(not(target_os = "linux"))]
    let opened = beneath::open(root, path, false)?;
    let file = File::from(opened.fd);
    ensure!(file.metadata()?.is_file(), "expected a regular file");
    // Linux returns O_PATH. Reopen only the pinned, checked inode for reading.
    #[cfg(target_os = "linux")]
    let file = {
        use std::os::fd::AsRawFd;
        File::open(format!("/proc/self/fd/{}", file.as_raw_fd()))?
    };
    // Bound node memory even if a container keeps appending to the file.
    const LIMIT: u64 = 1024 * 1024;
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    ensure!(text.len() <= LIMIT as usize, "env file too large");
    parse(&text, key)
}

// Match kubelet's strict single-quoted format. No shell expansion or escapes.
fn parse(text: &str, key: &str) -> Result<String> {
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = line.trim_start_matches([' ', '\t']);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, raw) = line
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("missing assignment"))?;
        ensure!(
            !name.is_empty() && !name.ends_with([' ', '\t']),
            "invalid name"
        );
        if raw.starts_with([' ', '\t']) {
            if key == name {
                return Ok(String::new());
            }
            continue;
        }
        let mut rest = raw
            .strip_prefix('\'')
            .ok_or_else(|| anyhow::anyhow!("expected single quote"))?;
        let mut value = String::new();
        loop {
            if let Some((last, trailer)) = rest.split_once('\'') {
                let trailer = trailer.trim_start_matches([' ', '\t']);
                ensure!(
                    trailer.is_empty() || trailer.starts_with('#'),
                    "unexpected trailing content"
                );
                if name == key {
                    value.push_str(last);
                    ensure!(!value.contains('\0'), "invalid environment value");
                    return Ok(value);
                }
                break;
            }
            if name == key {
                value.push_str(rest);
                value.push('\n');
            }
            rest = lines
                .next()
                .ok_or_else(|| anyhow::anyhow!("unterminated value"))?;
        }
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_key_ref_parses_literal_and_multiline_assignments() {
        let text = "# comment\r\n\tA='a' # ignored\r\n\nB='one\n  two=$A'\nA='later'\n";
        assert_eq!(parse(text, "A").unwrap(), "a");
        assert_eq!(parse(text, "B").unwrap(), "one\n  two=$A");
        assert_eq!(parse(text, "C").unwrap(), "");
        assert_eq!(parse("A= 'empty'", "A").unwrap(), "");
        for invalid in [
            "A=bare",
            "A =''",
            "A='unfinished",
            "A='x' trailing",
            "A='x\0y'",
        ] {
            assert!(parse(invalid, "A").is_err());
        }
    }

    #[test]
    fn file_key_ref_requires_a_regular_volume_file() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("dir"))?;
        std::fs::write(root.path().join("dir/config"), "K='v'")?;
        assert_eq!(read(root.path(), "dir/config", "K")?, "v");
        for path in ["", "dir", "missing", "/dir/config", "dir/../dir/config"] {
            assert!(read(root.path(), path, "K").is_err());
        }
        Ok(())
    }
}
