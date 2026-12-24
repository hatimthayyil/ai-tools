use std::{
    fs,
    path::{Path, PathBuf},
    process::Output,
};

use ai_tools::{project::Project, settings::Settings, settings_file::Homes, summariser};
use common::{ok, stderr};
use tempfile::TempDir;

mod common;

/// A home and a directory `work` beside it, in a temporary directory.
struct Sandbox {
    _tmp: TempDir,
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for d in ["home/.ai", "work"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let s = Sandbox { _tmp: tmp, root };
        s.git_init(&s.work());
        s
    }

    /// Makes `dir` the top directory of a git checkout, where `ai init` makes a project.
    fn git_init(&self, dir: &Path) {
        let r = common::isolated("git", &self.root)
            .current_dir(dir)
            .args(["init", "-q"])
            .output()
            .unwrap();
        ok(&r);
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn user(&self) -> PathBuf {
        self.root.join("home/.ai")
    }

    /// The user's homes, which `ai` finds from this sandbox's `HOME`.
    fn homes(&self) -> Homes {
        Homes::at(&self.root.join("home"))
    }

    /// `ai args` run in `dir`, with this home.
    fn ai(&self, dir: &Path, args: &[&str]) -> Output {
        common::ai(&self.root)
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap()
    }
}

/// The project's id in the line `ai init` printed for its project step.
fn id(out: &str) -> String {
    let line = out.lines().find(|l| l.starts_with("Project: ")).unwrap();
    let word = line.split(' ').find(|w| w.starts_with("project_")).unwrap();
    word.trim_end_matches([',', '.']).to_string()
}

fn fails(o: &Output) -> String {
    assert!(
        !o.status.success(),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    stderr(o)
}

#[test]
fn init_mints_an_id_once() {
    let s = Sandbox::new();
    let out = ok(&s.ai(&s.work(), &["init"]));
    let id = id(&out);
    assert!(
        id.starts_with("project_") && id.len() == "project_".len() + 26,
        "{id}"
    );
    assert!(
        out.contains(&format!(
            "\nProject: made {} the project work, {id}.\n",
            s.work().display()
        )),
        "{out}"
    );
    let toml = s.work().join("ai.toml");
    let written = fs::read_to_string(&toml).unwrap();
    assert_eq!(written, format!("[project]\nid = \"{id}\"\n"));
    let again = ok(&s.ai(&s.work(), &["init"]));
    assert!(
        again.contains(&format!(
            "\nProject: work, {id}, at {}.\n",
            s.work().display()
        )),
        "{again}"
    );
    assert_eq!(fs::read_to_string(&toml).unwrap(), written, "unchanged");
}

/// The project step makes a project only of the top directory of a git checkout, or of one
/// holding an `ai.toml`, and never of the user's home or a directory of ai's own; elsewhere it
/// is skipped, saying why, and the memory is set up all the same.
#[test]
fn init_makes_a_project_only_where_one_can_be() {
    let s = Sandbox::new();
    let home = s.root.join("home");
    let line = |dir: &Path| {
        let out = ok(&s.ai(dir, &["init"]));
        out.lines()
            .find(|l| l.starts_with("Project: "))
            .unwrap()
            .to_string()
    };
    s.git_init(&home);
    assert_eq!(
        line(&home),
        "Project: skipped, as this is your home directory."
    );
    assert!(s.homes().repo.join("memory").is_dir());
    assert_eq!(
        line(&s.user()),
        "Project: skipped, as ~/.ai holds ai's own files."
    );
    assert_eq!(
        line(&s.homes().repo),
        "Project: skipped, as ~/ai holds ai's own files."
    );
    let plain = s.root.join("plain");
    fs::create_dir(&plain).unwrap();
    assert_eq!(
        line(&plain),
        format!(
            "Project: skipped, as {} is not the top directory of a git checkout and holds no \
             ai.toml. To make it a project, run git init or create an empty ai.toml in it, then \
             ai init again.",
            plain.display()
        )
    );
    fs::write(plain.join("ai.toml"), "").unwrap();
    assert!(line(&plain).starts_with("Project: made "));

    let below = s.work().join("src");
    fs::create_dir(&below).unwrap();
    assert!(line(&s.work()).starts_with("Project: made "));
    assert_eq!(
        line(&below),
        format!(
            "Project: skipped, as {} is in the project work, at {}.",
            below.display(),
            s.work().display()
        )
    );
    assert!(!below.join("ai.toml").exists());
    assert!(!home.join("ai.toml").exists());
}

#[test]
fn init_ignores_the_link_and_the_private_folder_once() {
    let s = Sandbox::new();
    let ignore = s.work().join(".gitignore");
    ok(&s.ai(&s.work(), &["init"]));
    assert_eq!(
        fs::read_to_string(&ignore).unwrap(),
        "/ai.local.toml\n/.ai/\n"
    );
    ok(&s.ai(&s.work(), &["init"]));
    assert_eq!(
        fs::read_to_string(&ignore).unwrap(),
        "/ai.local.toml\n/.ai/\n"
    );

    for (before, after) in [
        ("/target", "/target\n/ai.local.toml\n/.ai/\n"),
        ("/target\n", "/target\n/ai.local.toml\n/.ai/\n"),
        ("ai.local.toml\n.ai\n", "ai.local.toml\n.ai\n"),
        (
            "/ai.local.toml/\n/.ai/local/\n",
            "/ai.local.toml/\n/.ai/local/\n/.ai/\n",
        ),
        ("/.ai/\n", "/.ai/\n/ai.local.toml\n"),
    ] {
        fs::write(&ignore, before).unwrap();
        ok(&s.ai(&s.work(), &["init"]));
        assert_eq!(fs::read_to_string(&ignore).unwrap(), after, "{before:?}");
    }
}

/// A project whose git tracks a file in `.ai` keeps the folder in git's sight, and `ai init` says
/// so.
#[test]
fn init_does_not_ignore_an_ai_folder_git_tracks_files_in() {
    let s = Sandbox::new();
    let ai = s.work().join(".ai");
    fs::create_dir(&ai).unwrap();
    fs::write(ai.join("rules.md"), "Be brief.").unwrap();
    let added = common::isolated("git", &s.root)
        .current_dir(s.work())
        .args(["add", ".ai/rules.md"])
        .output()
        .unwrap();
    ok(&added);
    let o = s.ai(&s.work(), &["init"]);
    ok(&o);
    assert_eq!(
        stderr(&o),
        format!(
            "git tracks files in {}/, so ai init does not add /.ai/ to .gitignore. What else is \
             put there shows in git status, except in .ai/tmp, which ignores its own.\n",
            ai.display()
        )
    );
    assert_eq!(
        fs::read_to_string(s.work().join(".gitignore")).unwrap(),
        "/ai.local.toml\n"
    );
}

#[test]
fn init_links_the_private_settings_once() {
    let s = Sandbox::new();
    let link = s.work().join("ai.local.toml");
    let private = s.homes().repo.join("projects/work/ai.toml");
    ok(&s.ai(&s.work(), &["init"]));
    assert_eq!(fs::read_link(&link).unwrap(), private);
    assert_eq!(fs::read_to_string(&private).unwrap(), "");
    assert!(
        s.homes().repo.join(".git").is_dir(),
        "~/ai becomes a repository"
    );

    fs::write(&link, "[summariser]\nmodel = \"opus\"\n").unwrap();
    ok(&s.ai(&s.work(), &["init"]));
    assert_eq!(
        fs::read_to_string(&private).unwrap(),
        "[summariser]\nmodel = \"opus\"\n",
        "the link writes through, and init keeps what is there"
    );
    assert_eq!(fs::read_link(&link).unwrap(), private);
}

#[test]
fn init_refuses_a_local_file_of_its_own() {
    let s = Sandbox::new();
    let link = s.work().join("ai.local.toml");
    fs::write(&link, "[summariser]\nmodel = \"opus\"\n").unwrap();
    assert_eq!(
        fails(&s.ai(&s.work(), &["init"])),
        format!(
            "{} is a file of its own. Move it to ~/ai/projects/work/ai.toml, then run `ai init` to link it.\n",
            link.display(),
        )
    );
    assert!(!s.work().join("ai.toml").exists(), "nothing is written");
    assert!(!s.homes().repo.join("projects").exists());
}

/// A process killed while it writes the id into the project's folder of `~/ai`, here by a limit of
/// 0 bytes on the files it writes, leaves no folder held by half an id, which no project could take:
/// the next command claims the folder.
#[test]
fn a_claim_killed_writing_the_id_leaves_a_folder_the_next_one_claims() {
    let s = Sandbox::new();
    let id = Project::init_in(&s.work(), &s.homes()).unwrap().id;
    let folder = s.homes().repo.join("projects/work");
    fs::remove_dir_all(&folder).unwrap();
    let mut new = common::ai(&s.root);
    common::killed_writing(new.current_dir(s.work()).args(["thread", "new", "one"]));
    assert!(folder.is_dir(), "killed in the claim");

    ok(&s.ai(&s.work(), &["thread", "new", "one"]));
    assert_eq!(
        fs::read_to_string(folder.join("id")).unwrap(),
        format!("{id}\n")
    );
    common::committed(&s.homes().repo);
    common::ended(&s.root);
}

#[test]
fn init_keeps_what_the_file_already_says() {
    let s = Sandbox::new();
    let toml = s.work().join("ai.toml");
    let before =
        "# settings\n[summariser]\nmodel = \"haiku\"   # cheap\n\n[project]\nname = \"widget\"\n";
    fs::write(&toml, before).unwrap();
    let id = id(&ok(&s.ai(&s.work(), &["init"])));
    assert_eq!(
        fs::read_to_string(&toml).unwrap(),
        format!("{before}id = \"{}\"\n", id)
    );
    let p = Project::find(&s.homes(), &s.work()).unwrap().unwrap();
    assert_eq!(
        (p.name.as_str(), p.dir.as_path()),
        ("widget", s.work().as_path())
    );
}

#[test]
fn a_project_is_found_from_below_and_named_by_its_directory() {
    let s = Sandbox::new();
    let id = Project::init_in(&s.work(), &s.homes()).unwrap().id;
    let deep = s.work().join("a/b");
    fs::create_dir_all(&deep).unwrap();
    let p = Project::find(&s.homes(), &deep).unwrap().unwrap();
    assert_eq!(
        (p.id.as_str(), p.name.as_str(), p.dir.as_path()),
        (id.as_str(), "work", s.work().as_path())
    );
    fs::write(
        s.work().join("a/ai.toml"),
        "[summariser]\nmodel = \"haiku\"\n",
    )
    .unwrap();
    assert_eq!(
        Project::find(&s.homes(), &deep).unwrap(),
        None,
        "the nearest file has no id"
    );
}

/// A project's name holds no dot, since a thread's address ends the project's name at its first:
/// a directory named with one needs `[project] name`, which can't hold one either. Nothing is
/// written until the name is good.
#[test]
fn a_project_name_with_a_dot_is_refused_until_project_name_sets_another() {
    let s = Sandbox::new();
    let dir = s.root.join("my.app");
    fs::create_dir(&dir).unwrap();
    s.git_init(&dir);
    let toml = dir.join("ai.toml");
    let refused = |name: &str, new: &str| {
        format!(
            "The project name '{name}' holds a dot, which a thread's address keeps to end the \
             project's name: <project>.<thread>. Set [project] name in {} to a name without \
             one, such as name = \"{new}\".\n",
            toml.display()
        )
    };
    assert_eq!(fails(&s.ai(&dir, &["init"])), refused("my.app", "my-app"));
    assert!(!toml.exists(), "nothing is written");
    assert!(!s.homes().repo.join("projects").exists());

    fs::write(&toml, "[project]\nname = \"v1.2\"\n").unwrap();
    assert_eq!(fails(&s.ai(&dir, &["init"])), refused("v1.2", "v1-2"));
    assert_eq!(
        fs::read_to_string(&toml).unwrap(),
        "[project]\nname = \"v1.2\"\n"
    );

    fs::write(&toml, "[project]\nname = \"my-app\"\n").unwrap();
    ok(&s.ai(&dir, &["init"]));
    assert!(s.homes().repo.join("projects/my-app/id").is_file());
}

/// A bad `[project]` key or value is told at its line, with the key's path.
#[test]
fn a_bad_project_setting_is_shown_at_its_line() {
    let s = Sandbox::new();
    let toml = s.work().join("ai.toml");
    for (text, says) in [
        (
            "id = \"thread_01h455vb4pex5vsknk084sn02q\"",
            "project.id: 'thread_01h455vb4pex5vsknk084sn02q' is not a project's id, which starts \
             with 'project_'.",
        ),
        (
            "id = \"project_nope\"",
            "project.id: 'project_nope' is not a TypeID: ",
        ),
        (
            "id = 3",
            "project.id: invalid type: integer `3`, expected a string",
        ),
        (
            "name = [\"w\"]",
            "project.name: invalid type: sequence, expected a string",
        ),
        (
            "slug = \"w\"",
            "project.slug: unknown field `slug`, expected `id` or `name`",
        ),
    ] {
        fs::write(&toml, format!("[memory]\n\n[project]\n{text}\n")).unwrap();
        let err = ai_tools::error::line(&Project::find(&s.homes(), &s.work()).unwrap_err());
        assert!(
            err.starts_with(&format!("{}:4: {says}", toml.display())),
            "{err}"
        );
    }
    fs::write(&toml, "project = 3\n").unwrap();
    assert_eq!(
        ai_tools::error::line(&Project::find(&s.homes(), &s.work()).unwrap_err()),
        format!(
            "{}:1: project: invalid type: integer `3`, expected a table",
            toml.display()
        )
    );
}

#[test]
fn the_users_own_file_is_never_a_project_file() {
    let s = Sandbox::new();
    let user = s.user().join("ai.toml");
    fs::write(&user, "[summariser]\nmodel = \"opus\"\n").unwrap();
    let below = s.user().join("chat");
    fs::create_dir_all(&below).unwrap();
    let settings = Settings::load(Some(&user), Some(&s.homes()), &below);
    assert_eq!(summariser::Config::read(&settings).unwrap().model(), "opus");
    assert_eq!(
        fails(&s.ai(&below, &["thread", "list"])),
        "Not in a project: no ai.toml here or above. Run `ai init` in the project's top \
         directory.\n"
    );
    assert!(
        ok(&s.ai(&s.user(), &["init"]))
            .contains("\nProject: skipped, as ~/.ai holds ai's own files.\n")
    );
    assert_eq!(
        Project::init_in(&s.user(), &s.homes())
            .unwrap_err()
            .to_string(),
        format!(
            "{} holds your own settings; a project's ai.toml sits in its top directory.",
            ai_tools::file::pretty(&user)
        )
    );
    fs::write(
        &user,
        "[summariser]\nmodel = \"opus\"\n\n[project]\nname = \"me\"\n",
    )
    .unwrap();
    let err = summariser::Config::read(&Settings::load(Some(&user), Some(&s.homes()), &s.work()))
        .unwrap_err();
    assert_eq!(
        ai_tools::error::line(&err),
        format!(
            "{}:4: [project] belongs in a project's ai.toml, not in your own.",
            user.display()
        )
    );
}

#[test]
fn a_store_ai_0_17_kept_is_refused_by_the_commands_that_open_it_alone() {
    let s = Sandbox::new();
    let id = "project_01h455vb4pex5vsknk084sn02q";
    fs::write(
        s.work().join("ai.toml"),
        format!("[project]\nid = \"{id}\"\n"),
    )
    .unwrap();
    let old = s.work().join(".ai/local");
    fs::create_dir_all(old.join("agents")).unwrap();
    fs::write(old.join("agents/format"), "4\n").unwrap();
    fs::write(old.join("ai.toml"), "[memory.view]\nlines = 9\n").unwrap();

    for args in [&["thread", "list"][..], &["init"]] {
        let e = fails(&s.ai(&s.work(), args));
        assert!(
            e.contains("where ai 0.17 kept them") && e.contains("ai convert"),
            "{args:?}: {e}"
        );
    }
    // The init set up the memory before its project step refused.
    let view = s.ai(&s.work(), &["memory", "view"]);
    ok(&view);
    let warned = String::from_utf8(view.stderr).unwrap();
    assert_eq!(
        warned
            .matches("are not read until they are converted")
            .count(),
        1,
        "{warned}"
    );
    assert!(
        !s.homes().repo.join("projects").exists(),
        "nothing claimed the project"
    );
}

/// Two folders of `~/ai/projects` holding one project's id split its threads and settings
/// between them. Which of them the project would take depends on the order the directory lists
/// them in, so it takes neither and names both.
#[test]
fn a_project_whose_id_two_folders_hold_is_refused() {
    let s = Sandbox::new();
    ok(&s.ai(&s.work(), &["init"]));
    let projects = s.homes().repo.join("projects");
    fs::create_dir_all(projects.join("copy")).unwrap();
    fs::copy(projects.join("work/id"), projects.join("copy/id")).unwrap();
    let p = Project::find(&s.homes(), &s.work()).unwrap().unwrap();
    let e = format!("{:#}", p.held(&s.homes()).unwrap_err());
    assert!(
        e.contains(&format!("({}, at ", p.id)) && e.contains("copy") && e.contains("work"),
        "{e}"
    );
    let out = fails(&s.ai(&s.work(), &["thread", "list"]));
    assert!(out.contains(&p.id) && out.contains("copy"), "{out}");
}
