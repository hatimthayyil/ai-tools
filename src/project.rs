use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    str::FromStr,
    sync::atomic::{AtomicBool, Ordering},
};

use ai_server::api::{NotAProjectName, check_project_name};
use anyhow::{Context, Result, anyhow, bail};
use gix::bstr::ByteSlice;
use mti::prelude::*;
use serde::{Deserialize, Deserializer, de::Error as _};
use toml_edit::DocumentMut;

use crate::{
    error,
    file::{self, AtPath, pretty},
    repo,
    settings_file::{self, FILE, Homes, LOCAL, Layer},
    tell::tell,
};

/// The type of a project's id: `project_` and a UUIDv7, as a TypeID.
const PREFIX: &str = "project";

/// `[project]` of a project's `ai.toml`.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[serde(expecting = "a table")]
pub struct Table {
    #[setting(partial(serde(deserialize_with = "id", default)))]
    pub id: Option<String>,
    pub name: Option<String>,
}

/// A project's `ai.toml` as `[project]` reads it: that table, the others left to the parts that
/// read them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested)]
    project: Table,
}

fn id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let id = String::deserialize(d)?;
    check_id(&id).map_err(|e| D::Error::custom(error::line(&e)))?;
    Ok(Some(id))
}

/// `[project]` of the project's `ai.toml` at `p`, empty without the file or the table. Only the
/// file as a whole and that table are checked: a bad key elsewhere in it stops nothing that needs
/// the project.
fn table(p: &Path) -> Result<Table> {
    Ok(settings_file::file_config::<File>(p, Layer::Project)?.project)
}

/// A project: the directory of the nearest `ai.toml` at or above where `ai` runs, never the
/// user's, holding the id `ai init` minted. Its threads and private settings live in its
/// [folder](Project::folder) of the user's repository, `~/ai`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// The directory holding its `ai.toml`.
    pub dir: PathBuf,
    /// Where its checkouts meet: see [`home`].
    pub home: PathBuf,
    pub id: String,
    /// Its slug: `[project] name`, else the directory's name.
    pub name: String,
}

/// Where `~/ai` keeps every project's folder, and `~/.ai` this machine's files for each project's
/// threads, by the project's id.
pub const PROJECTS: &str = "projects";

/// The file in a project's folder naming the project that holds the folder.
const ID: &str = "id";

impl Project {
    /// The project at or above `dir`; `None` without an `ai.toml` holding an id. The user's own
    /// `ai.toml` in `homes` is never a project's.
    pub fn find(homes: &Homes, dir: &Path) -> Result<Option<Project>> {
        match settings_file::project_file(homes, dir) {
            Some(p) => Project::at(&p),
            None => Ok(None),
        }
    }

    /// Refuses what [`Project::init_in`] would refuse in `dir` that its `ai.toml` and the names
    /// `homes.repo` holds tell, and writes nothing: the user's own `ai.toml`, and for a project
    /// with no id yet, a name with a dot or one another project holds. A caller that writes
    /// before `init_in` checks this first.
    pub fn check_init(dir: &Path, homes: &Homes) -> Result<()> {
        let p = dir.join(FILE);
        if settings_file::is_user(homes, &p) {
            bail!(
                "{} holds your own settings; a project's {FILE} sits in its top directory.",
                pretty(&p)
            );
        }
        let t = table(&p)?;
        if t.id.is_none() {
            unminted(dir, t, homes)?;
        }
        Ok(())
    }

    /// [`Project::find`], else an error saying how to make one.
    pub fn require(homes: &Homes, dir: &Path) -> Result<Project> {
        if let Some(p) = Project::find(homes, dir)? {
            return Ok(p);
        }
        match settings_file::project_file(homes, dir) {
            Some(p) => bail!(
                "{} has no project id. Run `ai init` in {}.",
                pretty(&p),
                pretty(p.parent().unwrap_or(&p))
            ),
            None => bail!(
                "Not in a project: no {FILE} here or above. Run `ai init` in the project's top \
                 directory."
            ),
        }
    }

