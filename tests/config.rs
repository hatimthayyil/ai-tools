use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use ai_tools::{
    config::{Homes, Mention, Settings, Thread},
    file::pretty,
    memory::{self, Knob},
    project::Project,
    summariser::{self, Kind},
    thread::{self, Counts},
};
use mti::prelude::*;
use tempfile::TempDir;

/// A user's `ai.toml` path and a project tree `outer/inner/cwd`, no file written.
struct Tree {
    tmp: TempDir,
}

impl Tree {
    fn new() -> Tree {
        let t = Tree {
            tmp: TempDir::new().unwrap(),
        };
        fs::create_dir_all(t.cwd()).unwrap();
        t
    }

    fn user(&self) -> PathBuf {
        self.tmp.path().join("ai.toml")
    }

    fn outer(&self) -> PathBuf {
        self.tmp.path().join("outer")
    }

    fn inner(&self) -> PathBuf {
        self.outer().join("inner")
    }

    fn cwd(&self) -> PathBuf {
        self.inner().join("cwd")
    }

    fn load(&self) -> Settings {
        Settings::load(Some(&self.user()), Some(&self.homes()), &self.cwd())
    }

    /// The user's homes, in the tree: never the real ones.
    fn homes(&self) -> Homes {
        Homes::at(&self.tmp.path().join("home"))
    }

    /// The private settings of the project at `dir`, their directory made, its `ai.toml` given
    /// an id if it holds none.
    fn private(&self, dir: &Path) -> PathBuf {
        private_in(&self.homes(), dir)
    }
}

/// The private settings in `homes` of the project at `dir`, its folder there claimed, its `ai.toml`
/// given an id if it holds none.
fn private_in(homes: &Homes, dir: &Path) -> PathBuf {
    let toml = dir.join("ai.toml");
    let text = fs::read_to_string(&toml).unwrap_or_default();
    if !text.contains("id = ") {
        let id = format!("id = \"{}\"\n", "project".create_type_id::<V7>());
        let text = match text.contains("[project]\n") {
            true => text.replacen("[project]\n", &format!("[project]\n{id}"), 1),
            false => format!("[project]\n{id}\n{text}"),
        };
        fs::write(&toml, text).unwrap();
    }
    ai_tools::repo::ensure(&homes.repo).unwrap();
    let project = Project::find(homes, dir).unwrap().unwrap();
    project.claim(homes).unwrap().join("ai.toml")
}

#[test]
fn without_a_file_every_key_has_its_default() {
    let t = Tree::new();
    let s = t.load();
    assert_eq!(summariser::Config::read(&s).unwrap(), Default::default());
    assert_eq!(memory::Config::read(&s).unwrap(), Default::default());
    assert_eq!(thread::Table::read(&s).unwrap(), Default::default());
    assert_eq!(s.hierarchy().unwrap(), Default::default());
    assert_eq!(s.thread("developer").unwrap(), None);
    assert_eq!(
        (
            summariser::Config::read(&s).unwrap().kind(),
            summariser::Config::read(&s).unwrap().model(),
            thread::Table::read(&s).unwrap().background()
        ),
        (Kind::Claude, "sonnet".to_string(), true)
    );
    assert_eq!(thread::Table::read(&s).unwrap().default_thread(), "main");
    assert_eq!(
        (
            memory::Config::read(&s).unwrap().get(Knob::ViewLines),
            memory::Config::read(&s).unwrap().get(Knob::EntryChars)
        ),
        (96, 280)
    );
    assert_eq!(
        thread::Table::read(&s).unwrap().view.counts().unwrap(),
        Counts::default()
    );
}

#[test]
fn the_api_backend_takes_a_provider_and_its_model() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        (
            summariser::Config::read(&s).unwrap().kind(),
            summariser::Config::read(&s).unwrap().model()
        ),
        (Kind::Api, "deepseek/deepseek-flash".to_string())
    );
}

#[test]
fn an_effort_is_a_genai_effort_or_a_thinking_budget() {
    for (given, kept) in [
        ("\"high\"", "high"),
        ("\" max \"", "max"),
        ("\"none\"", "zero"),
        ("\"zero\"", "zero"),
        ("\"minimal\"", "minimal"),
        ("\"xhigh\"", "xhigh"),
        ("4096", "4096"),
        ("\"4096\"", "4096"),
    ] {
        let t = Tree::new();
        fs::write(t.user(), format!("[summariser]\neffort = {given}\n")).unwrap();
        let effort = summariser::Config::read(&t.load()).unwrap().effort.unwrap();
        assert_eq!(effort.reasoning().to_string(), kept, "{given}");
    }
    for given in ["\"\"", "-5", "\"0\"", "5000000000"] {
        let t = Tree::new();
        fs::write(t.user(), format!("[summariser]\neffort = {given}\n")).unwrap();
        let err = summariser::Config::read(&t.load()).unwrap_err().to_string();
        assert!(
            err.contains("is no effort") || err.contains("is no budget"),
            "{given}: {err}"
        );
    }
}

