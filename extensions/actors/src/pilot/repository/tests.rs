use super::*;
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn installed_git() -> (PathBuf, String) {
    let path = env::split_paths(&env::var_os("PATH").unwrap())
        .filter(|p| p.is_absolute())
        .map(|p| p.join("git"))
        .find(|p| p.is_file())
        .expect("disposable repository tests require Git in PATH");
    let pin = hex::encode(Sha256::digest(fs::read(&path).unwrap()));
    (path, pin)
}

fn setup() -> Result<(Disposable, Review, Patch, i64)> {
    let (executable, pin) = installed_git();
    let (review, files, patch) = fixture();
    let now = review.binding.expires_at - 30;
    Ok((
        Disposable::create(&executable, &pin, files, &review)?,
        review,
        patch,
        now,
    ))
}

#[test]
fn pin_is_required_before_git_can_run() {
    let (path, pin) = installed_git();
    assert!(Git::new(&path, &"0".repeat(64)).is_err());
    assert!(Git::new(Path::new("git"), &pin).is_err());
}

#[test]
fn reads_and_stages_exactly_one_blob_without_moving_main() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let root = repo.git.root().to_owned();
    let snapshot = repo.snapshot(&review, now)?;
    assert_eq!(snapshot.read("src/lib.rs")?, "pub const STOCK: u8 = 2;\n");
    assert!(snapshot.read("private.txt").is_err());
    assert!(snapshot.read("../private.txt").is_err());
    for path in ["tests/stock.rs", "private.txt", "src/../src/lib.rs"] {
        assert!(
            repo.stage(
                &review,
                now,
                Patch {
                    path: path.into(),
                    ..patch.clone()
                }
            )
            .is_err()
        );
    }
    let candidate = repo.stage(&review, now, patch.clone())?;
    assert_eq!(
        repo.git.file(&candidate.head, "src/lib.rs")?,
        "pub const STOCK: u8 = 3;\n"
    );
    assert_eq!(repo.git.file(&candidate.head, "private.txt")?, "excluded\n");
    assert_eq!(repo.git.tip(MAIN)?, candidate.base);
    assert_eq!(
        repo.git.run(
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                &candidate.head
            ],
            &[],
            None
        )?,
        "src/lib.rs\n"
    );
    assert_eq!(repo.stage(&review, now, patch)?.head, candidate.head);
    drop(repo);
    assert!(!root.exists());
    Ok(())
}

#[test]
fn changed_base_or_approval_fences_snapshot_and_patch() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let mut changed = review.clone();
    changed.binding.grant_revision += 1;
    assert!(repo.snapshot(&changed, now).is_err());
    assert!(repo.stage(&changed, now, patch.clone()).is_err());
    assert!(repo.snapshot(&review, review.binding.expires_at).is_err());
    changed = review.clone();
    changed.readable.insert("private.txt".into());
    assert!(repo.snapshot(&changed, now).is_err());
    let change = repo.stage(&review, now, patch.clone())?;
    repo.git
        .run(&["update-ref", MAIN, &change.head, &change.base], &[], None)?;
    assert!(repo.stage(&review, now, patch).is_err());
    Ok(())
}
