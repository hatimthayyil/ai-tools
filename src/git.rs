//! git as `ai` meets it in a repository the user also runs git in: refs read as git reads them,
//! and git's lock of a file taken as git takes it.

use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, bail};
use gix::{ObjectId, lock::acquire::Fail};

use crate::file::{AtPath, pretty};

/// The sha1 blob id of `input`: the id git gives a file holding it.
pub fn hash(input: &str) -> Result<String> {
    let id = gix::objs::compute_hash(
        gix::hash::Kind::Sha1,
        gix::objs::Kind::Blob,
        input.as_bytes(),
    )?;
    Ok(id.to_string())
}

/// How long a lock is waited for where `core.filesRefLockTimeout` gives no time: git's own wait
/// for a ref's.
const LOCK_WAIT: Duration = Duration::from_millis(100);

/// The file the ref `name`, one under `refs/`, has to itself in `repo` until git packs it.
fn loose(repo: &gix::Repository, name: &str) -> PathBuf {
    repo.refs.common_dir_resolved().join(name)
}

/// The commit the ref `name`, one under `refs/`, names in `repo`; `None` without the ref.
///
/// It is read as git reads it: the ref's own file, and only without one a `packed-refs` opened
/// for this read. gix looks in the `packed-refs` it last read, then at the ref's file, so a ref
/// git packs between the two reads as it was before, or as absent.
pub fn tip(repo: &gix::Repository, name: &str) -> Result<Option<ObjectId>> {
    let path = loose(repo, name);
    match fs::read(&path) {
        Ok(text) => match ObjectId::from_hex(text.trim_ascii_end()) {
            Ok(id) => Ok(Some(id)),
            Err(_) => bail!("{} names no commit.", pretty(&path)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound || path.is_dir() => {
            let Some(packed) = repo.refs.open_packed_buffer().map_err(gix::Error::from)? else {
                return Ok(None);
            };
            let found = packed.try_find(name).map_err(gix::Error::from)?;
            Ok(found.map(|r| r.target()))
        }
        Err(e) => Err(e).at(&path),
    }
}

/// How long `repo`'s git waits for a ref's lock: `core.filesRefLockTimeout` milliseconds, for
/// ever when negative.
fn wait(repo: &gix::Repository) -> Fail {
    match repo.config_snapshot().integer("core.filesRefLockTimeout") {
        None => LOCK_WAIT.into(),
        Some(ms) if ms < 0 => Fail::AfterDurationWithBackoff(Duration::from_secs(u64::MAX)),
        Some(ms) => Duration::from_millis(ms.unsigned_abs()).into(),
    }
}

/// The lock git takes to rewrite the file at `path`: `<path>.lock`, made only where there is
/// none, with mode 0666 less the umask as git makes it; waited for as long as `repo`'s git waits
/// for a ref's lock. Dropped, it goes; a signal that ends `ai` takes it too.
pub fn lock(repo: &gix::Repository, path: &Path) -> gix::ExnResult<gix::lock::File> {
    gix::lock::File::acquire_to_update_resource_with_permissions(path, wait(repo), None, || {
        fs::Permissions::from_mode(0o666)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{error, repo};

    const NAME: &str = "refs/ai/test";

    /// The bare repository at `dir`, made if there is none.
    fn store(dir: &Path) -> gix::Repository {
        if !dir.join("HEAD").exists() {
            gix::init_bare(dir).unwrap();
        }
        gix::open(dir).unwrap()
    }

    /// A new commit of the empty tree on `parent`; `msg` tells it from every other on that parent.
    fn commit(dir: &Path, parent: Option<ObjectId>, msg: &str) -> ObjectId {
        let mut repo = store(dir);
        repo.committer_or_set_fallback("ai", "ai@localhost")
            .unwrap();
        let me = repo.committer().unwrap().unwrap();
        let tree = ObjectId::empty_tree(repo.object_hash());
        repo.new_commit_as(me, me, msg, tree, parent).unwrap().id
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = repo::git(dir).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Points [`NAME`] at `to` as git does.
    fn set(dir: &Path, to: ObjectId) {
        git(dir, &["update-ref", NAME, &to.to_string()]);
    }

    /// Packs every ref of the repository at `dir` and removes the packed refs' own files.
    fn pack(dir: &Path) {
        git(dir, &["pack-refs", "--all", "--prune"]);
    }

    #[test]
    fn a_ref_is_read_from_its_own_file_before_packed_refs() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, repo) = (tmp.path(), store(tmp.path()));
        assert_eq!(tip(&repo, NAME).unwrap(), None);
        let a = commit(dir, None, "a");
        let b = commit(dir, Some(a), "b");
        set(dir, a);
        assert_eq!(tip(&repo, NAME).unwrap(), Some(a));
        pack(dir);
        assert!(
            !dir.join(NAME).exists(),
            "git removed the packed ref's file"
        );
        assert_eq!(tip(&repo, NAME).unwrap(), Some(a));
        set(dir, b);
        assert!(dir.join(NAME).exists());
        assert_eq!(tip(&repo, NAME).unwrap(), Some(b), "its own file wins");
    }

    #[test]
    fn a_ref_git_packed_since_the_repository_was_opened_is_read_as_it_is_now() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, repo) = (tmp.path(), store(tmp.path()));
        let a = commit(dir, None, "a");
        let b = commit(dir, Some(a), "b");
        set(dir, a);
        pack(dir);
        assert_eq!(tip(&repo, NAME).unwrap(), Some(a));
        set(dir, b);
        pack(dir);
        assert_eq!(tip(&repo, NAME).unwrap(), Some(b));
    }

    #[test]
    fn empty_directories_at_the_ref_s_name_are_no_ref() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = store(tmp.path());
        fs::create_dir_all(tmp.path().join(NAME).join("left/over")).unwrap();
        assert_eq!(tip(&repo, NAME).unwrap(), None);
    }

    #[test]
    fn a_ref_file_naming_no_commit_is_an_error_naming_it() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = store(tmp.path());
        let file = tmp.path().join(NAME);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        for text in ["", "ref: refs/heads/main\n", "0123\n"] {
            fs::write(&file, text).unwrap();
            let said = format!("{} names no commit.", pretty(&file));
            assert_eq!(tip(&repo, NAME).unwrap_err().to_string(), said);
        }
    }

    #[test]
    fn a_held_lock_fails_after_the_wait_naming_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = store(tmp.path());
        let config = tmp.path().join("config");
        let held = tmp.path().join("config.lock");
        fs::write(&held, "").unwrap();
        let began = Instant::now();
        let e = lock(&repo, &config).expect_err("the lock is held");
        assert!(began.elapsed() >= LOCK_WAIT, "{:?}", began.elapsed());
        let l = error::line(&gix::Error::from(e).into());
        assert_eq!(l.lines().count(), 1, "{l}");
        assert!(l.contains("could not be obtained after 0.10s"), "{l}");
        assert!(
            l.contains(&format!("The lockfile at '{}'", held.display())),
            "{l}"
        );
        assert!(held.exists(), "another's lock is left alone");
    }

    #[test]
    fn the_wait_for_a_held_lock_is_the_one_git_is_set_to() {
        let tmp = tempfile::tempdir().unwrap();
        store(tmp.path());
        git(tmp.path(), &["config", "core.filesRefLockTimeout", "0"]);
        let repo = store(tmp.path());
        fs::write(tmp.path().join("config.lock"), "").unwrap();
        let e = lock(&repo, &tmp.path().join("config")).expect_err("the lock is held");
        let l = error::line(&gix::Error::from(e).into());
        assert!(l.contains("could not be obtained immediately"), "{l}");
    }
}
