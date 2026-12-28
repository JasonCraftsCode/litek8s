//! A rollout selects one gauge or one pair of per-Pod counters. Never
//! import application labels, timestamps or series into the resource store.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Signal {
    pub metric: String,
    pub total: Option<String>,
    pub bucket_le: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Counts {
    pub failed: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) enum Reading {
    Gauge(f64),
    Counters(Counts),
}

pub(crate) const MAX_BYTES: usize = 64 * 1024;

fn count(value: f64) -> Option<u64> {
    (value >= 0. && value < (1u64 << 53) as f64 && value.fract() == 0.).then_some(value as u64)
}

impl Signal {
    pub(crate) fn parse(&self, body: &[u8]) -> Option<Reading> {
        if body.len() > MAX_BYTES || self.total.as_ref() == Some(&self.metric) {
            return None;
        }
        let mut value = None;
        let mut total = None;
        let mut selected = 0;
        for line in std::str::from_utf8(body).ok()?.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let name = line.split(['{', ' ', '\t']).next()?;
            let numerator = name == self.metric;
            if !numerator && Some(name) != self.total.as_deref() {
                continue;
            }
            selected += 1;
            if selected > 100 || line.len() > 1024 {
                return None;
            }
            let (labels, sample) = super::expo::parse_line(line)?;
            if !sample.is_finite() || labels[0].1 != name {
                return None;
            }
            if numerator && let Some(le) = &self.bucket_le {
                // Require exactly one dimension. A method, path or instance
                // label would make this an ambiguous or partial histogram.
                if labels.len() != 2 || labels[1].0 != "le" || labels[1].1.len() > 32 {
                    return None;
                }
                if &labels[1].1 != le {
                    continue;
                }
            } else if labels.len() != 1 {
                return None;
            }
            let slot = if numerator { &mut value } else { &mut total };
            if slot.replace(sample).is_some() {
                return None;
            }
        }
        if self.total.is_none() {
            return self.bucket_le.is_none().then_some(Reading::Gauge(value?));
        }
        let total = count(total?)?;
        let n = count(value?)?;
        if n > total {
            return None;
        }
        let failed = if self.bucket_le.is_some() {
            total - n
        } else {
            n
        };
        Some(Reading::Counters(Counts { failed, total }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollout_rejects_partial_or_ambiguous_samples() {
        let mut signal = Signal {
            metric: "bad".into(),
            total: Some("all".into()),
            bucket_le: None,
        };
        assert_eq!(
            signal.parse(b"bad 2\nall 20\n"),
            Some(Reading::Counters(Counts {
                failed: 2,
                total: 20
            }))
        );
        for body in [
            "bad 0",
            "bad NaN\nall 1",
            "bad 2\nall 1",
            "bad 1\nbad 0\nall 1",
            "bad 0.5\nall 1",
            "bad{namespace=\"other\"} 0\nall 1",
        ] {
            assert!(signal.parse(body.as_bytes()).is_none(), "{body}");
        }
        signal.bucket_le = Some("0.2".into());
        let bucket = "bad{le=\"0.2\"} 19\nbad{le=\"+Inf\"} 20\nall 20\n";
        assert_eq!(
            signal.parse(bucket.as_bytes()),
            Some(Reading::Counters(Counts {
                failed: 1,
                total: 20
            }))
        );
        assert!(signal.parse(b"bad{le=\"+Inf\"} 20\nall 20\n").is_none());
        assert!(
            signal
                .parse(("bad{le=\"0.1\"} 1\n".repeat(99) + bucket).as_bytes())
                .is_none()
        );
        assert!(
            signal
                .parse(("#".repeat(MAX_BYTES) + "\n" + bucket).as_bytes())
                .is_none()
        );
    }
}