    /// The project of the `ai.toml` at `p`; `None` without the file or an id in it.
    pub(crate) fn at(p: &Path) -> Result<Option<Project>> {
        let t = table(p)?;
        let Some(id) = t.id else {
            return Ok(None);
        };
        let dir = p.parent().unwrap_or(p).to_path_buf();
        let name = name_of(&dir, t.name);
        Ok(Some(Project {
            home: home(&dir)?,
            dir,
            id,
            name,
        }))
    }

    /// The project at `dir`, minting an id into its `ai.toml` when it has none, keeping the
    /// file's other keys and its comments; its [folder](Claim) in `homes.repo` claimed, its
    /// private settings made there and linked from its `ai.local.toml`, that link and
    /// [`PRIVATE`] in its `.gitignore`. Refuses first what [`Project::check_init`] refuses.
    pub fn init_in(dir: &Path, homes: &Homes) -> Result<Project> {
        Ok(Project::init(dir, homes)?.0)
    }

    /// [`Project::init_in`], and whether it minted the project's id: of inits at once in a new
    /// project, one does. Whether there is an id, minting it and claiming the folder are one step
    /// under `~/ai`'s commit lock, which a second init waits for, so it finds the id the first
    /// minted. What refuses an init is looked for before too, so that a refused one writes nothing.
    pub(crate) fn init(dir: &Path, homes: &Homes) -> Result<(Project, bool)> {
        Project::ready(dir, homes)?;
        repo::ensure(&homes.repo)?;
        let _lock = repo::lock(&homes.repo)?;
        let found = Project::ready(dir, homes)?;
        let new = found.is_none();
        let project = match found {
            Some(project) => project,
            None => mint(&dir.join(FILE))?,
        };
        ignore_untracked(dir)?;
        claim(&project, homes)?;
        Ok((project, new))
    }

    /// The project at `dir`, `None` while its `ai.toml` holds no id, once nothing would refuse
    /// [`Project::init`] there. Nothing is written.
    fn ready(dir: &Path, homes: &Homes) -> Result<Option<Project>> {
        Project::check_init(dir, homes)?;
        let p = dir.join(FILE);
        let found = Project::at(&p)?;
        let folder = match &found {
            Some(project) => {
                project.refuse_unconverted(homes)?;
                project.folder(homes)?
            }
            None => unminted(dir, table(&p)?, homes)?,
        };
        settings_file::check_link(&home(dir)?, &folder.join(FILE))?;
        Ok(found)
    }