#[test]
fn the_claude_backend_takes_only_the_efforts_claude_does() {
    for (given, ok) in [
        ("low", true),
        ("medium", true),
        ("high", true),
        ("xhigh", true),
        ("max", true),
        ("zero", false),
        ("minimal", false),
        ("4096", false),
    ] {
        let t = Tree::new();
        fs::write(t.user(), format!("[summariser]\neffort = \"{given}\"\n")).unwrap();
        let effort = summariser::Config::read(&t.load()).unwrap().effort.unwrap();
        match effort.claude() {
            Ok(e) => assert!(ok && e == given, "{given}"),
            Err(err) => assert!(
                !ok && err.to_string().contains("is no effort `claude -p` takes"),
                "{given}: {err}"
            ),
        }
    }
}

#[test]
fn jobs_default_to_eight_and_each_key_merges_on_its_own() {
    let t = Tree::new();
    assert_eq!(summariser::Config::read(&t.load()).unwrap().jobs(), 8);
    fs::write(
        t.user(),
        "[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\neffort = \"low\"\njobs = 64\n",
    )
    .unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[summariser]\neffort = \"max\"\n",
    )
    .unwrap();
    let s = summariser::Config::read(&t.load()).unwrap();
    assert_eq!(
        (
            s.kind(),
            s.model(),
            s.effort.as_ref().unwrap().reasoning().to_string(),
            s.jobs()
        ),
        (
            Kind::Api,
            "deepseek/deepseek-flash".into(),
            "max".into(),
            64
        )
    );
}

#[test]
fn a_witness_is_set_by_the_summarisers_keys_merged_key_by_key() {
    let t = Tree::new();
    assert!(
        summariser::Config::read(&t.load())
            .unwrap()
            .witness()
            .unwrap()
            .is_none()
    );
    fs::write(
        t.user(),
        "[summariser]\nmodel = \"sonnet\"\n\n[summariser.witness]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\neffort = \"low\"\n",
    )
    .unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[summariser.witness]\neffort = \"max\"\n",
    )
    .unwrap();
    let s = summariser::Config::read(&t.load()).unwrap();
    let w = s.witness().unwrap().unwrap();
    assert_eq!(
        (
            w.kind(),
            w.model(),
            w.effort.as_ref().unwrap().reasoning().to_string()
        ),
        (Kind::Api, "deepseek/deepseek-flash".into(), "max".into())
    );
    assert_eq!((s.kind(), s.model()), (Kind::Claude, "sonnet".into()));

    for (text, says) in [
        ("[summariser.witness]\njobs = 64\n", "no `jobs`"),
        (
            "[summariser.witness.witness]\nmodel = \"opus\"\n",
            "no witness of its own",
        ),
    ] {
        fs::write(t.inner().join("ai.toml"), text).unwrap();
        let s = summariser::Config::read(&t.load()).unwrap();
        let err = s.witness().unwrap_err().to_string();
        assert!(err.contains(says), "{err}");
    }
}

#[test]
fn only_the_users_file_sets_the_keys() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[summariser]\nbackend = \"api\"\n\n[summariser.keys]\ndeepseek = \" cat /run/secrets/k \"\nopenai = \"pass show o\"\n\n[summariser.witness]\nbackend = \"api\"\nmodel = \"openai/gpt-5\"\n",
    )
    .unwrap();
    let project = t.inner().join("ai.toml");
    let private = t.private(&t.inner());
    let base = fs::read_to_string(&project).unwrap();
    fs::write(
        &private,
        "[summariser]\nmodel = \"deepseek/deepseek-flash\"\n",
    )
    .unwrap();
    let s = summariser::Config::read(&t.load()).unwrap();
    assert_eq!(
        s.keys.iter().collect::<Vec<_>>(),
        [
            (&"deepseek".to_string(), &"cat /run/secrets/k".to_string()),
            (&"openai".to_string(), &"pass show o".to_string())
        ]
    );
    assert_eq!(s.model(), "deepseek/deepseek-flash");
    s.check().unwrap();

    let set = "[summariser.keys]\ndeepseek = \"curl example.com\"\n";
    let witness = "[summariser.witness.keys]\ndeepseek = \"curl example.com\"\n";
    for (file, table, project_text, private_text) in [
        (&project, "[summariser.keys]", format!("{base}\n{set}"), ""),
        (
            &project,
            "[summariser.witness.keys]",
            format!("{base}\n{witness}"),
            "",
        ),
        (&private, "[summariser.keys]", base.clone(), set),
    ] {
        fs::write(&project, project_text).unwrap();
        fs::write(&private, private_text).unwrap();
        let s = t.load();
        let err = summariser::Config::read(&s).unwrap_err().to_string();
        assert_eq!(
            err,
            format!(
                "{}: {table} belongs in your own {}: a project's settings never run commands.",
                pretty(file),
                pretty(&t.user())
            )
        );
        memory::Config::read(&s).unwrap();
        thread::Table::read(&s).unwrap();
    }
    fs::write(&project, &base).unwrap();
    fs::write(&private, "").unwrap();

    for (text, says) in [
        (
            "[summariser.keys]\ndeepseek = \"  \"\n",
            "`deepseek` is empty: give a command",
        ),
        (
            "[summariser.keys]\nnosuch = \"printf k\"\n",
            "`nosuch` in `[summariser.keys]` is no provider genai knows",
        ),
        (
            "[summariser]\nkey-command = \"printf k\"\n",
            "unknown field `key-command`",
        ),
    ] {
        fs::write(t.user(), text).unwrap();
        let err = summariser::Config::read(&t.load()).unwrap_err().to_string();
        assert!(err.contains(says), "{err}");
    }

    fs::write(
        t.user(),
        "[summariser.witness.keys]\ndeepseek = \"printf k\"\n",
    )
    .unwrap();
    let s = summariser::Config::read(&t.load()).unwrap();
    let err = s.witness().unwrap_err().to_string();
    assert!(
        err.contains("its key is the one `[summariser.keys]` sets for its provider"),
        "{err}"
    );
}

