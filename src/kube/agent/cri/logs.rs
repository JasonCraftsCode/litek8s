use std::io::SeekFrom;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use hyper::body::Bytes;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, BufReader};
use tokio::sync::mpsc;

use super::super::crun::logs::Filter;
use super::super::runtime::{ByteStream, LogOptions, PodRuntime};
use super::CriPods;

const MAX_RECORD: usize = 1024 * 1024;

pub(super) fn read(runtime: CriPods, id: String, options: LogOptions) -> ByteStream {
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        if let Err(error) = read_file(runtime, &id, options, &tx).await {
            let _ = tx.send(Err(error)).await;
        }
    });
    futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    })
    .boxed()
}

async fn read_file(
    runtime: CriPods,
    id: &str,
    options: LogOptions,
    tx: &mpsc::Sender<Result<(u8, Bytes)>>,
) -> Result<()> {
    // Subscribe before opening the file. An attempt's exit is confirmed by
    // the shared CRI tracker, including its 3 s recovery list. Only readers
    // outside the tracker (for example during adoption) need status RPCs.
    let mut final_read = false;
    let mut exit = None;
    if options.follow
        && let Some(item) = runtime.inner.known.lock().unwrap().get_mut(id)
    {
        if item.awaiting_exit {
            exit = Some(
                item.log_exit
                    .get_or_insert_with(|| tokio::sync::watch::channel(()).0)
                    .subscribe(),
            );
        } else {
            final_read = true;
        }
    }
    let path = match runtime.log_files(id).pop() {
        Some(path) => path,
        None => {
            let status = runtime
                .container_status(id)
                .await?
                .context("CRI container is missing")?;
            let path = std::path::PathBuf::from(status.log_path);
            ensure!(
                path.starts_with(runtime.inner.root.join("logs")),
                "invalid CRI log location"
            );
            path
        }
    };
    let mut changes = if options.follow {
        crate::changes::Changes::file(&path)
    } else {
        Default::default()
    };
    let file = match File::open(&path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !options.follow => return Ok(()),
        Err(e) => return Err(e).context("open CRI container log"),
    };
    let mut reader = BufReader::new(file);
    if let Some(lines) = options.tail_lines.filter(|lines| *lines >= 0) {
        let start = tail_start(reader.get_mut(), lines as u64).await?;
        reader.seek(SeekFrom::Start(start)).await?;
    }
    let filter = Filter {
        timestamps: options.timestamps,
        since: options
            .since_seconds
            .and_then(chrono::Duration::try_seconds)
            .and_then(|duration| chrono::Utc::now().checked_sub_signed(duration)),
    };
    let mut record = Vec::new();
    let mut last_status = tokio::time::Instant::now();
    let mut offset = reader.stream_position().await?;
    loop {
        let buffer = reader.fill_buf().await?;
        if buffer.is_empty() {
            if !options.follow {
                return Ok(());
            }
            // Drain the old descriptor before following a rotated file.
            use std::os::unix::fs::MetadataExt;
            if let Ok(next) = tokio::fs::metadata(&path).await {
                let old = reader.get_ref().metadata().await?;
                if old.len() > offset {
                    continue;
                }
                if (old.dev(), old.ino()) != (next.dev(), next.ino()) {
                    reader = BufReader::new(File::open(&path).await?);
                    record.clear();
                    offset = 0;
                    continue;
                }
                if old.len() < offset {
                    offset = reader.seek(SeekFrom::Start(0)).await?;
                    record.clear();
                    continue;
                }
            }
            if final_read {
                return Ok(());
            }
            let safety = if exit.is_some() {
                Duration::from_secs(5)
            } else {
                if last_status.elapsed() >= Duration::from_secs(1) {
                    last_status = tokio::time::Instant::now();
                    let status = runtime.container_status(id).await?;
                    if status.is_none_or(|s| !super::container_state(s.state).is_active()) {
                        final_read = true;
                        continue;
                    }
                }
                Duration::from_secs(1).saturating_sub(last_status.elapsed())
            };
            tokio::select! {
                _ = tx.closed() => return Ok(()),
                _ = async { exit.as_mut().unwrap().changed().await }, if exit.is_some() => {
                    final_read = true;
                }
                _ = changes.wait(Duration::from_millis(250), safety) => {}
            }
            continue;
        }
        let end = buffer.iter().position(|byte| *byte == b'\n');
        let len = end.map_or(buffer.len(), |end| end + 1);
        ensure!(
            record.len() + len <= MAX_RECORD,
            "CRI log record exceeds the configured limit"
        );
        record.extend_from_slice(&buffer[..len]);
        reader.consume(len);
        offset += len as u64;
        if end.is_some() {
            let mut output = Vec::new();
            filter.render(&record, &mut output);
            record.clear();
            for (channel, line) in output {
                if tx.send(Ok((channel, Bytes::from(line)))).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

/// Find the first of the last `lines` physical CRI log records without
/// loading the whole container log into memory.
async fn tail_start(file: &mut File, lines: u64) -> Result<u64> {
    let length = file.seek(SeekFrom::End(0)).await?;
    if lines == 0 || length == 0 {
        return Ok(length);
    }
    let mut remaining = lines;
    let mut offset = length;
    let mut block = vec![0; 8192];
    while offset > 0 {
        let count = offset.min(block.len() as u64) as usize;
        offset -= count as u64;
        file.seek(SeekFrom::Start(offset)).await?;
        file.read_exact(&mut block[..count]).await?;
        for (index, byte) in block[..count].iter().enumerate().rev() {
            let position = offset + index as u64;
            if *byte == b'\n' && position + 1 != length {
                remaining -= 1;
                if remaining == 0 {
                    return Ok(position + 1);
                }
            }
        }
    }
    Ok(0)
}
