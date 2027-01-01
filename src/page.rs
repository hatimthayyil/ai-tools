use std::{
    collections::BTreeSet,
    env,
    ffi::OsStr,
    fs::{DirBuilder, File},
    io::{self, Write},
    ops::Range,
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStrExt, fs::DirBuilderExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, RenameFlags, linkat, mkdirat, openat, renameat_with,
    statat, unlinkat,
};
use uuid::Uuid;

use crate::{
    file::{AtPath, pretty},
    harness::codex::rules,
};

/// The largest part of a paged output, in bytes: under Claude Code's 30,000-character cap on
/// a command's output.
pub const PART: u64 = 20_000;

/// How long a saved view lasts after it was last read.
pub const LIFE: Duration = Duration::from_secs(10 * 60);

/// The command that prints the next part.
pub const PAGE: &str = "ai page";

/// `ai page`: a part of a paged output, as the part before it names it.
#[derive(Args, Debug)]
pub struct Cli {
    #[arg(help = "a view and its part, as printed: 17:2")]
    page: String,
}

impl Cli {
    /// Prints the part from the views in the cache folder to stdout.
    pub fn exec(self) -> Result<ExitCode> {
        show(&cache()?, &self.page, &mut io::stdout().lock()).map(|()| ExitCode::SUCCESS)
    }
}

/// ai's folder in the user's cache, for what it can make again: `$XDG_CACHE_HOME/ai`, else
/// `~/.cache/ai`.
pub fn cache_home() -> Result<PathBuf> {
    let base = match env::var_os("XDG_CACHE_HOME").map(PathBuf::from) {
        Some(d) if d.is_absolute() => d,
        _ => env::home_dir()
            .context("No home directory to keep ai's cache in.")?
            .join(".cache"),
    };
    Ok(base.join("ai"))
}

/// Where paged outputs are saved: `views` in [`cache_home`].
pub fn cache() -> Result<PathBuf> {
    Ok(cache_home()?.join("views"))
}

/// `text` in parts of at most `max` bytes, each cut after its last line end when that keeps
/// at least half of it, else at a character boundary.
pub fn pages(text: &str, max: u64) -> Vec<&str> {
    let max = max.max(1) as usize;
    let (mut out, mut rest) = (Vec::new(), text);
    while rest.len() > max {
        let cut = rest.floor_char_boundary(max);
        let at = match rest[..cut].rfind('\n') {
            Some(k) if k + 1 >= cut / 2 => k + 1,
            _ if cut == 0 => rest.ceil_char_boundary(1),
            _ => cut,
        };
        out.push(&rest[..at]);
        rest = &rest[at..];
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(rest);
    }
    out
}

/// `entries` in parts of at most `max` bytes, each cut only between entries: an entry larger
/// than `max` is a part of its own, whole.
pub fn packed(entries: &[String], max: u64) -> Vec<String> {
    let mut out = vec![String::new()];
    for e in entries {
        let last = out.last_mut().expect("a part");
        if !last.is_empty() && (last.len() + e.len()) as u64 > max {
            out.push(String::new());
        }
        out.last_mut().expect("a part").push_str(e);
    }
    out
}

/// Prints `text`: whole when `whole` or when it fits one part, else in [`PART`]-byte parts
/// ([`pages`]), each headed by `command`: the first here, all of them saved in `views` for
/// [`PAGE`].
pub fn print(
    out: &mut dyn Write,
    views: &Path,
    command: &str,
    text: &str,
    whole: bool,
) -> Result<()> {
    let parts = match whole {
        true => vec![text],
        false => pages(text, PART),
    };
    parted(out, views, command, &parts)
}

/// Prints `entries` joined, as [`print()`] does `text`, but in parts cut only between entries
/// ([`packed`]).
pub fn print_entries(
    out: &mut dyn Write,
    views: &Path,
    command: &str,
    entries: &[String],
    whole: bool,
) -> Result<()> {
    let parts = match whole {
        true => vec![entries.concat()],
        false => packed(entries, PART),
    };
    parted(out, views, command, &parts)
}

