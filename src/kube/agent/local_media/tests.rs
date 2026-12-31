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
                path,
                device: String::new(),
                boot_id: String::new(),
                diskseq: 0,
                pv_uid: "pv".into(),
                bytes,
                mode: "Block".into(),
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

    fn verify_owner(&self) -> Result<()> {
        let image = self.root.path().join("image");
        let output = Command::new("losetup")
            .args(["--list", "--noheadings", "--output", "NAME", "--associated"])
            .arg(&image)
            .output()?;
        ensure!(
            output.status.success()
                && Path::new(std::str::from_utf8(&output.stdout)?.trim()) == self.assignment.path,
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
        assert!(self.verify_owner().is_err(), "loop still attached");
    }
}

#[test]
fn raw_lifecycle() -> Result<()> {
    let mut disk = Loop::new()?;
    let pod = disk.root.path().join("pods/one");
    let path = disk.assignment.path.clone();
    let open = || Raw::open(&pod, "pv", &path);
    assert!(open().is_err());
    disk.assignment.diskseq += 1;
    disk.register()?;
    assert!(open().is_err());
    disk.assignment.diskseq -= 1;
    disk.register()?;
    assert!(Raw::open(&pod, "other", &path).is_err());
    let one = open()?;
    let two = Raw::open(&disk.root.path().join("pods/two"), "pv", &path)?;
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
    assert!(probe().is_err());
    let mut check = [0; 6];
    two.file.read_exact_at(&mut check, 4096)?;
    assert_eq!(&check, b"native");
    drop(two);
    drop(probe()?);
    open()?.file.read_exact_at(&mut check, 4096)?;
    assert_eq!(&check, b"native");
    Ok(())
}
