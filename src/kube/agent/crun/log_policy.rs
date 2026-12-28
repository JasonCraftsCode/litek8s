//! Node settings for the monitor. Keep the guest wire representation independent
//! of the node's environment and of any environment supplied by a workload.
use std::time::Duration;

pub const MAX_FILES: usize = 32;
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub bytes: u64,
    pub files: usize,
    pub partial: Option<Duration>,
    pub idle: Option<Duration>,
}

fn number(raw: &str, units: &[(&str, u64)]) -> Option<u64> {
    let end = raw.bytes().take_while(u8::is_ascii_digit).count();
    let (n, unit) = raw.split_at(end);
    let scale = units.iter().find(|(s, _)| *s == unit)?.1;
    n.parse::<u64>().ok()?.checked_mul(scale)
}

impl Policy {
    pub fn node() -> Result<Self, String> {
        fn setting(key: &str, default: &str, units: &[(&str, u64)]) -> Result<u64, String> {
            let value = std::env::var_os(key);
            let raw = value.as_deref().unwrap_or_else(|| default.as_ref());
            raw.to_str()
                .and_then(|v| number(v, units))
                .ok_or_else(|| format!("invalid {key}: {raw:?}"))
        }
        let time = &[("ms", 1), ("s", 1000), ("m", 60_000), ("h", 3_600_000)];
        Self::decode([
            setting(
                "LITEK8S_CONTAINER_LOG_MAX_SIZE",
                "10Mi",
                &[("", 1), ("Ki", 1024), ("Mi", 1024 * 1024)],
            )?,
            setting("LITEK8S_CONTAINER_LOG_MAX_FILES", "2", &[("", 1)])?,
            setting("LITEK8S_CONTAINER_LOG_PARTIAL_FLUSH_INTERVAL", "500ms", time)?,
            setting("LITEK8S_ATTACH_IDLE_TIMEOUT", "4h", time)?,
        ])
    }

    pub fn encode(self) -> [u64; 4] {
        [
            self.bytes,
            self.files as u64,
            self.partial.unwrap_or_default().as_millis() as u64,
            self.idle.unwrap_or_default().as_millis() as u64,
        ]
    }

    pub fn decode([bytes, files, partial, idle]: [u64; 4]) -> Result<Self, String> {
        if !(65536..=MAX_BYTES).contains(&bytes) {
            return Err("LITEK8S_CONTAINER_LOG_MAX_SIZE must be 64Ki to 64Mi".into());
        }
        if !(1..=MAX_FILES as u64).contains(&files) || files * bytes > MAX_BYTES {
            return Err("LITEK8S_CONTAINER_LOG_MAX_FILES must be 1 to 32 with at most 64Mi total".into());
        }
        if partial != 0 && !(100..=60_000).contains(&partial) {
            return Err("LITEK8S_CONTAINER_LOG_PARTIAL_FLUSH_INTERVAL must be 0s or 100ms to 60s".into());
        }
        if idle != 0 && !(1000..=604_800_000).contains(&idle) {
            return Err("LITEK8S_ATTACH_IDLE_TIMEOUT must be 0s or 1s to 168h".into());
        }
        Ok(Self {
            bytes,
            files: files as usize,
            partial: (partial != 0).then(|| Duration::from_millis(partial)),
            idle: (idle != 0).then(|| Duration::from_millis(idle)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_settings_are_bounded() {
        assert_eq!(number("10Mi", &[("Mi", 1048576)]), Some(10485760));
        assert_eq!(number("18446744073709551615s", &[("s", 1000)]), None);
        assert_eq!(number("1foo", &[("ms", 1)]), None);
        for args in [[65536, 1, 0, 0], [10485760, 2, 500, 14400000]] {
            assert_eq!(Policy::decode(args).unwrap().encode(), args);
        }
        for args in [[65536, 0, 0, 0], [MAX_BYTES, 2, 0, 0], [65536, 1, 99, 0], [65536, 1, 0, 999]] {
            assert!(Policy::decode(args).is_err());
        }
    }
}
