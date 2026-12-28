//! CRI record writer for the standalone monitor.
use std::io::Write;

/// Longest partial line kept before it is written out as a `P` record.
pub(crate) const MAX_LINE: usize = 16 * 1024;

/// Splits one stream's output into records.
#[derive(Default)]
pub(crate) struct LineSplitter {
    pending: Vec<u8>,
}

impl LineSplitter {
    pub fn has_pending(&self) -> bool { !self.pending.is_empty() }

    /// Feed bytes; complete records are written to `out`.
    pub fn feed(&mut self, data: &[u8], stream: &str, now: &str, out: &mut impl Write) -> std::io::Result<()> {
        let mut rest = data;
        while let Some(pos) = rest.iter().position(|b| *b == b'\n') {
            self.pending.extend_from_slice(&rest[..pos]);
            write_record(out, now, stream, true, &self.pending)?;
            self.pending.clear();
            rest = &rest[pos + 1..];
        }
        self.pending.extend_from_slice(rest);
        while self.pending.len() >= MAX_LINE {
            let chunk: Vec<u8> = self.pending.drain(..MAX_LINE).collect();
            write_record(out, now, stream, false, &chunk)?;
        }
        Ok(())
    }

    /// Write out what is left (the stream ended without a newline).
    pub fn finish(&mut self, stream: &str, now: &str, out: &mut impl Write) -> std::io::Result<()> {
        if !self.pending.is_empty() {
            write_record(out, now, stream, false, &self.pending)?;
            self.pending.clear();
        }
        Ok(())
    }
}

fn write_record(out: &mut impl Write, now: &str, stream: &str, full: bool, content: &[u8]) -> std::io::Result<()> {
    let mut line = Vec::with_capacity(content.len() + 48);
    line.extend_from_slice(now.as_bytes());
    line.push(b' ');
    line.extend_from_slice(stream.as_bytes());
    line.extend_from_slice(if full { b" F " } else { b" P " });
    line.extend_from_slice(content);
    line.push(b'\n');
    out.write_all(&line)
}

/// The current time as the CRI log format writes it.
pub(crate) fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}
