//! Run only in a disposable Linux VM with a newly allocated scratch mount.
use super::*;
use std::{os::unix::fs::FileExt, process::Command};

struct Loop {
    root: tempfile::TempDir,
    assignment: Assignment,
}

impl Loop {
    fn new() -> Result<Self> {
        let scratch = PathBuf::from(std::env::var("LITEK8S_MEDIA_SCRATCH")?);
        ensure!(
            scratch.metadata()?.dev() != fs::metadata("/")?.dev() && scratch.metadata()?.uid() == 0,
            "need a dedicated scratch filesystem"
        );
        let root = tempfile::tempdir_in(scratch)?;
        let image = root.path().join("image");
        let bytes = 20 * 1024 * 1024;
        File::create_new(&image)?.set_len(bytes)?;
        fs::create_dir(root.path().join("local-media"))?;
        fs::create_dir_all(root.path().join("pods/one"))?;
        fs::create_dir(root.path().join("pods/two"))?;
        let result = Command::new("losetup")
            .args(["--find", "--show"])
            .arg(&image)
            .output()?;
        ensure!(result.status.success(), "cannot allocate scratch loop");
        let path = PathBuf::from(std::str::from_utf8(&result.stdout)?.trim());
        let mut disk = Self {
            root,
            assignment: Assignment {
                iscsi: None,
                path,
                device: String::new(),
                boot_id: String::new(),
                diskseq: 0,
                pv_uid: "pv".into(),
                bytes,
                mode: "Block".into(),
                uuid: String::new(),
                format_blank: false,
                grow_to: None,
            },
        };
        let file = File::open(&disk.assignment.path)?;
        disk.assignment.device = device_number(file.metadata()?.rdev());
        disk.assignment.diskseq = diskseq(&file)?;
        disk.assignment.boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .to_owned();
        disk.verify_owner()?;
        Ok(disk)
    }

    fn mappings(&self) -> Result<String> {
        let image = self.root.path().join("image");
        let output = Command::new("losetup")
            .args(["--list", "--noheadings", "--output", "NAME", "--associated"])
            .arg(&image)
            .output()?;
        ensure!(output.status.success(), "query loop assignments");
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }

    fn verify_owner(&self) -> Result<()> {
        ensure!(
            Path::new(&self.mappings()?) == self.assignment.path,
            "wrong loop owner"
        );
        Ok(())
    }

    fn register(&self) -> Result<()> {
        self.verify_owner()?;
        fs::write(
            self.root
                .path()
                .join("local-media")
                .join(format!("{}.json", self.assignment.device)),
            serde_json::to_vec(&self.assignment)?,
        )?;
        Ok(())
    }
}

impl Drop for Loop {
    fn drop(&mut self) {
        self.verify_owner()
            .expect("lost exclusive scratch assignment");
        assert!(
            Command::new("losetup")
                .arg("-d")
                .arg(&self.assignment.path)
                .status()
                .unwrap()
                .success()
        );
        // LOOP_CLR_FD may defer removal until udev releases its descriptor.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !self.mappings().expect("query loop detach").is_empty() {
            assert!(std::time::Instant::now() < deadline, "loop still attached");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

#[test]
fn raw_lifecycle() -> Result<()> {
    let mut disk = Loop::new()?;
    let pod = disk.root.path().join("pods/one");
    let path = disk.assignment.path.clone();
    let open = || Raw::open(&pod, "pv", &path, block::reserve(&pod)?);
    assert!(open().is_err());
    disk.assignment.diskseq += 1;
    disk.register()?;
    assert!(open().is_err());
    disk.assignment.diskseq -= 1;
    disk.register()?;
    assert!(Raw::open(&pod, "other", &path, block::reserve(&pod)?).is_err());
    let one = open()?;
    let two = Raw::open(
        &disk.pod("two"),
        "pv",
        &path,
        block::reserve(&disk.pod("two"))?,
    )?;
    assert!(Arc::ptr_eq(&one.file, &two.file));
    let probe = || {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EXCL)
            .open(&path)
    };
    assert!(probe().is_err());
    let mut data = vec![1; disk.assignment.bytes as usize];
    one.file.read_exact_at(&mut data, 0)?;
    assert!(data.iter().all(|&b| b == 0));
    File::options()
        .write(true)
        .open(&path)?
        .write_all_at(b"native", 4096)?;
    drop(one);
    assert!(super::super::remove_pod_dir(&pod, false, false).is_err());
    block::verify(&pod, &disk.assignment)?;
    super::super::remove_pod_dir(&pod, false, true)?;
    block::verify(&disk.pod("two"), &disk.assignment)?;
    assert!(probe().is_err());
    let mut check = [0; 6];
    two.file.read_exact_at(&mut check, 4096)?;
    assert_eq!(&check, b"native");
    drop(two);
    drop(probe()?);
    disk.assignment.mode = "Filesystem".into();
    disk.register()?;
    assert!(assigned(&pod, "pv", &path, "Filesystem").is_err());
    disk.assignment.mode = "Block".into();
    disk.register()?;
    block::unpublish(&disk.pod("two"))?;
    open()?.file.read_exact_at(&mut check, 4096)?;
    assert_eq!(&check, b"native");
    block::unpublish(&pod)?;
    Ok(())
}

const UUID: &str = "17fdca7a-c29c-4b74-8125-18dc45bdde9f";

impl Loop {
    fn filesystem() -> Result<Self> {
        let mut disk = Self::new()?;
        disk.assignment.mode = "Filesystem".into();
        disk.assignment.uuid = UUID.into();
        disk.assignment.format_blank = true;
        disk.register()?;
        Ok(disk)
    }