    /// The folder of `projects/` in `homes.repo` that its id holds, whatever its name; `None`
    /// until [`Claim`] makes one. Every checkout and clone of the project finds the
    /// same folder. An error if two folders hold the id, as when one was copied: its threads
    /// and settings are then split between them, and taking either would hide the other's.
    pub fn held(&self, homes: &Homes) -> Result<Option<PathBuf>> {
        let projects = homes.repo.join(PROJECTS);
        let entries = match fs::read_dir(&projects) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).at(&projects),
        };
        let mut held = Vec::new();
        for e in entries {
            let p = e.at(&projects)?.path();
            if read_id(&p)?.as_deref() == Some(self.id.as_str()) {
                held.push(p);
            }
        }
        held.sort();
        match held.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one.clone())),
            several => Err(self.refuse_several(homes, several)),
        }
    }

    /// The refusal of `several` folders that hold its id, which says how to make them one: the one
    /// under its own name if there is one, else the first. The user does it by hand, since only they
    /// know that a folder is not needed anywhere any more.
    fn refuse_several(&self, homes: &Homes, several: &[PathBuf]) -> anyhow::Error {
        let kept = several
            .iter()
            .find(|p| p.ends_with(&self.name))
            .unwrap_or(&several[0]);
        let rel = |p: &Path| Path::new(PROJECTS).join(p.file_name().unwrap_or_default());
        let others: Vec<PathBuf> = several
            .iter()
            .filter(|p| *p != kept)
            .map(|p| rel(p))
            .collect();
        let others: Vec<&Path> = others.iter().map(PathBuf::as_path).collect();
        let names: Vec<String> = several.iter().map(|p| pretty(p)).collect();
        anyhow!(
            "{} folders of {} hold the id of this project ({}, at {}): {}. Make them one by hand, \
             keeping {}. First bring {} up to date on every computer that shares it: a thread added \
             there later to a folder you remove would not be found. Move the threads in the others' \
             threads/ into the kept one's, renaming one whose name is taken, and its child threads \
             with it (main to main-2, main.pair to main-2.pair). Copy what you need of the others' \
             private settings, ai.toml, into the kept one's. Remove the others and commit with the \
             command that ends this, then run `ai init` in each checkout of the project, which links \
             its private settings there again. The command: {}",
            several.len(),
            pretty(&homes.repo.join(PROJECTS)),
            self.id,
            pretty(&self.dir),
            names.join(", "),
            pretty(kept),
            pretty(&homes.repo),
            repo::by_hand(
                &homes.repo,
                &rel(kept),
                &others,
                &format!("Make the folders of project {} one", self.name)
            )
        )
    }

    /// Its folder in `homes.repo`: the one it [holds](Project::held), else `projects/<name>`,
    /// which [`Claim`] makes. An error if another project holds the name.
    pub fn folder(&self, homes: &Homes) -> Result<PathBuf> {
        match self.held(homes)? {
            Some(p) => Ok(p),
            None => self.named(homes),
        }
    }

    /// `projects/<name>` in `homes.repo`, once [`Project::held`] has found no folder of its own.
    fn named(&self, homes: &Homes) -> Result<PathBuf> {
        free(
            homes,
            &self.name,
            Some(&self.id),
            &format!("this project ({}, at {})", self.id, pretty(&self.dir)),
            &self.dir.join(FILE),
        )
    }

    /// Its private settings: the `ai.toml` in the folder it [holds](Project::held); `None`
    /// while it holds none, since only [`Claim`] makes them.
    pub fn private(&self, homes: &Homes) -> Result<Option<PathBuf>> {
        Ok(self.held(homes)?.map(|f| f.join(FILE)))
    }

    /// The folder its sessions keep their temporary files in: [`TMP`] in its home, so every
    /// checkout's sessions share it, made if missing, for the user alone. A `.gitignore` in it
    /// keeps all it holds out of git, whatever the project's own names, and out of a repository
    /// the user keeps in `.ai`.
    pub fn tmp(&self) -> Result<PathBuf> {
        let dir = self.home.join(TMP);
        let ai = dir.parent().unwrap_or(&dir);
        fs::create_dir_all(ai).at(ai)?;
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            made => made.at(&dir)?,
        }
        let ignore = dir.join(".gitignore");
        if !ignore.exists() {
            file::replace(&ignore, b"*\n")?;
        }
        Ok(dir)
    }

    /// Where ai 0.17 kept this project's threads or private settings, while they await the
    /// [converter](CONVERTER): its home's [`OLD_STORE`] holds threads or settings and `homes.repo`
    /// holds no folder of the project. Once the project holds a folder, what [`OLD_STORE`] still
    /// holds is the user's to keep or delete, and `ai` reads none of it.
    pub fn unconverted(&self, homes: &Homes) -> Result<Option<PathBuf>> {
        let old = self.home.join(OLD_STORE);
        let store = old.join("agents");
        let settings = old.join(FILE);
        let holds = store.exists()
            || match fs::metadata(&settings) {
                Ok(m) => m.len() > 0,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e).at(&settings),
            };
        Ok((holds && self.held(homes)?.is_none()).then_some(old))
    }

    /// Tells once per process ([`tell`]) that the private settings ai 0.17 kept for this project
    /// are read by no command until the [converter](CONVERTER) moves them.
    pub(crate) fn warn_unconverted(&self, homes: &Homes) -> Result<()> {
        static TOLD: AtomicBool = AtomicBool::new(false);
        if let Some(old) = self.unconverted(homes)?
            && fs::metadata(old.join(FILE)).is_ok_and(|m| m.len() > 0)
            && !TOLD.swap(true, Ordering::Relaxed)
        {
            tell(format!(
                "This project's private settings in {} are not read until they are converted: \
                 run `{CONVERTER} {}` of ai 0.21.",
                pretty(&old.join(FILE)),
                pretty(&self.home)
            ));
        }
        Ok(())
    }

    /// An error naming the [converter](CONVERTER) while [`Project::unconverted`] finds a store.
    pub fn refuse_unconverted(&self, homes: &Homes) -> Result<()> {
        match self.unconverted(homes)? {
            Some(old) => bail!(
                "This project's threads and private settings are still in {}, where ai 0.17 kept \
                 them. Convert them to {} with `{CONVERTER} {}` of ai 0.21.",
                pretty(&old),
                pretty(&homes.repo.join(PROJECTS)),
                pretty(&self.home)
            ),
            None => Ok(()),
        }
    }
}