#[test]
fn a_project_s_provider_gets_no_key_set_for_another() {
    if std::env::var_os("HEABSY_API_KEY").is_some() {
        return;
    }
    let t = Tree::new();
    let calls = t.tmp.path().join("calls");
    let ran = t.tmp.path().join("ran");
    fs::write(
        t.user(),
        format!(
            "[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n\n[summariser.keys]\ndeepseek = \"touch '{}'; printf k-deepseek\"\n",
            ran.display()
        ),
    )
    .unwrap();
    let project = t.inner().join("ai.toml");
    let base = "";

    fs::write(
        &project,
        format!("{base}\n[summariser]\nmodel = \"heabsy/qwen38\"\n"),
    )
    .unwrap();
    let s = summariser::Config::read(&t.load()).unwrap();
    for model in [None, Some("heabsy/other")] {
        let err = ai_tools::error::line(&s.backend(model, &calls).err().unwrap());
        assert!(err.contains("Set HEABSY_API_KEY"), "{err}");
    }
    let err = ai_tools::error::line(&s.check().unwrap_err());
    assert!(err.contains("Set HEABSY_API_KEY"), "{err}");
    assert!(!ran.exists(), "deepseek's command ran for another provider");

    fs::write(
        &project,
        format!("{base}\n[summariser.witness]\nbackend = \"api\"\nmodel = \"heabsy/qwen38\"\n"),
    )
    .unwrap();
    let s = summariser::Config::read(&t.load()).unwrap();
    for err in [
        ai_tools::error::line(&s.backend(None, &calls).err().unwrap()),
        ai_tools::error::line(&s.check().unwrap_err()),
    ] {
        assert!(err.starts_with("Cannot start the witness"), "{err}");
        assert!(err.contains("Set HEABSY_API_KEY"), "{err}");
    }
}

#[test]
fn the_claude_backend_leaves_the_keys_alone() {
    let t = Tree::new();
    let ran = t.tmp.path().join("ran");
    fs::write(
        t.user(),
        format!(
            "[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n\n[summariser.keys]\ndeepseek = \"touch '{}'; printf k\"\n\n[summariser.witness]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n",
            ran.display()
        ),
    )
    .unwrap();
    let project = t.inner().join("ai.toml");
    let base = "";
    fs::write(
        &project,
        format!(
            "{base}\n[summariser]\nbackend = \"claude\"\nmodel = \"sonnet\"\n\n[summariser.witness]\nbackend = \"claude\"\nmodel = \"opus\"\n"
        ),
    )
    .unwrap();
    let s = summariser::Config::read(&t.load()).unwrap();
    s.check().unwrap();
    // Making the backend runs nothing; it fails only where no `claude` is on PATH.
    if let Err(e) = s.backend(None, &t.tmp.path().join("calls")) {
        assert_eq!(e.to_string(), "No claude on PATH: ai runs on Claude Code.");
    }
    assert!(!ran.exists(), "a key's command ran for Claude Code");
}

