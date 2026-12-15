//! On-disk and launch ABI shared by the agent and its standalone helper.
//! Binary releases can change without changing this version.
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Monitor {
    // Only an absent field may select the old shim.pid contract.
    #[default]
    #[serde(skip)]
    Legacy,
    Standalone {
        version: u32,
    },
}

impl Monitor {
    pub const CURRENT: Self = Self::Standalone { version: 1 };

    pub fn legacy(&self) -> bool {
        *self == Self::Legacy
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Launch {
    Container { sandbox: String, id: String, attempt: u32 },
    Pause { sandbox: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Process {
    pub pid: i32,
    pub boot_id: String,
    pub start_ticks: u64,
    pub device: u64,
    pub inode: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Owner {
    pub monitor: Monitor,
    pub launch: Launch,
    pub process: Process,
}

fn start_ticks(stat: &str) -> io::Result<u64> {
    // comm (field 2) may contain spaces and even closing parentheses.
    stat.rsplit_once(')')
        .and_then(|(_, tail)| tail.split_whitespace().nth(19))
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| io::Error::other("invalid process start time"))
}

impl Process {
    pub fn read(pid: i32) -> io::Result<Self> {
        let exe = fs::metadata(format!("/proc/{pid}/exe"))?;
        Ok(Self {
            pid,
            boot_id: fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim().into(),
            start_ticks: start_ticks(&fs::read_to_string(format!("/proc/{pid}/stat"))?)?,
            device: exe.dev(),
            inode: exe.ino(),
        })
    }
}

#[cfg(any(target_os = "linux", test))]
impl Owner {
    #[allow(dead_code)] // writer is linked only into the standalone helper
    pub fn publish(&self, dir: &std::path::Path) -> io::Result<()> {
        use std::io::Write;
        let tmp = dir.join(format!(".monitor-{}", self.process.pid));
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(self)?)?;
            file.sync_all()?;
            // Never replace an existing owner, including on concurrent retry.
            fs::hard_link(&tmp, dir.join("monitor.json"))?;
            fs::File::open(dir)?.sync_all()
        })();
        let _ = fs::remove_file(tmp);
        result
    }
}

#[test]
fn monitor_start_time_uses_field_22_after_the_last_parenthesis() {
    assert_eq!(
        start_ticks("3 (foo ) bar) S 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 678 23").unwrap(),
        678
    );
    assert!(start_ticks("3 (partial)").is_err());
}
