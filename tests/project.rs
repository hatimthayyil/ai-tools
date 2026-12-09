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
        Sandbox { _tmp: tmp, root }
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
    let id = ok(&s.ai(&s.work(), &["init"]));
    let id = id.trim_end();
    assert!(
        id.starts_with("project_") && id.len() == "project_".len() + 26,
        "{id}"
    );
    let toml = s.work().join("ai.toml");
    let written = fs::read_to_string(&toml).unwrap();
    assert_eq!(written, format!("[project]\nid = \"{id}\"\n"));
    assert_eq!(ok(&s.ai(&s.work(), &["init"])).trim_end(), id);
    assert_eq!(fs::read_to_string(&toml).unwrap(), written, "unchanged");
}

#[test]
fn init_ignores_the_link_once() {
    let s = Sandbox::new();
    let ignore = s.work().join(".gitignore");
    ok(&s.ai(&s.work(), &["init"]));
    assert_eq!(
        fs::read_to_string(&ignore).unwrap(),
        "/ai.local.toml\n/.ai/local/\n"
    );
    ok(&s.ai(&s.work(), &["init"]));
    assert_eq!(
        fs::read_to_string(&ignore).unwrap(),
        "/ai.local.toml\n/.ai/local/\n"
    );

    for (before, after) in [
        ("/target", "/target\n/ai.local.toml\n/.ai/local/\n"),
        ("/target\n", "/target\n/ai.local.toml\n/.ai/local/\n"),
        ("ai.local.toml\n.ai/local\n", "ai.local.toml\n.ai/local\n"),
        (
            "/ai.local.toml/\n/.ai/local/\n",
            "/ai.local.toml/\n/.ai/local/\n",
        ),
        ("/.ai/\n", "/.ai/\n/ai.local.toml\n/.ai/local/\n"),
    ] {
        fs::write(&ignore, before).unwrap();
        ok(&s.ai(&s.work(), &["init"]));
        assert_eq!(fs::read_to_string(&ignore).unwrap(), after, "{before:?}");
    }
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
    assert!(!s.homes().repo.exists());
}

#[test]
fn init_keeps_what_the_file_already_says() {
    let s = Sandbox::new();
    let toml = s.work().join("ai.toml");
    let before =
        "# settings\n[summariser]\nmodel = \"haiku\"   # cheap\n\n[project]\nname = \"widget\"\n";
    fs::write(&toml, before).unwrap();
    let id = ok(&s.ai(&s.work(), &["init"]));
    assert_eq!(
        fs::read_to_string(&toml).unwrap(),
        format!("{before}id = \"{}\"\n", id.trim_end())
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
    assert!(!s.homes().repo.exists());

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
    assert_eq!(
        fails(&s.ai(&s.user(), &["init"])),
        "~/.ai/ai.toml holds your own settings; a project's ai.toml sits in its top directory.\n"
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
    ok(&s.ai(&s.work(), &["memory", "init"]));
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