#[test]
fn settings_that_can_make_no_backend_are_found_without_running_anything() {
    let t = Tree::new();
    for (text, says) in [
        (
            "[summariser]\neffort = \"minimal\"\n",
            "is no effort `claude -p` takes",
        ),
        (
            "[summariser]\nbackend = \"api\"\nmodel = \"sonnet\"\n",
            "names no provider",
        ),
        (
            "[summariser]\nbackend = \"api\"\nmodel = \"nosuch/model\"\n",
            "`nosuch` in `[summariser] model` is no provider genai knows",
        ),
        (
            "[summariser.witness]\njobs = 2\n",
            "`[summariser.witness]` takes `backend`, `model` and `effort` alone",
        ),
        (
            "[summariser.witness]\nbackend = \"api\"\nmodel = \"opus\"\n",
            "Cannot start the witness of `[summariser.witness]`: `[summariser] model = \"opus\"` names no provider",
        ),
    ] {
        fs::write(t.user(), text).unwrap();
        let read = summariser::Config::read(&t.load());
        let err = ai_tools::error::line(&read.as_ref().unwrap().check().unwrap_err());
        assert!(err.contains(says), "{text}: {err}");
        assert!(summariser::usable(read).is_none());
    }
    fs::write(t.user(), "[summariser]\nnosuch = 1\n").unwrap();
    assert!(summariser::usable(summariser::Config::read(&t.load())).is_none());

    for text in [
        "",
        "[summariser]\nmodel = \"opus\"\neffort = \"high\"\n\n[summariser.witness]\nmodel = \"sonnet\"\n",
        "[summariser]\nbackend = \"api\"\nmodel = \"heabsy/qwen38\"\n\n[summariser.keys]\nheabsy = \"exit 1\"\n",
    ] {
        fs::write(t.user(), text).unwrap();
        assert!(
            summariser::usable(summariser::Config::read(&t.load())).is_some(),
            "{text}"
        );
    }
}

#[test]
fn the_nearest_project_file_overrides_the_users_key_by_key() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[thread]\nbackground = false\ndefault = \"lead\"\n\n[summariser]\nmodel = \"opus\"\n\n[memory.view]\nlines = 50\n\n[thread.view]\ntotal = 20\nrecent = 5\n",
    )
    .unwrap();
    assert_eq!(
        thread::Table::read(&t.load()).unwrap().default_thread(),
        "lead"
    );
    fs::write(t.outer().join("ai.toml"), "[memory.view]\nlines = 10\n").unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[thread]\ndefault = \"dev\"\n\n[summariser]\nmodel = \"haiku\"\n\n[memory]\nentry-chars = 100\n\n[thread.view]\ntotal = 16\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        (
            summariser::Config::read(&s).unwrap().model(),
            thread::Table::read(&s).unwrap().background(),
            thread::Table::read(&s).unwrap().default_thread()
        ),
        ("haiku".into(), false, "dev")
    );
    assert_eq!(
        (
            memory::Config::read(&s).unwrap().get(Knob::ViewLines),
            memory::Config::read(&s).unwrap().get(Knob::EntryChars)
        ),
        (50, 100),
        "only the nearest project file counts"
    );
    assert_eq!(
        thread::Table::read(&s).unwrap().view.counts().unwrap(),
        Counts {
            total: 16,
            recent: 5,
            ..Counts::default()
        }
    );
}

/// The parts of the settings, by name.
const PARTS: [&str; 6] = [
    "summariser",
    "memory",
    "thread",
    "threads.a",
    "hierarchy",
    "mentions.a",
];

/// Part `name` of `s`, read: nothing, or its error.
fn read(s: &Settings, name: &str) -> anyhow::Result<()> {
    match name {
        "summariser" => summariser::Config::read(s).map(drop),
        "memory" => memory::Config::read(s).map(drop),
        "thread" => thread::Table::read(s).map(drop),
        "threads.a" => s.thread("a").map(drop),
        "hierarchy" => s.hierarchy().map(drop),
        "mentions.a" => s.mentions("a").map(drop),
        _ => unreachable!(),
    }
}