/// Prints `parts`: the one alone, else each headed by `command`, the first here, all of them
/// saved in `views`.
fn parted(
    out: &mut dyn Write,
    views: &Path,
    command: &str,
    parts: &[impl AsRef<str>],
) -> Result<()> {
    let n = parts.len();
    if n == 1 {
        let text = parts[0].as_ref();
        writeln!(out, "{}", text.strip_suffix('\n').unwrap_or(text))?;
        return Ok(());
    }
    let parts = parts
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let p = p.as_ref();
            let body = p.strip_suffix('\n').unwrap_or(p);
            format!("{}\n{body}\n", header(command, k + 1, n, ""))
        })
        .collect();
    save_first(out, views, parts)
}

/// The parts of a search's matches, given each match's size, oldest first: part 1 the newest
/// that fit in [`PART`] bytes (at least one), each later part the newest of those left.
pub fn newest_first(sizes: &[u64]) -> Vec<Range<usize>> {
    let (mut parts, mut end) = (Vec::new(), sizes.len());
    while end > 0 {
        let (mut start, mut size) = (end - 1, sizes[end - 1]);
        while start > 0 && size + sizes[start - 1] <= PART {
            start -= 1;
            size += sizes[start];
        }
        parts.push(start..end);
        end = start;
    }
    parts
}

/// Prints a search's matches, given each kept match's size, oldest first, of `hits`, and
/// `render` giving the lines of those in a range: all of them then how many, when `whole` or
/// when they fit one part; else in parts newest first ([`newest_first`]), each headed by
/// `command` and how many it holds: the first here, all of them saved in `views`.
pub fn search(
    out: &mut dyn Write,
    views: &Path,
    command: &str,
    sizes: &[u64],
    hits: u64,
    whole: bool,
    render: impl Fn(Range<usize>) -> String,
) -> Result<()> {
    let kept = sizes.len() as u64;
    let parts = match whole {
        true => Vec::new(),
        false => newest_first(sizes),
    };
    if parts.len() < 2 {
        let all = match kept < hits {
            true => format!("Newest {kept} of {hits} matches."),
            false if hits == 1 => "1 match.".into(),
            false => format!("{hits} matches."),
        };
        writeln!(out, "{}{all}", render(0..sizes.len()))?;
        return Ok(());
    }
    let of = match kept < hits {
        true => format!("the newest {kept} of {hits} matches"),
        false => format!("{hits} matches"),
    };
    let n = parts.len();
    let parts = parts
        .into_iter()
        .enumerate()
        .map(|(k, r)| {
            let detail = format!(", newest first: {} of {of}", r.len());
            format!("{}\n{}", header(command, k + 1, n, &detail), render(r))
        })
        .collect();
    save_first(out, views, parts)
}

/// The line that heads part `k` of `n` of `command`'s output, with `detail` on it.
fn header(command: &str, k: usize, n: usize, detail: &str) -> String {
    format!("{command}, part {k} of {n}{detail}.")
}

/// Saves `parts` as a new view in `views` and prints the first.
fn save_first(out: &mut dyn Write, views: &Path, parts: Vec<String>) -> Result<()> {
    let v = save(views, &parts)?;
    put(out, &parts, v, 1)
}

/// Part `k` of view `v`'s `parts`, then, while parts remain, the command for the next.
fn put(out: &mut dyn Write, parts: &[String], v: u64, k: usize) -> Result<()> {
    out.write_all(parts[k - 1].as_bytes())?;
    if k < parts.len() {
        writeln!(out, "Next: {PAGE} {v}:{}", k + 1)?;
    }
    Ok(())
}

/// Whether a view last read `at` then has expired.
fn expired(at: SystemTime) -> bool {
    at.elapsed().is_ok_and(|age| age > LIFE)
}

/// The folder of the saved views ([`cache`]), open, and what ai does to the files in it.
///
/// In a session of Codex, neither that folder, nor ai's folder that holds it, nor a view is followed where it is
/// a link: the sandbox may let Codex's model write there, and a rule have ai run outside the sandbox at its
/// word. Elsewhere a link is followed, as to another disk.
struct Folder {
    dir: OwnedFd,
    path: PathBuf,
    follows: bool,
}

/// The error for `path`, a link that is not followed.
fn link(path: &Path) -> anyhow::Error {
    anyhow!(
        "{} is a link, which ai does not follow for its views in a session of Codex. Run the command \
         outside Codex, or have the user put a real one in its place.",
        pretty(path)
    )
}