/// Claims a project's [folder](Project::folder) of `~/ai` with its id: makes the folder, and its
/// private settings there if missing, and links them from the project's `ai.local.toml`. Makes
/// `~/ai` a git repository first unless it is one. The id is written whole in `~/ai`'s git
/// directory and renamed in, so a reader, and the disk after a crash, find none or a whole one.
#[derive(Clone, Debug)]
pub struct Claim {
    pub project: Project,
}

impl Claim {
    /// Returns the folder.
    pub fn apply(self, homes: &Homes) -> Result<PathBuf> {
        repo::ensure(&homes.repo)?;
        let _lock = repo::lock(&homes.repo)?;
        claim(&self.project, homes)
    }
}

/// [`Claim::apply`] once `~/ai` is a git repository, whose commit lock the caller holds: taking it
/// again here would wait for the caller for good.
fn claim(project: &Project, homes: &Homes) -> Result<PathBuf> {
    let named = project.folder(homes)?;
    fs::create_dir_all(&named).at(&named)?;
    let id = format!("{}\n", project.id);
    file::create_via(&repo::git_dir(&homes.repo), &named.join(ID), id.as_bytes())?;
    let private = named.join(FILE);
    file::create_new(&private)?;
    link(&project.home.join(LOCAL), &private)?;
    Ok(named)
}

/// `projects/<name>` in `homes.repo`, for `whom`, a project that a look just now found to hold no
/// folder, whose id, if it has one, is `id` and whose `ai.toml` is `file`; an error naming both
/// projects if another holds the name. One that `id` holds was claimed for the project since that
/// look, by another process.
fn free(homes: &Homes, name: &str, id: Option<&str>, whom: &str, file: &Path) -> Result<PathBuf> {
    check_folder_name(name, file)?;
    let projects = homes.repo.join(PROJECTS);
    let named = projects.join(name);
    if let Some(other) = read_id(&named)?
        && Some(other.as_str()) != id
    {
        bail!(
            "Another project ({other}) holds the name {name} in {}, so {whom} can't take it. \
             Give this one another name: set [project] name in {}.",
            pretty(&projects),
            pretty(file)
        );
    }
    Ok(named)
}

/// The folder of `homes.repo` the project at `dir`, whose `ai.toml`, read as `t`, holds no id, would
/// claim: `projects/<name>`. An error if another project holds the name. Another init may have given
/// the project an id since `t` was read, and it does so before it claims the folder: so a refusal
/// stands only while `ai.toml` still holds none, and else the folder is the one of that id.
fn unminted(dir: &Path, t: Table, homes: &Homes) -> Result<PathBuf> {
    let whom = format!("the project at {}", pretty(dir));
    let p = dir.join(FILE);
    free(homes, &name_of(dir, t.name), None, &whom, &p).or_else(|e| match Project::at(&p)? {
        Some(project) => project.folder(homes),
        None => Err(e),
    })
}