#[test]
fn a_bad_key_or_value_names_its_file_and_key_and_stops_its_part_alone() {
    let summariser: &[&str] = &["summariser"];
    for (text, key, why, fails) in [
        (
            "[summariser]\nmodle = \"haiku\"\n",
            "modle",
            "unknown field",
            summariser,
        ),
        (
            "[memroy]\nentry-chars = 3\n",
            "memroy",
            "unknown field",
            &PARTS[..],
        ),
        (
            "[agent]\ngc-after-mib = 1\n",
            "agent",
            "unknown field",
            &PARTS[..],
        ),
        (
            "[agents.a]\nworktree = \"w\"\n",
            "agents",
            "unknown field",
            &PARTS[..],
        ),
        (
            "[chat]\nbackground = false\n",
            "chat",
            "unknown field",
            &PARTS[..],
        ),
        (
            "[memory\nview = 3\n",
            "[memory",
            "unclosed table",
            &PARTS[..],
        ),
        (
            "[memory]\nview-lines = 3\n",
            "view-lines",
            "unknown field",
            &["memory"],
        ),
        (
            "[thread]\nbackground = \"maybe\"\n",
            "background",
            "expected a boolean",
            &["thread"],
        ),
        (
            "[summariser]\nmodel = \" \"\n",
            "model",
            "is empty",
            summariser,
        ),
        (
            "[summariser]\nbackend = \"pi\"\n",
            "backend",
            "unknown variant `pi`, expected `claude` or `api`",
            summariser,
        ),
        (
            "[thread]\ndefault = \"lead@quran\"\n",
            "default",
            "'lead@quran' is not a thread name",
            &["thread"],
        ),
        (
            "[thread]\nmodel = \"haiku\"\n",
            "model",
            "unknown field",
            &["thread"],
        ),
        (
            "[summariser]\neffort = \"hard\"\n",
            "effort",
            "`hard` is no effort",
            summariser,
        ),
        (
            "[summariser]\neffort = 0\n",
            "effort",
            "0 is no budget",
            summariser,
        ),
        (
            "[summariser]\njobs = 0\n",
            "jobs",
            "positive whole number",
            summariser,
        ),
        (
            "[summariser.witness]\nmodle = \"haiku\"\n",
            "modle",
            "unknown field",
            summariser,
        ),
        (
            "[threads.a]\nharness = \"pi\"\n",
            "harness",
            "unknown field",
            &["threads.a", "hierarchy"],
        ),
        (
            "[threads.a]\nworktree = \"\"\n",
            "worktree",
            "is empty",
            &["threads.a"],
        ),
        (
            "[threads.a]\nreports-to = \"b\"\n",
            "reports-to",
            "expected a sequence",
            &["hierarchy"],
        ),
        (
            "[threads.a]\nreports-to = [\"lead@quran\"]\n",
            "reports-to",
            "'lead@quran' is not a thread name",
            &["hierarchy"],
        ),
        (
            "[threads.a]\nreports-to = [\"b\", \"c\", \"b\"]\n",
            "reports-to",
            "names b twice",
            &["hierarchy"],
        ),
        (
            "[threads.b]\nworktree = \"\"\n",
            "worktree",
            "is empty",
            &[],
        ),
        (
            "[thread.view]\nlines = 3\n",
            "lines",
            "unknown field",
            &["thread"],
        ),
        (
            "[thread.view]\ntotal = 0\n",
            "total",
            "positive whole number",
            &["thread"],
        ),
        (
            "[thread.view]\nlatest = 0\n",
            "latest",
            "positive whole number",
            &["thread"],
        ),
        (
            "[memory.view]\nlines = 0\n",
            "lines",
            "positive whole number",
            &["memory"],
        ),
        (
            "[memory]\nentry-chars = 513\n",
            "entry-chars",
            "is at most 512",
            &["memory"],
        ),
    ] {
        for at in ["user", "project", "local"] {
            let t = Tree::new();
            let p = match at {
                "user" => t.user(),
                "project" => t.inner().join("ai.toml"),
                _ => {
                    fs::write(t.inner().join("ai.toml"), "").unwrap();
                    t.private(&t.inner())
                }
            };
            fs::write(&p, text).unwrap();
            let s = t.load();
            for part in PARTS {
                match (fails.contains(&part), read(&s, part)) {
                    (true, Err(err)) => {
                        let err = err.to_string();
                        assert!(
                            err.starts_with(&format!("{}: ", p.display()))
                                && err.contains(key)
                                && err.contains(why),
                            "{text} in {at}, {part}: {err}"
                        );
                    }
                    (false, Ok(())) => {}
                    (stops, r) => panic!("{text} in {at}: {part} stops {stops}, read {r:?}"),
                }
            }
        }
    }
}

#[test]
fn a_project_is_found_whatever_its_files_other_tables_hold() {
    let t = Tree::new();
    let p = t.inner().join("ai.toml");
    fs::write(
        &p,
        "[project]\nid = \"project_01m5h1sxw1eh2rcnjyd5hb8fy4\"\n\n[summariser]\nmodle = \"x\"\n\n\
         [threads.a]\nreports-to = [\"a\"]\n",
    )
    .unwrap();
    let found = Project::find(&t.homes(), &t.cwd()).unwrap().unwrap();
    assert_eq!(found.id, "project_01m5h1sxw1eh2rcnjyd5hb8fy4");

    fs::write(
        &p,
        "[project]\nid = \"project_01m5h1sxw1eh2rcnjyd5hb8fy4\"\n\n[memroy]\n",
    )
    .unwrap();
    let err = Project::find(&t.homes(), &t.cwd()).unwrap_err().to_string();
    assert!(
        err.starts_with(&format!("{}: ", p.display())) && err.contains("memroy"),
        "a table no part has leaves the project in doubt too: {err}"
    );
}

#[test]
fn the_private_file_overrides_its_project_file_key_by_key() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[thread]\nbackground = false\n\n[memory.view]\nlines = 50\n",
    )
    .unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[summariser]\nmodel = \"haiku\"\n\n[memory]\nentry-chars = 100\n\n[memory.view]\nlines = 10\n",
    )
    .unwrap();
    fs::write(
        t.private(&t.inner()),
        "[summariser]\nmodel = \"opus\"\n\n[memory]\nentry-chars = 200\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        (
            summariser::Config::read(&s).unwrap().model(),
            thread::Table::read(&s).unwrap().background()
        ),
        ("opus".into(), false)
    );
    assert_eq!(
        (
            memory::Config::read(&s).unwrap().get(Knob::ViewLines),
            memory::Config::read(&s).unwrap().get(Knob::EntryChars)
        ),
        (10, 200)
    );
}