impl Folder {
    /// The folder at `path`, which is made, private to the user, if it is missing.
    fn make(path: &Path) -> Result<Folder> {
        let found = Folder::open(path, true)?;
        found.with_context(|| format!("{} went while this ran.", pretty(path)))
    }

    /// The folder at `path`; `None` without one.
    fn find(path: &Path) -> Result<Option<Folder>> {
        Folder::open(path, false)
    }

    fn open(path: &Path, makes: bool) -> Result<Option<Folder>> {
        let holder = path.parent().unwrap_or(path);
        let mut at = holder.parent().unwrap_or(holder).to_path_buf();
        if makes {
            let made = DirBuilder::new().recursive(true).mode(0o700).create(&at);
            rules::written_at(made, &at)?;
        }
        let follows = !rules::is_in_session();
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let own = match follows {
            true => flags,
            false => flags | OFlags::NOFOLLOW,
        };
        let mut dir = match openat(CWD, &at, flags, Mode::empty()) {
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            opened => opened.map_err(io::Error::from).at(&at)?,
        };
        for name in [holder.file_name(), path.file_name()].into_iter().flatten() {
            at.push(name);
            if makes {
                match mkdirat(&dir, name, Mode::RWXU) {
                    Err(rustix::io::Errno::EXIST) => {}
                    made => rules::written_at(made.map_err(io::Error::from), &at)?,
                }
            }
            dir = match openat(&dir, name, own, Mode::empty()) {
                Err(rustix::io::Errno::NOENT) if !makes => return Ok(None),
                Err(_) if !follows && at.is_symlink() => return Err(link(&at)),
                opened => opened.map_err(io::Error::from).at(&at)?,
            };
        }
        Ok(Some(Folder {
            dir,
            path: at,
            follows,
        }))
    }

    /// The regular file `name`, open for reading and writing; `None` without one.
    fn file(&self, name: &str) -> Result<Option<File>> {
        let path = self.path.join(name);
        // A pipe of that name holds nothing up.
        let mut flags = OFlags::RDWR | OFlags::NONBLOCK | OFlags::CLOEXEC;
        flags.set(OFlags::NOFOLLOW, !self.follows);
        let file = match openat(&self.dir, name, flags, Mode::empty()) {
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(rustix::io::Errno::LOOP) if !self.follows => return Err(link(&path)),
            opened => rules::written_at(opened.map_err(io::Error::from), &path)?,
        };
        let file = File::from(file);
        match file.metadata().at(&path)?.is_file() {
            true => Ok(Some(file)),
            false => bail!("{} is no file that ai wrote.", pretty(&path)),
        }
    }