/// The name of the project at `dir`: `name`, its `[project] name`, else the directory's name.
fn name_of(dir: &Path, name: Option<String>) -> String {
    name.unwrap_or_else(|| {
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

/// Where ai 0.17 kept a project's threads and private settings, in its [home](Project::home).
pub const OLD_STORE: &str = ".ai/local";

/// What working on the project with agents leaves in it that is no part of it, the user's own to
/// keep: their notes and reports, and [`TMP`].
const PRIVATE: &str = ".ai/";

/// The temporary files of a project's sessions, in its [home](Project::home).
const TMP: &str = ".ai/tmp";

/// The command of ai 0.21 that converts what ai 0.17 kept in [`OLD_STORE`] to the project's folder of
/// `~/ai`.
pub const CONVERTER: &str = "ai convert";

/// Refuses a `name` that cannot name a project, as [`check_project_name`] tells it: a project's folder has
/// its name. `file` is the project's `ai.toml`, where `[project] name` gives the project another name.
fn check_folder_name(name: &str, file: &Path) -> Result<()> {
    match check_project_name(name) {
        Ok(()) => Ok(()),
        Err(NotAProjectName::TooLong(why)) => {
            bail!("{why}. Set [project] name in the project's {FILE}.")
        }
        Err(NotAProjectName::Characters(_)) => bail!(
            "The project name '{name}' cannot name a folder: use letters, digits, '-' and '_'. \
             Set [project] name in the project's {FILE}."
        ),
        Err(NotAProjectName::HoldsADot(_)) => bail!(
            "The project name '{name}' holds a dot, which a thread's address keeps to end the \
             project's name: <project>.<thread>. Set [project] name in {} to a name without one, \
             such as name = \"{}\".",
            pretty(file),
            name.replace('.', "-")
        ),
    }
}

/// The id of the project holding the folder `dir`; `None` if none holds it.
pub(crate) fn read_id(dir: &Path) -> Result<Option<String>> {
    let p = dir.join(ID);
    match fs::read_to_string(&p) {
        Ok(t) => Ok(Some(t.trim().to_string())),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e).at(&p),
    }
}

/// Makes `link`, in a project's [home](Project::home), a symbolic link to `target`, replacing a
/// link to anything else; refuses a file of its own there.
fn link(link: &Path, target: &Path) -> Result<()> {
    if fs::read_link(link).ok().as_deref() == Some(target) {
        return Ok(());
    }
    let dir = link.parent().unwrap_or(Path::new("."));
    settings_file::check_link(dir, target)?;
    let tmp = dir.join(format!(".{LOCAL}.{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp).at(&tmp)?;
    fs::rename(&tmp, link).at(link)
}

/// Where the checkouts of the project at `dir` meet, holding the link to its private settings:
/// in a linked git worktree, the same directory in the main checkout; else `dir`.
pub fn home(dir: &Path) -> Result<PathBuf> {
    let Ok(repo) = gix::discover(dir) else {
        return Ok(dir.to_path_buf());
    };
    if !matches!(repo.kind(), gix::repository::Kind::LinkedWorkTree) {
        return Ok(dir.to_path_buf());
    }
    let main = repo
        .main_repo()
        .with_context(|| format!("Cannot open the main checkout of {}.", pretty(dir)))?;
    let (Some(tree), Some(root)) = (repo.workdir(), main.workdir()) else {
        return Ok(dir.to_path_buf());
    };
    let tree = fs::canonicalize(tree).at(tree)?;
    let dir = fs::canonicalize(dir).at(dir)?;
    Ok(match dir.strip_prefix(&tree) {
        Ok(rel) => root.join(rel),
        Err(_) => dir,
    })
}

/// Mints an id into the `ai.toml` at `p`.
fn mint(p: &Path) -> Result<Project> {
    let text = read_or_empty(p)?;
    let mut doc: DocumentMut = text.parse().map_err(|e| anyhow!("{}: {e}", pretty(p)))?;
    let table = doc.entry("project").or_insert(toml_edit::table());
    table["id"] = toml_edit::value(PREFIX.create_type_id::<V7>().to_string());
    file::replace(p, doc.to_string().as_bytes())?;
    Project::at(p)?.context("ai init wrote no project id.")
}

/// What a project keeps out of git: the link to its private settings, and [`PRIVATE`].
const UNTRACKED: [&str; 2] = [LOCAL, PRIVATE];

/// Adds each of [`UNTRACKED`] to the `.gitignore` in `dir` as `/<name>`, unless a line there
/// already names it, with or without its slashes. A project whose git tracks files in [`PRIVATE`]
/// keeps them there on purpose: that folder is left as it is, and the user told.
fn ignore_untracked(dir: &Path) -> Result<()> {
    let p = dir.join(".gitignore");
    let mut text = read_or_empty(&p)?;
    let bare = |l: &str| l.trim().trim_matches('/').to_string();
    let have: Vec<String> = text.lines().map(bare).collect();
    let mut missing: Vec<&str> = UNTRACKED
        .into_iter()
        .filter(|n| !have.contains(&bare(n)))
        .collect();
    if missing.contains(&PRIVATE) && tracks(dir, PRIVATE)? {
        missing.retain(|n| n != &PRIVATE);
        tell(format!(
            "git tracks files in {}, so ai init does not add /{PRIVATE} to .gitignore. What \
             else is put there shows in git status, except in {TMP}, which ignores its own.",
            pretty(&dir.join(PRIVATE))
        ));
    }
    if missing.is_empty() {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for n in missing {
        text.push('/');
        text.push_str(n);
        text.push('\n');
    }
    file::replace(&p, text.as_bytes())
}

/// Whether the git repository `dir` is in, if any, tracks a file in the folder `name` of `dir`, or
/// that folder as a submodule.
fn tracks(dir: &Path, name: &str) -> Result<bool> {
    let Ok(repo) = gix::discover(dir) else {
        return Ok(false);
    };
    let Some(tree) = repo.workdir() else {
        return Ok(false);
    };
    let tree = fs::canonicalize(tree).at(tree)?;
    let Ok(at) = fs::canonicalize(dir)
        .at(dir)?
        .strip_prefix(&tree)
        .map(|d| d.join(name))
    else {
        return Ok(false);
    };
    let at = gix::path::into_bstr(at);
    let index = repo
        .index_or_empty()
        .with_context(|| format!("Cannot read the git index of {}.", pretty(&tree)))?;
    Ok(index
        .entry_closest_to_directory_or_directory(at.trim_end_with(|c| c == '/').as_bstr())
        .is_some())
}

/// The file at `p`, or nothing when there is none.
fn read_or_empty(p: &Path) -> Result<String> {
    match fs::read_to_string(p) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).at(p),
    }
}

/// `id` if it is a project's: a TypeID of type `project`.
fn check_id(id: &str) -> Result<()> {
    let t = MagicTypeId::from_str(id).map_err(|e| anyhow!("'{id}' is not a TypeID: {e}."))?;
    if t.prefix().as_str() != PREFIX {
        bail!("'{id}' is not a project's id, which starts with '{PREFIX}_'.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::testing::waiting_for;

    /// A home of its own, and the directory `work` beside it, holding no `ai.toml`.
    fn sandbox() -> (tempfile::TempDir, Homes, PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let homes = Homes::at(&tmp.path().join("home"));
        let work = tmp.path().join("work");
        fs::create_dir(&work).unwrap();
        (tmp, homes, work)
    }

    /// Another process claims the project's folder after this one has looked for it and before
    /// this one looks whether the name is free: the folder found there is the project's own.
    #[test]
    fn a_folder_claimed_for_the_project_since_the_look_for_it_is_its_own() {
        let (_tmp, homes, work) = sandbox();
        let project = Project::init_in(&work, &homes).unwrap();
        assert_eq!(
            project.named(&homes).unwrap(),
            homes.repo.join("projects/work")
        );
    }

    /// Another init mints the project's id and claims its folder after this one has read an
    /// `ai.toml` without an id and before this one looks whether the name is free: the folder found
    /// there is the project's own.
    #[test]
    fn a_folder_claimed_by_an_init_since_the_look_for_an_id_is_the_projects_own() {
        let (_tmp, homes, work) = sandbox();
        let t = table(&work.join(FILE)).unwrap();
        Project::init_in(&work, &homes).unwrap();
        assert_eq!(
            unminted(&work, t, &homes).unwrap(),
            homes.repo.join("projects/work")
        );
    }

    /// Two inits at once in a new project: each waits its turn with no id minted, so the second
    /// finds the first's. The lock an init claims the folder under is held until both wait for it.
    #[test]
    fn inits_at_once_in_a_new_project_give_it_one_id() {
        let (_tmp, homes, work) = sandbox();
        repo::ensure(&homes.repo).unwrap();
        let commits = repo::git_dir(&homes.repo).join("ai-commit.lock");
        let turn = repo::lock(&homes.repo).unwrap();
        let (minted, made) = std::thread::scope(|s| {
            let init = || Project::init_in(&work, &homes);
            let inits = [s.spawn(init), s.spawn(init)];
            waiting_for(&commits, 2);
            let minted = work.join(FILE).exists();
            drop(turn);
            (minted, inits.map(|i| i.join().unwrap()))
        });
        assert!(!minted, "an init minted an id before its turn");
        let [one, two] = made.map(|p| p.unwrap().id);
        assert_eq!(one, two);
        let held = read_id(&homes.repo.join("projects/work")).unwrap();
        assert_eq!(held, Some(one));
    }
}