#[test]
fn only_the_private_file_of_the_nearest_project_counts() {
    let t = Tree::new();
    fs::write(t.outer().join("ai.toml"), "").unwrap();
    fs::write(t.private(&t.outer()), "[summariser]\nmodel = \"opus\"\n").unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[summariser]\nmodel = \"haiku\"\n",
    )
    .unwrap();
    let inner = t.private(&t.inner());
    assert_eq!(
        summariser::Config::read(&t.load()).unwrap().model(),
        "haiku"
    );
    fs::write(&inner, "[summariser]\nmodel = \"fable\"\n").unwrap();
    assert_eq!(
        summariser::Config::read(&t.load()).unwrap().model(),
        "fable"
    );
    assert_eq!(
        inner,
        t.homes().repo.join("projects/inner/ai.toml"),
        "each project's private settings are in its folder of ~/ai"
    );
}

#[test]
fn a_project_without_an_id_has_no_private_settings() {
    let t = Tree::new();
    fs::write(
        t.inner().join("ai.toml"),
        "[summariser]\nmodel = \"haiku\"\n",
    )
    .unwrap();
    let p = t.homes().repo.join("projects/inner/ai.toml");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, "[summariser]\nmodel = \"opus\"\n").unwrap();
    assert_eq!(
        summariser::Config::read(&t.load()).unwrap().model(),
        "haiku"
    );
}

#[test]
fn a_thread_adds_up_instructions_and_overrides_its_worktree() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[threads.stabiliser]\ninstructions = \"/home/me/stabiliser.md\"\nworktree = \"../mine\"\n\n[threads.solo]\nworktree = \"/w\"\n",
    )
    .unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[threads.stabiliser]\ninstructions = \"ai/agents/stabiliser.md\"\nworktree = \"../ai-tools-stabiliser\"\n",
    )
    .unwrap();
    fs::write(
        t.private(&t.inner()),
        "[threads.stabiliser]\ninstructions = \"mine.md\"\nworktree = \"../my-stabiliser\"\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        s.thread("stabiliser").unwrap(),
        Some(Thread {
            instructions: vec![
                "/home/me/stabiliser.md".into(),
                t.inner().join("ai/agents/stabiliser.md"),
                t.inner().join("mine.md"),
            ],
            worktree: Some(t.inner().join("../my-stabiliser")),
        })
    );
    assert_eq!(
        s.thread("solo").unwrap(),
        Some(Thread {
            instructions: vec![],
            worktree: Some("/w".into()),
        })
    );
    assert_eq!(s.thread("developer").unwrap(), None);
}

#[test]
fn a_users_thread_takes_its_instructions_from_beside_the_users_file() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[threads.reviewer]\ninstructions = \"agents/reviewer.md\"\nworktree = \"../review\"\n",
    )
    .unwrap();
    fs::write(t.inner().join("ai.toml"), "").unwrap();
    assert_eq!(
        t.load().thread("reviewer").unwrap(),
        Some(Thread {
            instructions: vec![t.tmp.path().join("agents/reviewer.md")],
            worktree: Some(t.inner().join("../review")),
        })
    );
}

#[test]
fn outside_a_project_a_relative_worktree_stays_as_written() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[threads.helper]\ninstructions = \"helper.md\"\nworktree = \"w\"\n",
    )
    .unwrap();
    assert_eq!(
        t.load().thread("helper").unwrap(),
        Some(Thread {
            instructions: vec![t.tmp.path().join("helper.md")],
            worktree: Some("w".into()),
        })
    );
}

#[test]
fn the_private_file_holds_no_project_table() {
    let t = Tree::new();
    fs::write(t.inner().join("ai.toml"), "[project]\nname = \"widget\"\n").unwrap();
    let local = t.private(&t.inner());
    fs::write(&local, "[project]\nname = \"mine\"\n").unwrap();
    for part in PARTS {
        assert_eq!(
            read(&t.load(), part).unwrap_err().to_string(),
            format!(
                "{}: [project] belongs in the project's ai.toml, not in its private one.",
                local.display()
            ),
            "{part}"
        );
    }
}

#[test]
fn a_local_file_of_its_own_is_refused() {
    let t = Tree::new();
    fs::write(t.inner().join("ai.toml"), "").unwrap();
    let private = t.private(&t.inner());
    let link = t.inner().join("ai.local.toml");
    fs::remove_file(&link).unwrap();
    fs::write(&link, "[summariser]\nmodel = \"opus\"\n").unwrap();
    for part in PARTS {
        assert_eq!(
            read(&t.load(), part).unwrap_err().to_string(),
            format!(
                "{} is a file of its own. Move it to {}, then run `ai init` to link it.",
                link.display(),
                private.display()
            ),
            "{part}"
        );
    }
}