    fn pod(&self, name: &str) -> PathBuf {
        self.root.path().join("pods").join(name)
    }

    fn mount(&self, pod: &str, read_only: bool) -> Result<filesystem::Publication> {
        self.mount_level(pod, read_only, "s0:c0,c1")
    }

    fn mount_level(
        &self,
        pod: &str,
        read_only: bool,
        level: &str,
    ) -> Result<filesystem::Publication> {
        let (_stop, cancel) = tokio::sync::watch::channel(false);
        let dir = self.pod(pod);
        fs::create_dir_all(&dir)?;
        let spec = serde_json::json!({"spec":{"securityContext":{"seLinuxOptions":{"level":level}},
            "containers":[{"volumeMounts":[{"name":"data"}]}]}});
        let context = super::super::selinux::volume_label(&spec, &dir, "data", false)?;
        filesystem::publish(
            &self.pod(pod),
            "data",
            "pv",
            &self.assignment.path,
            read_only,
            (!read_only).then_some(super::super::runtime::FilesystemGroup {
                gid: 123,
                only_on_mismatch: false,
            }),
            context,
            cancel,
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn filesystem_lifecycle() -> Result<()> {
    tokio::task::spawn_blocking(|| -> Result<()> {
        let disk = Loop::filesystem()?;
        let one = disk.mount("one", false)?;
        fs::write(one.target.join("data"), b"local")?;
        assert_eq!(one.target.metadata()?.gid(), 123);
        let slot = one.pin("reader", 0, "data")?;
        assert_eq!(
            slot,
            disk.pod("one").join("volume-subpaths/local~data/reader/0")
        );
        assert_eq!(fs::read(&slot)?, b"local");
        assert_eq!(one.pin("reader", 0, "data")?, slot);
        assert!(one.pin("../escape", 0, "data").is_err());
        assert!(one.pin("reader", 1, "../escape").is_err());
        // Lose only the staging bind. A retry must never use the placeholder.
        super::super::mount_slot::unmount(&slot)?;
        assert_eq!(fs::read(&slot)?, b"");
        assert_eq!(one.pin("reader", 0, "data")?, slot);
        assert_eq!(fs::read(&slot)?, b"local");
        let nested = one.pin("writer", 1, "nested/path")?;
        fs::write(nested.join("retained"), b"data")?;
        if super::super::selinux::enabled() {
            let error = disk.mount_level("conflict", false, "s0:c2,c3").unwrap_err();
            assert!(
                error.to_string().contains("incompatible local consumer"),
                "{error:#}"
            );
        }
        let two = disk.mount("two", false)?;
        assert_eq!(fs::read(two.target.join("data"))?, b"local");
        let reader = disk.mount("reader", true)?;
        assert_eq!(fs::read(reader.target.join("data"))?, b"local");
        assert!(reader.pin("reader", 0, "missing").is_err());
        let shared = reader.pin("reader", 0, "data")?;
        assert_eq!(fs::read(&shared)?, b"local");
        assert!(fs::write(shared, b"bad").is_err());
        assert_eq!(
            fs::write(reader.target.join("data"), b"bad")
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EROFS)
        );
        filesystem::unpublish(&disk.pod("reader"))?;
        let first = one.target.metadata()?.dev();
        drop(one);
        let recovered = disk.mount("one", false)?;
        assert_eq!(recovered.target.metadata()?.dev(), first);
        assert_eq!(recovered.pin("reader", 0, "data")?, slot);
        assert!(super::super::remove_pod_dir(&disk.pod("one"), false, false).is_err());
        assert_eq!(fs::read(&slot)?, b"local");
        filesystem::unpublish(&disk.pod("one"))?;
        assert!(recovered.verify(&disk.assignment.path).is_err());
        assert!(!slot.try_exists()? && !nested.try_exists()?);
        assert_eq!(fs::read(two.target.join("nested/path/retained"))?, b"data");
        assert_eq!(fs::read(two.target.join("data"))?, b"local");
        filesystem::unpublish(&disk.pod("two"))?;
        filesystem::unpublish(&disk.pod("two"))?;
        let ro = disk.mount("three", true)?;
        assert_eq!(fs::read(ro.target.join("data"))?, b"local");
        assert_eq!(
            fs::write(ro.target.join("data"), b"bad")
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EROFS)
        );
        filesystem::unpublish(&disk.pod("three"))?;
        Ok(())
    })
    .await?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn filesystem_refusals() -> Result<()> {
    tokio::task::spawn_blocking(|| -> Result<()> {
        let disk = Loop::filesystem()?;
        let path = &disk.assignment.path;
        let (_stop, cancel) = tokio::sync::watch::channel(true);
        assert!(
            filesystem::publish(
                &disk.pod("one"),
                "data",
                "pv",
                path,
                false,
                None,
                None,
                cancel
            )
            .is_err()
        );
        let (preparing, _, _) = assigned(&disk.pod("one"), "pv", path, "Filesystem")?;
        assert!(disk.mount("two", false).is_err());
        drop(preparing);
        let busy = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EXCL)
            .open(path)?;
        assert!(disk.mount("one", false).is_err());
        drop(busy);
        assert!(disk.mount("two", true).is_err());
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let offset = disk.assignment.bytes - 9;
        file.write_all_at(b"preserved", offset)?;
        file.sync_all()?;
        assert!(disk.mount("one", false).is_err());
        let mut data = vec![0; disk.assignment.bytes as usize];
        file.read_exact_at(&mut data, 0)?;
        assert!(data[..offset as usize].iter().all(|&v| v == 0));
        assert_eq!(&data[offset as usize..], b"preserved");

        // A loop without partition scanning still has a detectable table.
        // Use an MBR with one Linux partition starting at sector 2048.
        let mut mbr = [0u8; 512];
        mbr[450] = 0x83;
        mbr[454..458].copy_from_slice(&2048u32.to_le_bytes());
        mbr[458..462].copy_from_slice(&4096u32.to_le_bytes());
        mbr[510..].copy_from_slice(&[0x55, 0xaa]);
        disk.verify_owner()?;
        file.write_all_at(&mbr, 0)?;
        file.sync_all()?;
        let error = disk.mount("one", false).unwrap_err();
        assert!(
            error.to_string().contains("foreign or ambiguous"),
            "{error:#}"
        );
        data[..512].copy_from_slice(&mbr);
        let mut after = vec![0; data.len()];
        file.read_exact_at(&mut after, 0)?;
        assert!(after == data);
        Ok(())
    })
    .await?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn preformatted_control() -> Result<()> {
    tokio::task::spawn_blocking(|| -> Result<()> {
        let mut disk = Loop::filesystem()?;
        disk.assignment.format_blank = false;
        disk.register()?;
        assert!(disk.mount("one", false).is_err());
        disk.verify_owner()?;
        ensure!(
            Command::new("mkfs.ext4")
                .args(["-q", "-U", UUID])
                .arg(&disk.assignment.path)
                .status()?
                .success(),
            "preformat control"
        );
        disk.assignment.uuid = "17fdca7a-c29c-4b74-8125-18dc45bdde9e".into();
        disk.register()?;
        assert!(disk.mount("two", false).is_err());
        disk.assignment.uuid = UUID.into();
        disk.register()?;
        let existing = disk.mount("one", false)?;
        fs::write(existing.target.join("data"), b"preformatted")?;
        filesystem::unpublish(&disk.pod("one"))?;
        let again = disk.mount("three", true)?;
        assert_eq!(fs::read(again.target.join("data"))?, b"preformatted");
        filesystem::unpublish(&disk.pod("three"))?;
        Ok(())
    })
    .await?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn online_growth() -> Result<()> {
    tokio::task::spawn_blocking(|| -> Result<()> {
        let mut disk = Loop::filesystem()?;
        let new_size = 30 << 20;
        disk.assignment.grow_to = Some(new_size);
        disk.register()?;
        let publication = disk.mount("one", false)?;
        fs::write(publication.target.join("probe"), b"retained")?;
        assert!(publication.grow(new_size).is_err());
        assert!(publication.grow(10 << 20).is_err());
        disk.verify_owner()?;
        let image = disk.root.path().join("image");
        ensure!(image.metadata()?.len() == 20 << 20, "wrong initial size");
        OpenOptions::new()
            .write(true)
            .open(&image)?
            .set_len(new_size)?;
        ensure!(
            Command::new("losetup")
                .arg("-c")
                .arg(&disk.assignment.path)
                .status()?
                .success(),
            "refresh scratch loop"
        );
        publication.grow(new_size)?;
        publication.grow(new_size)?;
        assert_eq!(fs::read(publication.target.join("probe"))?, b"retained");
        filesystem::unpublish(&disk.pod("one"))?;
        let again = disk.mount("two", true)?;
        assert_eq!(fs::read(again.target.join("probe"))?, b"retained");
        filesystem::unpublish(&disk.pod("two"))?;
        Ok(())
    })
    .await?
}
