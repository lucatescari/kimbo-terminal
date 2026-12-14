//! Where the tool may write: never into a git work tree, except the
//! git-ignored `kimbo-next/recordings/local/`.

use std::fs;
use vt_record::paths::{check_out_path, local_dir, repo_root};

fn fake_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::create_dir_all(dir.path().join("kimbo-next/crates/kimbo-vt/tests")).unwrap();
    dir
}

#[test]
fn the_local_folder_is_allowed_and_created() {
    let repo = fake_repo();
    let out = repo.path().join("kimbo-next/recordings/local/zsh.kvtrec");
    let ok = check_out_path(&out, repo.path()).unwrap();
    assert!(repo.path().join("kimbo-next/recordings/local").is_dir());
    assert_eq!(ok.file_name().unwrap(), "zsh.kvtrec");
}

#[test]
fn anywhere_else_in_the_repo_is_refused() {
    let repo = fake_repo();
    for rel in [
        "zsh.kvtrec",
        "kimbo-next/zsh.kvtrec",
        "kimbo-next/recordings/zsh.kvtrec",
        "kimbo-next/crates/kimbo-vt/tests/recordings/zsh.kvtrec",
        // `..` that climbs out of the local folder.
        "kimbo-next/recordings/local/../zsh.kvtrec",
        "kimbo-next/recordings/local/../../crates/zsh.kvtrec",
    ] {
        let out = repo.path().join(rel);
        let err = check_out_path(&out, repo.path()).unwrap_err();
        assert!(err.contains("recordings/local"), "{rel}: {err}");
        assert!(!out.exists(), "{rel} was created");
    }
    // A test recordings folder that does not exist yet is not created.
    assert!(!repo
        .path()
        .join("kimbo-next/crates/kimbo-vt/tests/recordings")
        .exists());
}

#[test]
fn a_symlink_into_the_repo_is_refused() {
    let repo = fake_repo();
    let outside = tempfile::tempdir().unwrap();
    let link = outside.path().join("link");
    std::os::unix::fs::symlink(repo.path().join("kimbo-next"), &link).unwrap();
    assert!(check_out_path(&link.join("zsh.kvtrec"), repo.path()).is_err());
}

#[test]
fn another_git_work_tree_is_refused_too() {
    let repo = fake_repo();
    let other = fake_repo();
    assert!(check_out_path(&other.path().join("a.kvtrec"), repo.path()).is_err());
}

#[test]
fn outside_any_repo_is_allowed() {
    let repo = fake_repo();
    let outside = tempfile::tempdir().unwrap();
    let out = outside.path().join("a.kvtrec");
    assert!(check_out_path(&out, repo.path()).is_ok());
}

#[test]
fn the_real_local_folder_is_git_ignored() {
    // The real repository: the rule lives in the root .gitignore.
    let root = repo_root();
    assert!(root.join(".git").exists(), "{}", root.display());
    let probe = local_dir(&root).join("probe.kvtrec");
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["check-ignore", "-q", "--no-index"])
        .arg(&probe)
        .status()
        .unwrap();
    assert!(status.success(), "{} is not git-ignored", probe.display());
}