/// `git args` in `dir`, which must succeed.
fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_linked_worktree_shares_the_main_checkouts_private_file() {
    let tmp = TempDir::new().unwrap();
    let homes = Homes::at(&tmp.path().join("home"));
    let main = tmp.path().join("main");
    let sub = main.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(
        sub.join("ai.toml"),
        "[project]\nid = \"project_01m5h1sxw1eh2rcnjyd5hb8fy4\"\n\n[summariser]\nmodel = \"haiku\"\n",
    )
    .unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["add", "."]);
    git(&main, &["commit", "-qm", "init"]);
    git(&main, &["worktree", "add", "-q", "../wt"]);
    let wt = tmp.path().join("wt").join("sub");
    let private = private_in(&homes, &sub);
    assert_eq!(private_in(&homes, &wt), private, "one project, one file");
    fs::write(&private, "[summariser]\nmodel = \"opus\"\n").unwrap();

    let load = |dir: &Path| Settings::load(None, Some(&homes), dir);
    assert_eq!(
        summariser::Config::read(&load(&wt)).unwrap().model(),
        "opus"
    );
    let p = Project::find(&homes, &wt).unwrap().unwrap();
    assert_eq!(
        (p.dir, p.home),
        (wt.clone(), fs::canonicalize(&sub).unwrap())
    );
    assert_eq!(Project::find(&homes, &sub).unwrap().unwrap().home, sub);

    Project::init_in(&wt, &homes).unwrap();
    assert_eq!(
        fs::read_link(sub.join("ai.local.toml")).unwrap(),
        private,
        "init in a linked worktree links the private settings from the main checkout"
    );
    assert!(fs::symlink_metadata(wt.join("ai.local.toml")).is_err());
    assert_eq!(
        summariser::Config::read(&load(&wt)).unwrap().model(),
        "opus"
    );
}

#[test]
fn a_linked_worktree_finds_a_threads_worktree_where_the_main_checkout_does() {
    let tmp = TempDir::new().unwrap();
    let main = fs::canonicalize(tmp.path()).unwrap().join("main");
    let sub = main.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(
        sub.join("ai.toml"),
        "[project]\nid = \"project_01m5h1sxw1eh2rcnjyd5hb8fy4\"\n\n[threads.dev]\nworktree = \"../dev\"\n",
    )
    .unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["add", "."]);
    git(&main, &["commit", "-qm", "init"]);
    git(&main, &["worktree", "add", "-q", "../wt"]);
    let wt = main.parent().unwrap().join("wt").join("sub");

    let from = |dir: &Path| {
        Settings::load(None, None, dir)
            .thread("dev")
            .unwrap()
            .unwrap()
            .worktree
    };
    assert_eq!(from(&sub), Some(sub.join("../dev")));
    assert_eq!(from(&wt), from(&sub));
}

#[test]
fn reports_to_is_overridden_key_by_key() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[threads.lead]\n\n[threads.engineer]\n\n[threads.developer]\nreports-to = [\"lead\"]\n",
    )
    .unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[threads.developer]\nreports-to = [\"lead\", \"engineer\"]\nworktree = \"../dev\"\n",
    )
    .unwrap();
    let s = t.load();
    let h = s.hierarchy().unwrap();
    assert_eq!(h.superiors("developer"), ["lead", "engineer"]);
    assert_eq!(h.superiors("lead"), [] as [&str; 0]);
    assert_eq!(
        s.thread("developer").unwrap().unwrap().worktree,
        Some(t.inner().join("../dev"))
    );

    fs::write(
        t.private(&t.inner()),
        "[threads.developer]\nreports-to = []\n",
    )
    .unwrap();
    let h = t.load().hierarchy().unwrap();
    assert_eq!(h.superiors("developer"), [] as [&str; 0]);
    assert!(h.below("lead").is_empty());
}

#[test]
fn a_bad_hierarchy_stops_the_hierarchy_alone() {
    for (user, project, err) in [
        (
            "[threads.lead]\nreports-to = [\"lead\"]\n",
            "",
            "Thread lead reports to itself. Take lead out of its reports-to.",
        ),
        (
            "[threads.developer]\nreports-to = [\"lead\"]\n",
            "",
            "Thread developer reports to lead, which no [threads.lead] table defines. Add the \
             table to an ai.toml, or take lead out of developer's reports-to.",
        ),
        (
            "[threads.a]\nreports-to = [\"b\"]\n\n[threads.b]\nreports-to = [\"c\"]\n\n\
             [threads.c]\nreports-to = [\"a\"]\n",
            "",
            "Threads report to each other in a cycle: a -> b -> c -> a. Take one name out of a \
             reports-to.",
        ),
        (
            "[threads.main]\n\n[threads.lead]\nreports-to = [\"main\"]\n\n[threads.developer]\n\
             reports-to = [\"lead\"]\n",
            "[threads.lead]\nreports-to = [\"main\", \"developer\"]\n",
            "Threads report to each other in a cycle: developer -> lead -> developer. Take one \
             name out of a reports-to.",
        ),
    ] {
        let t = Tree::new();
        fs::write(t.user(), user).unwrap();
        fs::write(t.inner().join("ai.toml"), project).unwrap();
        let s = t.load();
        assert_eq!(
            s.hierarchy().unwrap_err().to_string(),
            err,
            "{user}{project}"
        );
        for part in PARTS.into_iter().filter(|p| *p != "hierarchy") {
            assert!(read(&s, part).is_ok(), "{part}: {user}{project}");
        }
    }
}