    /// The numbers of the views here, once those that expired are deleted, and what a run that was ended left
    /// half written. Nothing else here is ai's, and it stays.
    fn sweep(&self) -> Result<BTreeSet<u64>> {
        let mut taken = BTreeSet::new();
        let entries = Dir::read_from(&self.dir).map_err(io::Error::from);
        for entry in entries.at(&self.path)? {
            let entry = entry.map_err(io::Error::from).at(&self.path)?;
            let name = entry.file_name();
            let Some(own) = Own::of(OsStr::from_bytes(name.to_bytes())) else {
                continue;
            };
            let Ok(found) = statat(&self.dir, name, AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            let at = UNIX_EPOCH + Duration::from_secs(found.st_mtime.try_into().unwrap_or(0));
            if FileType::from_raw_mode(found.st_mode) == FileType::RegularFile && expired(at) {
                match unlinkat(&self.dir, name, AtFlags::empty()) {
                    Ok(()) | Err(rustix::io::Errno::NOENT) => continue,
                    gone => rules::written_at(
                        gone.map_err(io::Error::from),
                        &self.path.join(OsStr::from_bytes(name.to_bytes())),
                    )?,
                }
            }
            if let Own::View(v) = own {
                taken.insert(v);
            }
        }
        Ok(taken)
    }

    /// Writes `bytes` as the view of the lowest number from 1 that is not `taken`, whole or not at all.
    fn add(&self, bytes: &[u8], mut taken: BTreeSet<u64>) -> Result<u64> {
        let part = format!("{PART_START}{}", Uuid::new_v4().simple());
        let at = self.path.join(&part);
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let made = openat(&self.dir, &part, flags, Mode::RUSR | Mode::WUSR);
        let mut file = File::from(rules::written_at(
            made.map_err(io::Error::from),
            &self.path,
        )?);
        let named = file.write_all(bytes).at(&at).and_then(|()| {
            loop {
                let v = (1..).find(|v| !taken.contains(v)).unwrap_or(u64::MAX);
                let name = view(v);
                match self.name(&part, &name) {
                    Err(rustix::io::Errno::EXIST) => taken.insert(v),
                    named => {
                        let named = named.map_err(io::Error::from);
                        return named.at(&self.path.join(name)).map(|()| v);
                    }
                };
            }
        });
        if named.is_err() {
            let _ = unlinkat(&self.dir, &part, AtFlags::empty());
        }
        named
    }

    /// Renames the file `part` to `name`, unless there is one. Some file systems, such as NFS, know no such
    /// rename: there it gets the name as a second one, and then loses the first.
    fn name(&self, part: &str, name: &str) -> rustix::io::Result<()> {
        match renameat_with(&self.dir, part, &self.dir, name, RenameFlags::NOREPLACE) {
            Err(rustix::io::Errno::NOSYS | rustix::io::Errno::INVAL) => {}
            renamed => return renamed,
        }
        linkat(&self.dir, part, &self.dir, name, AtFlags::empty())?;
        // What is left of it, the next sweep deletes.
        let _ = unlinkat(&self.dir, part, AtFlags::empty());
        Ok(())
    }
}

/// What begins the name of a view that is being written.
const PART_START: &str = ".view-";

/// A file that ai makes in the folder of the views, by its name.
enum Own {
    /// A view, by its number.
    View(u64),
    /// One that is being written.
    Part,
}

impl Own {
    fn of(name: &OsStr) -> Option<Own> {
        let name = name.to_str()?;
        if let Some(rest) = name.strip_prefix(PART_START) {
            return Uuid::try_parse(rest).is_ok().then_some(Own::Part);
        }
        let v = name.strip_suffix(".json")?.parse().ok()?;
        (view(v) == name).then_some(Own::View(v))
    }
}

/// The name of the file of view `v`.
fn view(v: u64) -> String {
    format!("{v}.json")
}

/// Saves `parts` in `views`, private to the user, as the view with the lowest free number,
/// after deleting the expired ones; its number.
pub fn save(views: &Path, parts: &[String]) -> Result<u64> {
    let folder = Folder::make(views)?;
    let taken = folder.sweep()?;
    folder.add(&serde_json::to_vec(parts)?, taken)
}

/// Prints the part `page` names, `<view>:<part>`, of a view saved in `views`, which then lasts
/// another [`LIFE`].
pub fn show(views: &Path, page: &str, out: &mut dyn Write) -> Result<()> {
    let bad = || anyhow!("'{page}' is not a page. Copy it as printed, like 17:2.");
    let (v, k) = page.split_once(':').ok_or_else(bad)?;
    let (v, k): (u64, usize) = (v.parse().map_err(|_| bad())?, k.parse().map_err(|_| bad())?);
    let gone = || anyhow!("View {v} is gone: run the command again.");
    let name = view(v);
    let p = views.join(&name);
    let folder = Folder::find(views)?.ok_or_else(gone)?;
    let f = folder.file(&name)?.ok_or_else(gone)?;
    if expired(f.metadata().and_then(|m| m.modified()).at(&p)?) {
        return Err(gone());
    }
    let parts: Vec<String> = serde_json::from_reader(io::BufReader::new(&f))
        .with_context(|| format!("View {v} is unreadable: run the command again."))?;
    f.set_modified(SystemTime::now()).at(&p)?;
    let n = parts.len();
    if k == 0 || k > n {
        bail!("View {v} has no part {k}: it has {n}.");
    }
    put(out, &parts, v, k)
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use tempfile::TempDir;

    use super::*;

    fn printed(f: impl FnOnce(&mut Vec<u8>) -> Result<()>) -> String {
        let mut out = Vec::new();
        f(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn page(views: &Path, page: &str) -> Result<String> {
        let mut out = Vec::new();
        show(views, page, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    /// Makes view `v` in `views` last read `ago`.
    fn read_ago(views: &Path, v: u64, ago: Duration) {
        File::options()
            .write(true)
            .open(views.join(format!("{v}.json")))
            .unwrap()
            .set_modified(SystemTime::now() - ago)
            .unwrap();
    }

    #[test]
    fn searches_page_the_newest_first() {
        assert_eq!(newest_first(&[]), Vec::<Range<usize>>::new());
        assert_eq!(newest_first(&[5, 15_000, 4_000, 3_000]), [2..4, 0..2]);
        assert_eq!(newest_first(&[30_000, 1]), [1..2, 0..1]);
        let tmp = TempDir::new().unwrap();
        let views = tmp.path();
        let render = |r: Range<usize>| r.map(|k| format!("m{k}\n")).collect::<String>();
        let search = |sizes: &[u64], hits, whole| {
            printed(|o| super::search(o, views, "ai s", sizes, hits, whole, render))
        };
        assert_eq!(search(&[1, 2], 2, false), "m0\nm1\n2 matches.\n");
        assert_eq!(search(&[1], 1, false), "m0\n1 match.\n");
        assert_eq!(search(&[1, 2], 9, true), "m0\nm1\nNewest 2 of 9 matches.\n");
        let sizes = [15_000, 15_000, 15_000];
        assert_eq!(
            search(&sizes, 3, true),
            "m0\nm1\nm2\n3 matches.\n",
            "whole saves nothing"
        );
        assert_eq!(fs::read_dir(views).unwrap().count(), 0);
        assert_eq!(
            search(&sizes, 5, false),
            "ai s, part 1 of 3, newest first: 1 of the newest 3 of 5 matches.\nm2\nNext: ai page 1:2\n"
        );
        assert_eq!(
            page(views, "1:3").unwrap(),
            "ai s, part 3 of 3, newest first: 1 of the newest 3 of 5 matches.\nm0\n"
        );
    }

    #[test]
    fn pages_cut_at_line_ends_and_characters() {
        assert_eq!(pages("abc", 10), ["abc"]);
        assert_eq!(pages("ab\ncdef\ngh", 8), ["ab\ncdef\n", "gh"]);
        assert_eq!(pages("a\nbcdefgh", 6), ["a\nbcde", "fgh"]);
        assert_eq!(pages("ééé", 3), ["é", "é", "é"]);
        assert_eq!(pages("ééé", 1), ["é", "é", "é"]);
    }

    #[test]
    fn parts_are_saved_and_read_by_their_page() {
        let tmp = TempDir::new().unwrap();
        let views = &tmp.path().join("views");
        let text = format!("{}\n{}\n", "a".repeat(15_000), "b".repeat(15_000));
        let print = |whole| printed(|o| super::print(o, views, "ai x", &text, whole));
        assert_eq!(print(true), text);
        assert!(!views.exists(), "whole saves nothing");
        let first = print(false);
        assert!(first.starts_with("ai x, part 1 of 2.\naaa"), "{first}");
        assert!(first.ends_with("a\nNext: ai page 1:2\n"), "{first}");
        let second = page(views, "1:2").unwrap();
        assert_eq!(
            second,
            format!("ai x, part 2 of 2.\n{}\n", "b".repeat(15_000))
        );
        assert_eq!(
            page(views, "1:1").unwrap(),
            first,
            "a part reads again as printed"
        );
        assert_eq!(
            fs::metadata(views).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(
            print(false).ends_with("Next: ai page 2:2\n"),
            "a new number"
        );
        let short = |whole| printed(|o| super::print(o, views, "ai x", "x\n", whole));
        assert_eq!((short(true), short(false)), ("x\n".into(), "x\n".into()));
        for (p, e) in [
            ("1:3", "View 1 has no part 3: it has 2."),
            ("1:0", "View 1 has no part 0: it has 2."),
            ("9:1", "View 9 is gone: run the command again."),
            ("1", "'1' is not a page. Copy it as printed, like 17:2."),
            ("x:1", "'x:1' is not a page. Copy it as printed, like 17:2."),
        ] {
            assert_eq!(page(views, p).unwrap_err().to_string(), e);
        }
        let none = tmp.path().join("none");
        assert_eq!(
            page(&none, "1:2").unwrap_err().to_string(),
            "View 1 is gone: run the command again."
        );
    }

    #[test]
    fn a_cut_inside_an_entry_moves_to_its_start() {
        let turn = "12\n.0|user: go\n.1|ai: done\n".to_string();
        let entries = ["a|one\n".to_string(), "b|two\n".to_string(), turn.clone()];
        let parts = packed(&entries, 20);
        assert_eq!(parts, ["a|one\nb|two\n", turn.as_str()]);
        assert_eq!(parts.concat(), entries.concat());
    }

    #[test]
    fn an_entry_over_the_part_size_gets_a_part_of_its_own() {
        let big = format!("7\n.0|user: {}\n", "x".repeat(50));
        let entries = ["a|one\n".to_string(), big.clone(), "b|two\n".to_string()];
        assert_eq!(packed(&entries, 20), ["a|one\n", big.as_str(), "b|two\n"]);
        assert_eq!(packed(std::slice::from_ref(&big), 20), [big.as_str()]);
        assert_eq!(packed(&[], 20), [""]);
    }

    #[test]
    fn printed_entries_page_between_entries() {
        let tmp = TempDir::new().unwrap();
        let views = &tmp.path().join("views");
        let a = format!("1\n.0|{}\n", "a".repeat(12_000));
        let b = format!("2\n.0|{}\n.1|{}\n", "b".repeat(6_000), "c".repeat(6_000));
        let entries = [a.clone(), b.clone()];
        let print = |whole| printed(|o| super::print_entries(o, views, "ai x", &entries, whole));
        assert_eq!(print(true), entries.concat());
        let first = print(false);
        assert_eq!(first, format!("ai x, part 1 of 2.\n{a}Next: ai page 1:2\n"));
        assert_eq!(
            page(views, "1:2").unwrap(),
            format!("ai x, part 2 of 2.\n{b}")
        );
    }

    #[test]
    fn views_expire_unread_and_free_their_numbers() {
        let tmp = TempDir::new().unwrap();
        let views = tmp.path();
        let parts = |s: &str| vec![format!("{s} 1\n"), format!("{s} 2\n")];
        assert_eq!(save(views, &parts("a")).unwrap(), 1);
        assert_eq!(save(views, &parts("b")).unwrap(), 2);
        assert_eq!(save(views, &parts("c")).unwrap(), 3);
        read_ago(views, 1, LIFE + Duration::from_secs(1));
        assert_eq!(
            page(views, "1:2").unwrap_err().to_string(),
            "View 1 is gone: run the command again.",
            "expired before it is deleted"
        );
        read_ago(views, 2, LIFE - Duration::from_secs(5));
        assert_eq!(page(views, "2:1").unwrap(), "b 1\nNext: ai page 2:2\n");
        read_ago(views, 3, LIFE + Duration::from_secs(1));
        assert_eq!(
            save(views, &parts("d")).unwrap(),
            1,
            "the lowest free number"
        );
        assert_eq!(page(views, "1:1").unwrap(), "d 1\nNext: ai page 1:2\n");
        assert_eq!(page(views, "2:2").unwrap(), "b 2\n", "reading kept it");
        assert_eq!(save(views, &parts("e")).unwrap(), 3);
        assert_eq!(save(views, &parts("f")).unwrap(), 4);
        let mut names: Vec<_> = fs::read_dir(views)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["1.json", "2.json", "3.json", "4.json"]);
    }

    #[test]
    fn sessions_saving_at_once_get_numbers_of_their_own() {
        let tmp = TempDir::new().unwrap();
        let views = tmp.path();
        let mut got: Vec<u64> = std::thread::scope(|s| {
            let saves: Vec<_> = (0..8)
                .map(|k| s.spawn(move || save(views, &[format!("{k}\n"), "x\n".into()]).unwrap()))
                .collect();
            saves.into_iter().map(|h| h.join().unwrap()).collect()
        });
        got.sort();
        assert_eq!(got, (1..=8).collect::<Vec<_>>());
    }
}
