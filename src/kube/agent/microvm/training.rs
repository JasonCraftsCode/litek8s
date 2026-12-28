//! Guest process measurements used by the disposable PGO fixture.

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::{fs, path::Path};

#[cfg(all(target_os = "linux", target_arch = "x86_64", litek8s_pgo_training))]
use anyhow::ensure;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[cfg(all(target_os = "linux", target_arch = "x86_64", litek8s_pgo_training))]
pub(super) const MAX_PROFILE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct GuestMemory {
    pub(super) supervisor: Memory,
    pub(super) service: Memory,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Memory {
    pub(super) pss_kib: u64,
    pub(super) pss_anon_kib: u64,
    pub(super) pss_file_kib: u64,
    pub(super) pss_shmem_kib: u64,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) fn memory() -> Result<GuestMemory> {
    Ok(GuestMemory {
        supervisor: process_memory(Path::new("/proc/1/smaps_rollup"))?,
        service: process_memory(Path::new("/proc/self/smaps_rollup"))?,
    })
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn process_memory(path: &Path) -> Result<Memory> {
    let rollup = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    parse_memory(&rollup).with_context(|| format!("parse {}", path.display()))
}

fn parse_memory(rollup: &str) -> Result<Memory> {
    let kib = |key| -> Result<u64> {
        let value = rollup
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                (name == key).then_some(value.trim())
            })
            .with_context(|| format!("missing {key} counter"))?;
        let number = value
            .strip_suffix(" kB")
            .with_context(|| format!("invalid {key} units"))?;
        number
            .trim()
            .parse()
            .with_context(|| format!("parse {key} counter"))
    };
    Ok(Memory {
        pss_kib: kib("Pss")?,
        pss_anon_kib: kib("Pss_Anon")?,
        pss_file_kib: kib("Pss_File")?,
        pss_shmem_kib: kib("Pss_Shmem")?,
    })
}

/// Snapshot the service process after guest-side workload teardown. The
/// supervisor and exec'd shims have independent LLVM counters.
#[cfg(all(target_os = "linux", target_arch = "x86_64", litek8s_pgo_training))]
pub(super) fn snapshot() -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::fd::{AsRawFd, IntoRawFd};
    use std::ptr;
    use std::sync::Mutex;

    unsafe extern "C" {
        fn __llvm_profile_is_continuous_mode_enabled() -> libc::c_int;
        fn __llvm_profile_set_file_object(
            file: *mut libc::FILE,
            enable_merge: libc::c_int,
        ) -> libc::c_int;
        fn __llvm_profile_write_file() -> libc::c_int;
    }

    // Compiler-rt keeps the output override in process-global state. Even if
    // the guest accepts concurrent requests, only one may snapshot it at once.
    static PROFILE: Mutex<()> = Mutex::new(());
    let _profile = PROFILE
        .lock()
        .map_err(|_| anyhow::anyhow!("guest profile mutex poisoned"))?;
    // SAFETY: the query reads compiler-rt state and requires no arguments.
    ensure!(
        unsafe { __llvm_profile_is_continuous_mode_enabled() } == 0,
        "microVM PGO training requires a non-continuous LLVM profile"
    );

    // Keep the staging file on the guest root overlay, separate from shared
    // files and any on-exit profile paths inherited by crun shims.
    let mut file =
        tempfile::tempfile_in("/run").context("create private guest LLVM profile file")?;
    let duplicate = file
        .try_clone()
        .context("clone guest LLVM profile descriptor")?;
    // SAFETY: the clone owns a readable, writable descriptor. On success
    // fdopen takes ownership, making fclose responsible for the clone.
    let stream = unsafe { libc::fdopen(duplicate.as_raw_fd(), c"w+b".as_ptr()) };
    if stream.is_null() {
        return Err(std::io::Error::last_os_error()).context("open guest LLVM profile stream");
    }
    let _ = duplicate.into_raw_fd();
    // SAFETY: compiler-rt receives a live stdio stream. Clear the global
    // override before fclose, including when the profile write fails.
    let (configured, written, closed) = unsafe {
        let configured = __llvm_profile_set_file_object(stream, 0);
        let written = if configured == 0 {
            __llvm_profile_write_file()
        } else {
            -1
        };
        __llvm_profile_set_file_object(ptr::null_mut(), 0);
        (configured, written, libc::fclose(stream))
    };
    ensure!(
        configured == 0,
        "compiler-rt rejected the guest profile stream"
    );
    ensure!(
        written == 0,
        "compiler-rt failed to snapshot the guest profile"
    );
    ensure!(
        closed == 0,
        "compiler-rt guest profile stream could not be closed"
    );
    let size = file.metadata()?.len();
    ensure!(
        size > 0 && size <= MAX_PROFILE_BYTES as u64,
        "invalid guest LLVM profile size {size}"
    );
    file.seek(SeekFrom::Start(0))?;
    let mut data = Vec::with_capacity(size as usize);
    file.take((MAX_PROFILE_BYTES + 1) as u64)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == size,
        "guest LLVM profile changed while reading"
    );
    Ok(data)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", not(litek8s_pgo_training)))]
pub(super) fn snapshot() -> Result<Vec<u8>> {
    anyhow::bail!(
        "this microVM guest lacks LLVM instrumentation; build it with bench/pgo-build.sh train"
    )
}

#[cfg(test)]
mod tests {
    use super::parse_memory;

    #[test]
    fn requires_the_individual_pss_counters() {
        let rollup = "Rss: 500 kB\nPss: 93 kB\nPss_Anon: 62 kB\nPss_File: 27 kB\nPss_Shmem: 5 kB\n";
        let memory = parse_memory(rollup).unwrap();
        assert_eq!(
            (
                memory.pss_kib,
                memory.pss_anon_kib,
                memory.pss_file_kib,
                memory.pss_shmem_kib
            ),
            (93, 62, 27, 5)
        );
        assert!(parse_memory("Pss: 93 kB\n").is_err());
        assert!(parse_memory(&rollup.replace("27 kB", "27 B")).is_err());
    }
}
