/// Docker's stdout/stderr framing: 8-byte headers (stream, 0, 0, 0, size).
#[derive(Default)]
pub struct Demux {
    buf: Vec<u8>,
}

impl Demux {
    pub fn feed(&mut self, data: &[u8], out: &mut Vec<u8>) {
        self.buf.extend_from_slice(data);
        loop {
            if self.buf.len() < 8 {
                return;
            }
            let len = u32::from_be_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]) as usize;
            if self.buf[0] > 2 || self.buf[1..4] != [0, 0, 0] {
                // Not framed after all: pass it through.
                out.append(&mut self.buf);
                return;
            }
            if self.buf.len() < 8 + len {
                return;
            }
            out.extend_from_slice(&self.buf[8..8 + len]);
            self.buf.drain(..8 + len);
        }
    }
}

/// A log line as text the terminal can show: no escape sequences or control
/// characters (they would move the cursor over the UI), tabs expanded.
pub fn printable(line: &[u8]) -> String {
    // A log line longer than this is cut (the view keeps 5000 lines).
    const MAX: usize = 4096;
    let s = String::from_utf8_lossy(&line[..line.len().min(MAX * 4)]);
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                // CSI (ESC [ ... final byte) or OSC (ESC ] ... BEL/ST); else
                // drop the next character.
                match chars.next() {
                    Some('[') => {
                        while let Some(n) = chars.next() {
                            if ('@'..='~').contains(&n) {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        while let Some(n) = chars.next() {
                            if n == '\x07' || (n == '\x1b' && chars.peek() == Some(&'\\')) {
                                if n == '\x1b' {
                                    chars.next();
                                }
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            '\t' => out.push_str("    "),
            '\r' => {
                // A carriage return redraws the line: keep what comes after.
                if chars.peek().is_some_and(|n| *n != '\n') {
                    out.clear();
                }
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
        if out.len() >= MAX {
            out.push('…');
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demuxes_frames_split_anywhere() {
        let mut frames = Vec::new();
        for (stream, text) in [(1u8, &b"hello\n"[..]), (2, b"oops\n")] {
            frames.extend_from_slice(&[stream, 0, 0, 0]);
            frames.extend_from_slice(&(text.len() as u32).to_be_bytes());
            frames.extend_from_slice(text);
        }
        for split in 0..frames.len() {
            let mut d = Demux::default();
            let mut out = Vec::new();
            d.feed(&frames[..split], &mut out);
            d.feed(&frames[split..], &mut out);
            assert_eq!(out, b"hello\noops\n", "split at {split}");
        }
    }

    #[test]
    fn strips_escapes() {
        assert_eq!(printable(b"\x1b[32mINFO\x1b[0m\tready\n"), "INFO    ready");
        assert_eq!(printable(b"\x1b]0;title\x07text"), "text");
        assert_eq!(printable(b"10%\r50%\r100%\n"), "100%");
        assert_eq!(printable(b"line\r\n"), "line");
        assert!(printable(&vec![b'x'; 100_000]).chars().count() <= 4097);
    }
}