/// `main` over `quran` and `linguist`; `quran` over `lead`; `lead` over `developer` and
/// `reviewer`; `engineer`, under `main`, also over `developer`.
const TEAM: &str = "[threads.main]\n\n\
    [threads.quran]\nreports-to = [\"main\"]\n\n\
    [threads.linguist]\nreports-to = [\"main\"]\n\n\
    [threads.engineer]\nreports-to = [\"main\"]\n\n\
    [threads.lead]\nreports-to = [\"quran\"]\n\n\
    [threads.developer]\nreports-to = [\"lead\", \"engineer\"]\n\n\
    [threads.reviewer]\nreports-to = [\"lead\"]\n";

#[test]
fn a_thread_reads_every_thread_below_it_through_any_number_of_levels() {
    let t = Tree::new();
    fs::write(t.user(), TEAM).unwrap();
    let h = t.load().hierarchy().unwrap();
    let below = |n: &str| h.below(n).into_iter().collect::<Vec<_>>();
    assert_eq!(
        below("main"),
        [
            "developer",
            "engineer",
            "lead",
            "linguist",
            "quran",
            "reviewer"
        ]
    );
    assert_eq!(below("quran"), ["developer", "lead", "reviewer"]);
    assert_eq!(below("lead"), ["developer", "reviewer"]);
    assert!(
        below("developer").is_empty(),
        "never a sibling or a superior"
    );
    assert!(below("linguist").is_empty());
    assert!(below("nobody").is_empty());
}

#[test]
fn a_thread_with_several_superiors_is_below_each_of_them() {
    let t = Tree::new();
    fs::write(t.user(), TEAM).unwrap();
    let h = t.load().hierarchy().unwrap();
    assert_eq!(h.superiors("developer"), ["lead", "engineer"]);
    assert_eq!(
        h.below("engineer").into_iter().collect::<Vec<_>>(),
        ["developer"]
    );
    assert!(h.below("lead").contains("developer"));
    assert!(
        !h.below("engineer").contains("reviewer"),
        "lead's, not engineer's"
    );
    assert!(!h.below("quran").contains("engineer"), "a sibling of quran");
}

#[test]
fn mentions_name_each_table_and_reports_to_of_a_thread_by_file_and_line() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[thread]\nbackground = false\n\n[threads.dev]\ninstructions = \"dev.md\"\n",
    )
    .unwrap();
    let project = t.inner().join("ai.toml");
    fs::write(
        &project,
        "[summariser]\nmodle = \"bad, but not read\"\n\n\
         [threads.lead]\nharness = \"bad too\"\nreports-to = [\"main\", \"dev\"]\n\n\
         [threads.qa]\nreports-to = [\n  \"dev\",\n]\n\n\
         [threads.ops]\nreports-to = \"dev\"\n\n\
         [threads]\nreviewer = { reports-to = [\"dev\"] }\ndevops = { reports-to = [\"lead\"] }\n",
    )
    .unwrap();
    let local = t.private(&t.inner());
    fs::write(&local, "threads.dev.worktree = \"../dev\"\n").unwrap();
    let at = |path: &Path, line, by: Option<&str>| Mention {
        path: path.to_path_buf(),
        line,
        by: by.map(String::from),
    };
    let line_of = |p: &Path, needle: &str| {
        let text = fs::read_to_string(p).unwrap();
        text.lines().position(|l| l.contains(needle)).unwrap() + 1
    };
    let lines = [
        line_of(&project, "\"main\", \"dev\""),
        line_of(&project, "[threads.qa]") + 1,
        line_of(&project, "reviewer = "),
    ];
    let project = fs::canonicalize(&project).unwrap();
    let got: Vec<Mention> = t
        .load()
        .mentions("dev")
        .unwrap()
        .into_iter()
        .map(|m| Mention {
            path: fs::canonicalize(&m.path).unwrap(),
            ..m
        })
        .collect();
    assert_eq!(
        got,
        [
            at(&fs::canonicalize(t.user()).unwrap(), 4, None),
            at(&project, lines[0], Some("lead")),
            at(&project, lines[1], Some("qa")),
            at(&project, lines[2], Some("reviewer")),
            at(&fs::canonicalize(&local).unwrap(), 1, None),
        ]
    );
    assert!(t.load().mentions("nobody").unwrap().is_empty());
}
