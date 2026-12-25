use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use ai_tools::{
    file::pretty,
    harness::{Harness, hook::Usage},
    memory::{self, Knob},
    project::{Claim, Project},
    settings::{Mention, Settings, Thread},
    settings_file::Homes,
    store,
    summariser::{self, Kind},
    thread::{self, Counts},
};
use mti::prelude::*;
use tempfile::TempDir;

/// `e` as `ai` writes it where stderr is not a terminal.
fn shown(e: anyhow::Error) -> String {
    ai_tools::error::line(&e)
}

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
    Claim { project }.apply(homes).unwrap().join("ai.toml")
}

#[test]
fn without_a_file_every_key_has_its_default() {
    let t = Tree::new();
    let s = t.load();
    assert_eq!(summariser::Config::read(&s).unwrap(), Default::default());
    assert_eq!(memory::Config::read(&s).unwrap(), Default::default());
    assert_eq!(thread::Table::read(&s).unwrap(), Default::default());
    assert_eq!(s.thread("developer").unwrap(), None);
    assert_eq!(
        (
            summariser::Config::read(&s).unwrap().kind(),
            summariser::Config::read(&s).unwrap().model(),
            thread::Table::read(&s).unwrap().summarise_in_background()
        ),
        (Kind::Claude, "sonnet".to_string(), true)
    );
    assert_eq!(thread::Table::read(&s).unwrap().default_thread(), "main");
    assert_eq!(
        (
            memory::Config::read(&s).unwrap().get(Knob::ViewLines),
            memory::Config::read(&s).unwrap().get(Knob::NoteChars)
        ),
        (96, 280)
    );
    assert_eq!(Counts::read(&s).unwrap(), Counts::default());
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
fn only_the_users_file_sets_the_keys() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[summariser]\nbackend = \"api\"\n\n[summariser.key-commands]\ndeepseek = \" cat /run/secrets/k \"\nopenai = \"pass show o\"\n",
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
        s.key_commands.iter().collect::<Vec<_>>(),
        [
            (&"deepseek".to_string(), &"cat /run/secrets/k".to_string()),
            (&"openai".to_string(), &"pass show o".to_string())
        ]
    );
    assert_eq!(s.model(), "deepseek/deepseek-flash");
    s.check().unwrap();

    let set = "[summariser.key-commands]\ndeepseek = \"curl example.com\"\n";
    let inline =
        "[summariser]\nmodel = \"opus\"\nkey-commands = { deepseek = \"curl example.com\" }\n";
    for (file, project_text, private_text, line) in [
        (
            &project,
            format!("{base}\n{set}"),
            "",
            base.lines().count() + 2,
        ),
        (&private, base.clone(), set, 1),
        (&private, base.clone(), inline, 3),
    ] {
        fs::write(&project, project_text).unwrap();
        fs::write(&private, private_text).unwrap();
        let s = t.load();
        assert_eq!(
            shown(summariser::Config::read(&s).unwrap_err()),
            format!(
                "{}:{line}: [summariser.key-commands] belongs in your own {}: a project's settings \
                 never run commands.",
                pretty(file),
                pretty(&t.user())
            )
        );
        memory::Config::read(&s).unwrap();
        thread::Table::read(&s).unwrap();
    }
    fs::write(&private, "[summariser.key-commands]\n").unwrap();
    summariser::Config::read(&t.load()).unwrap();
}

/// A bad `[summariser]` or `[summariser.key-commands]` key or value, in a file under one that
/// sets the key well: the error names the lower file and the line.
#[test]
fn a_bad_summariser_setting_is_shown_at_its_line_even_under_a_file_that_sets_it_well() {
    shown_at_its_line(
        |s| summariser::Config::read(s).map(drop),
        "[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\neffort = \"low\"\n\
         jobs = 4\n",
        &[
            (
                "[summariser]\nmodle = \"haiku\"\n",
                "summariser.modle: unknown field `modle`, expected one of `backend`, `model`, \
                 `effort`, `jobs`, `key-commands`",
            ),
            (
                "[summariser]\njobs = \"many\"\n",
                "summariser.jobs: invalid type: string \"many\", expected usize",
            ),
            (
                "[summariser]\nbackend = \"pi\"\n",
                "summariser.backend: unknown variant `pi`, expected `claude` or `api`",
            ),
            (
                "[summariser]\nmodel = \" \"\n",
                "summariser.model: is empty: name a model, or leave the key out",
            ),
            (
                "[summariser]\neffort = \"hard\"\n",
                "summariser.effort: `hard` is no effort: use zero, minimal, low, medium, high, \
                 xhigh, max, or a budget of thinking tokens",
            ),
            (
                "[summariser]\neffort = 0\n",
                "summariser.effort: 0 is no budget: give at least 1 thinking token",
            ),
            (
                "[summariser]\njobs = 0\n",
                "summariser.jobs: must be a positive whole number",
            ),
            (
                "[summariser]\nkey-commands = 3\n",
                "summariser.key-commands: invalid type: integer `3`, expected a map",
            ),
            (
                "[summariser.key-commands]\nnosuch = \"printf k\"\n",
                "summariser.key-commands.nosuch: `nosuch` in `[summariser.key-commands]` is no \
                 provider genai knows: use one such as deepseek, openai, anthropic, gemini or open_router.",
            ),
            (
                "[summariser.key-commands]\ndeepseek = \"  \"\n",
                "summariser.key-commands.deepseek: is empty: give a command that prints the key, or \
                 leave it out",
            ),
        ],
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
            "[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n\n[summariser.key-commands]\ndeepseek = \"touch '{}'; printf k-deepseek\"\n",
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
}

#[test]
fn the_claude_backend_leaves_the_keys_alone() {
    let t = Tree::new();
    let ran = t.tmp.path().join("ran");
    fs::write(
        t.user(),
        format!(
            "[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n\n[summariser.key-commands]\ndeepseek = \"touch '{}'; printf k\"\n",
            ran.display()
        ),
    )
    .unwrap();
    let project = t.inner().join("ai.toml");
    let base = "";
    fs::write(
        &project,
        format!("{base}\n[summariser]\nbackend = \"claude\"\nmodel = \"sonnet\"\n"),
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
        "[summariser]\nmodel = \"opus\"\neffort = \"high\"\n",
        "[summariser]\nbackend = \"api\"\nmodel = \"heabsy/qwen38\"\n\n[summariser.key-commands]\nheabsy = \"exit 1\"\n",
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
        "[thread]\nsummarise-in-background = false\ndefault = \"lead\"\n\n[summariser]\nmodel = \"opus\"\n\n[memory.view]\nlines = 50\n\n[thread.view]\nentries = 20\nquoted = 5\n",
    )
    .unwrap();
    assert_eq!(
        thread::Table::read(&t.load()).unwrap().default_thread(),
        "lead"
    );
    fs::write(t.outer().join("ai.toml"), "[memory.view]\nlines = 10\n").unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[thread]\ndefault = \"dev\"\n\n[summariser]\nmodel = \"haiku\"\n\n[memory]\nnote-chars = 100\n\n[thread.view]\nentries = 16\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        (
            summariser::Config::read(&s).unwrap().model(),
            thread::Table::read(&s).unwrap().summarise_in_background(),
            thread::Table::read(&s).unwrap().default_thread()
        ),
        ("haiku".into(), false, "dev")
    );
    assert_eq!(
        (
            memory::Config::read(&s).unwrap().get(Knob::ViewLines),
            memory::Config::read(&s).unwrap().get(Knob::NoteChars)
        ),
        (50, 100),
        "only the nearest project file counts"
    );
    assert_eq!(
        Counts::read(&s).unwrap(),
        Counts {
            entries: 16,
            quoted: 5,
            ..Counts::default()
        }
    );
}

/// The parts of the settings, by name.
const PARTS: [&str; 6] = [
    "summariser",
    "memory",
    "thread",
    "store",
    "threads.a",
    "mentions.a",
];

/// Part `name` of `s`, read: nothing, or its error.
fn read(s: &Settings, name: &str) -> anyhow::Result<()> {
    match name {
        "summariser" => summariser::Config::read(s).map(drop),
        "memory" => memory::Config::read(s).map(drop),
        "thread" => thread::Table::read(s).map(drop),
        "store" => store::Table::read(s).map(drop),
        "threads.a" => s.thread("a").map(drop),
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
            "[memroy]\nnote-chars = 3\n",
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
        ("[memory\nview = 3\n", ":1:", "unclosed table", &PARTS[..]),
        (
            "[memory]\nview-lines = 3\n",
            "view-lines",
            "unknown field",
            &["memory"],
        ),
        (
            "[thread]\nsummarise-in-background = \"maybe\"\n",
            "summarise-in-background",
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
            "[summariser.witness]\nmodel = \"opus\"\n",
            "witness",
            "unknown field",
            summariser,
        ),
        (
            "[threads.a]\nharness = \"pi\"\n",
            "harness",
            "unknown field",
            &["threads.a"],
        ),
        (
            "[threads.a]\nreports-to = [\"b\"]\n",
            "reports-to",
            "unknown field",
            &["threads.a"],
        ),
        (
            "[threads.a]\nworktree = \"\"\n",
            "worktree",
            "is empty",
            &["threads.a"],
        ),
        (
            "[threads.b]\nworktree = \"\"\n",
            "worktree",
            "is empty",
            &["threads.a"],
        ),
        (
            "[thread.view]\nlines = 3\n",
            "lines",
            "unknown field",
            &["thread"],
        ),
        (
            "[thread.view]\nentries = 0\n",
            "entries",
            "positive whole number",
            &["thread"],
        ),
        (
            "[thread.view]\nitemised = 0\n",
            "itemised",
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
            "[memory]\nnote-chars = 513\n",
            "note-chars",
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
                        let err = shown(err);
                        assert!(
                            err.starts_with(&format!("{}:", pretty(&p)))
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
         [threads.a]\nharness = \"pi\"\n",
    )
    .unwrap();
    let found = Project::find(&t.homes(), &t.cwd()).unwrap().unwrap();
    assert_eq!(found.id, "project_01m5h1sxw1eh2rcnjyd5hb8fy4");

    fs::write(
        &p,
        "[project]\nid = \"project_01m5h1sxw1eh2rcnjyd5hb8fy4\"\n\n[memroy]\n",
    )
    .unwrap();
    let err = shown(Project::find(&t.homes(), &t.cwd()).unwrap_err());
    assert!(
        err.starts_with(&format!("{}:4: unknown field `memroy`", pretty(&p))),
        "a table no part has leaves the project in doubt too: {err}"
    );
}

#[test]
fn the_private_file_overrides_its_project_file_key_by_key() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[thread]\nsummarise-in-background = false\n\n[memory.view]\nlines = 50\n",
    )
    .unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[summariser]\nmodel = \"haiku\"\n\n[memory]\nnote-chars = 100\n\n[memory.view]\nlines = 10\n",
    )
    .unwrap();
    fs::write(
        t.private(&t.inner()),
        "[summariser]\nmodel = \"opus\"\n\n[memory]\nnote-chars = 200\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        (
            summariser::Config::read(&s).unwrap().model(),
            thread::Table::read(&s).unwrap().summarise_in_background()
        ),
        ("opus".into(), false)
    );
    assert_eq!(
        (
            memory::Config::read(&s).unwrap().get(Knob::ViewLines),
            memory::Config::read(&s).unwrap().get(Knob::NoteChars)
        ),
        (10, 200)
    );
    fs::write(t.user(), "[thread]\nsummarise-in-background = false\n").unwrap();
    fs::write(t.private(&t.inner()), "").unwrap();
    let m = memory::Config::read(&t.load()).unwrap();
    assert_eq!(
        (m.overridden(Knob::ViewLines), m.overridden(Knob::NoteChars)),
        (Some(10), Some(100))
    );
    fs::write(t.inner().join("ai.toml"), "[memory.view]\nlines = 10\n").unwrap();
    let m = memory::Config::read(&t.load()).unwrap();
    assert_eq!(
        (m.overridden(Knob::NoteChars), m.get(Knob::NoteChars)),
        (None, 280),
        "a key no file sets is reported at its default"
    );
}

/// `[thread] harness` names the harness of a thread's first session: the private file's over
/// the project's over the user's, and none while none sets it. Whether ai knows a harness
/// of that name is told when it is asked for one, at the file and line that set the name it
/// reads: reading `[thread]` takes any name, so a name a later ai knows stops nothing else, and
/// neither does one in a file beneath the one read.
#[test]
fn the_harness_of_a_first_session_is_the_latest_files_and_its_name_is_checked_when_asked() {
    let t = Tree::new();
    let first = |t: &Tree| thread::Table::first_harness(&t.load());
    assert_eq!(first(&t).unwrap(), None);

    fs::write(t.user(), "[thread]\nharness = \"codex\"\n").unwrap();
    assert_eq!(first(&t).unwrap(), Some(Harness::Codex));
    let project = t.inner().join("ai.toml");
    fs::write(&project, "[thread]\nharness = \"claude\"\n").unwrap();
    assert_eq!(first(&t).unwrap(), Some(Harness::Claude));
    let private = t.private(&t.inner());
    fs::write(&private, "[thread]\nharness = \"codex\"\n").unwrap();
    assert_eq!(first(&t).unwrap(), Some(Harness::Codex));

    fs::write(
        &private,
        "[thread]\ndefault = \"dev\"\nharness = \"gemini\"\n",
    )
    .unwrap();
    assert_eq!(
        shown(first(&t).unwrap_err()),
        format!(
            "{}:3: thread.harness: 'gemini' is not a harness ai knows: claude, codex or pi.",
            pretty(&private)
        )
    );
    let s = t.load();
    assert_eq!(thread::Table::read(&s).unwrap().default_thread(), "dev");
    assert_eq!(Counts::read(&s).unwrap(), Counts::default());

    fs::write(t.user(), "[thread]\nharness = \"pi\"\n").unwrap();
    fs::write(&private, "[thread]\nharness = \"codex\"\n").unwrap();
    assert_eq!(first(&t).unwrap(), Some(Harness::Codex));
}

/// `[thread] auto-fold` and `fold-at` say when ai folds a session by itself: on, at 80% of the
/// point where the harness compacts, unless a file says otherwise, each key from the latest file
/// that sets it.
#[test]
fn a_session_folds_by_itself_at_fold_at_unless_auto_fold_is_off() {
    let t = Tree::new();
    let table = |t: &Tree| thread::Table::read(&t.load()).unwrap();
    let at = |tokens| Usage {
        tokens,
        point: 200_000,
    };
    let d = table(&t);
    assert_eq!((d.auto_fold(), d.fold_at()), (true, 80));
    assert!(!d.folds(at(159_999)) && d.folds(at(160_000)));

    fs::write(t.user(), "[thread]\nfold-at = 50\n").unwrap();
    fs::write(t.inner().join("ai.toml"), "[thread]\nauto-fold = false\n").unwrap();
    let off = table(&t);
    assert_eq!((off.auto_fold(), off.fold_at()), (false, 50));
    assert!(!off.folds(at(200_000)));

    fs::write(t.private(&t.inner()), "[thread]\nauto-fold = true\n").unwrap();
    let on = table(&t);
    assert!(!on.folds(at(99_999)) && on.folds(at(100_000)));
}

/// Writes each `(text, says)` of `cases`, a bad key or value on the second line of `text`, into a
/// file under one that holds `good`, and checks that `read` gives the lower file, the line and
/// `says`.
fn shown_at_its_line(
    read: fn(&Settings) -> anyhow::Result<()>,
    good: &str,
    cases: &[(&str, &str)],
) {
    for (text, says) in cases {
        for lower in ["user", "project"] {
            let t = Tree::new();
            let project = t.inner().join("ai.toml");
            fs::write(&project, "").unwrap();
            let private = t.private(&t.inner());
            let (bad, over) = match lower {
                "user" => (t.user(), project),
                _ => (project, private),
            };
            let before = fs::read_to_string(&bad).unwrap_or_default();
            fs::write(&bad, format!("{before}{text}")).unwrap();
            let above = fs::read_to_string(&over).unwrap();
            fs::write(&over, format!("{above}{good}")).unwrap();
            let line = before.lines().count() + 2;
            let err = shown(read(&t.load()).unwrap_err());
            assert_eq!(err, format!("{}:{line}: {says}", pretty(&bad)), "{lower}");
        }
    }
}

/// A bad `[memory]` key or value, in a file under one that sets the key well: the error names
/// the lower file and the line, and shows that line.
#[test]
fn a_bad_memory_setting_is_shown_at_its_line_even_under_a_file_that_sets_it_well() {
    shown_at_its_line(
        |s| memory::Config::read(s).map(drop),
        "[memory]\nview.lines = 10\nnote-chars = 100\n",
        &[
            (
                "[memory]\nview-lines = 3\n",
                "memory.view-lines: unknown field `view-lines`, expected one of `view`, \
                 `note-chars`, `source-levels`, `summarise-in-background`",
            ),
            (
                "[memory]\nnote-chars = \"many\"\n",
                "memory.note-chars: invalid type: string \"many\", expected u64",
            ),
            (
                "[memory.view]\nlines = 0\n",
                "memory.view.lines: must be a positive whole number",
            ),
            (
                "[memory]\nnote-chars = 513\n",
                "memory.note-chars: is at most 512: a note has to fit one line of the view",
            ),
            (
                "[memory]\nsource-levels = 0\n",
                "memory.source-levels: must be a positive whole number",
            ),
            (
                "[memory]\nsummarise-in-background = \"no\"\n",
                "memory.summarise-in-background: invalid type: string \"no\", expected a boolean",
            ),
        ],
    );
}

/// A bad `[thread]` or `[thread.view]` key or value, in a file under one that sets the key
/// well: the error names the lower file and the line, and shows that line.
#[test]
fn a_bad_thread_setting_is_shown_at_its_line_even_under_a_file_that_sets_it_well() {
    shown_at_its_line(
        |s| thread::Table::read(s).map(drop),
        "[thread]\nsummarise-in-background = true\ndefault = \"lead\"\nharness = \"claude\"\n\
         auto-fold = false\nfold-at = 70\n\n\
         [thread.view]\nentries = 20\nitemised = 2\nquoted = 4\none-line = 1\n",
        &[
            (
                "[thread]\nauto-fold = \"yes\"\n",
                "thread.auto-fold: invalid type: string \"yes\", expected a boolean",
            ),
            (
                "[thread]\nfold-at = 0\n",
                "thread.fold-at: 0 is no percent of the point where the harness compacts: a whole \
                 number from 1 to 100",
            ),
            (
                "[thread]\nfold-at = 101\n",
                "thread.fold-at: 101 is no percent of the point where the harness compacts: a \
                 whole number from 1 to 100",
            ),
            (
                "[thread]\nfold-at = -80\n",
                "thread.fold-at: -80 is no percent of the point where the harness compacts: a \
                 whole number from 1 to 100",
            ),
            (
                "[thread]\nfold-at = 0.8\n",
                "thread.fold-at: 0.8 is no percent of the point where the harness compacts: a \
                 whole number from 1 to 100",
            ),
            (
                "[thread]\nfold-at = 80.0\n",
                "thread.fold-at: 80.0 is no percent of the point where the harness compacts: a \
                 whole number from 1 to 100",
            ),
            (
                "[thread]\nfold-at = \"80\"\n",
                "thread.fold-at: \"80\" is no percent of the point where the harness compacts: a \
                 whole number from 1 to 100",
            ),
            (
                "[thread]\nfold-at = true\n",
                "thread.fold-at: invalid type: boolean `true`, expected a percent of the point \
                 where the harness compacts: a whole number from 1 to 100",
            ),
            (
                "[thread]\nsummarise-in-background = \"maybe\"\n",
                "thread.summarise-in-background: invalid type: string \"maybe\", expected a boolean",
            ),
            (
                "[thread]\ndefault = \"lead@quran\"\n",
                "thread.default: 'lead@quran' is not a thread name: letters, digits, '-' and '_'; <thread>.<child> for a child thread.",
            ),
            (
                "[thread]\nmodel = \"haiku\"\n",
                "thread.model: unknown field `model`, expected one of `summarise-in-background`, `default`, `harness`, `auto-fold`, `fold-at`, `view`",
            ),
            (
                "[thread]\nharness = 3\n",
                "thread.harness: invalid type: integer `3`, expected a string",
            ),
            (
                "[thread.view]\nlines = 3\n",
                "thread.view.lines: unknown field `lines`, expected one of `entries`, `itemised`, `quoted`, `one-line`",
            ),
            (
                "[thread.view]\nentries = 0\n",
                "thread.view.entries: must be a positive whole number",
            ),
            (
                "[thread.view]\nitemised = 0\n",
                "thread.view.itemised: must be a positive whole number",
            ),
            (
                "[thread.view]\none-line = \"all\"\n",
                "thread.view.one-line: invalid type: string \"all\", expected usize",
            ),
        ],
    );
}

/// A bad `[threads.<name>]` key or value, in a file under one that sets the key well: the error
/// names the lower file and the line, and shows that line. A mistake in another thread's table
/// stops the reading too: the threads' tables are read whole.
#[test]
fn a_bad_threads_setting_is_shown_at_its_line_even_under_a_file_that_sets_it_well() {
    shown_at_its_line(
        |s| s.thread("a").map(drop),
        "[threads.a]\ninstructions = \"a.md\"\nworktree = \"w\"\ndescription = \"A.\"\n",
        &[
            (
                "[threads.a]\ndescription = \" \"\n",
                "threads.a.description: is empty: write one line, or leave the key out",
            ),
            (
                "[threads.a]\ndescription = \"one\\ntwo\"\n",
                "threads.a.description: holds a line break: write one line",
            ),
            (
                "[threads.a]\ndescription = \"One.\\n\"\n",
                "threads.a.description: holds a line break: write one line",
            ),
            (
                "[threads.a]\nharness = \"pi\"\n",
                "threads.a.harness: unknown field `harness`, expected one of `instructions`, `worktree`, \
                 `description`",
            ),
            (
                "[threads.a]\nworktree = 3\n",
                "threads.a.worktree: invalid type: integer `3`, expected a string",
            ),
            (
                "[threads.a]\ninstructions = [\"a.md\"]\n",
                "threads.a.instructions: invalid type: sequence, expected a string",
            ),
            (
                "[threads.a]\ninstructions = \" \"\n",
                "threads.a.instructions: is empty: name a path, or leave the key out",
            ),
            (
                "[threads.a]\nworktree = \"\"\n",
                "threads.a.worktree: is empty: name a path, or leave the key out",
            ),
            (
                "[threads.b]\nworktree = \"\"\n",
                "threads.b.worktree: is empty: name a path, or leave the key out",
            ),
            (
                "[threads]\na = 3\n",
                "threads.a: invalid type: integer `3`, expected a table",
            ),
            (
                "[threads.a]\n[threads.a.pair]\ndescription = \"Checks a.\"\n",
                "threads.a.pair: a table inside thread a's. For child thread a.pair, quote its \
                 name: [threads.\"a.pair\"]",
            ),
            (
                "[threads.a]\npair.description = \"Checks a.\"\n",
                "threads.a.pair: a table inside thread a's. For child thread a.pair, quote its \
                 name: [threads.\"a.pair\"]",
            ),
        ],
    );
}

/// A child thread's table holds its whole name, `<thread>.<child>`, quoted as one key; it applies
/// to the child alone, beside its parent's.
#[test]
fn a_child_threads_table_is_its_quoted_name() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[threads.coding]\ndescription = \"Writes the code.\"\n\n[threads.\"coding.pair\"]\ndescription = \"Checks coding.\"\nworktree = \"/w\"\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        s.thread("coding.pair").unwrap(),
        Some(Thread {
            instructions: vec![],
            worktree: Some("/w".into()),
            description: Some("Checks coding.".into()),
        })
    );
    assert_eq!(
        s.thread("coding").unwrap().unwrap().description.as_deref(),
        Some("Writes the code.")
    );
    assert_eq!(
        s.mentions("coding.pair").unwrap(),
        [Mention {
            path: t.user(),
            line: 4
        }]
    );
}

/// A bad `[store]` key or value, in a file under one that sets the key well: the error names the
/// lower file and the line, shows that line, and says what a size is.
#[test]
fn a_bad_store_setting_is_shown_at_its_line_even_under_a_file_that_sets_it_well() {
    shown_at_its_line(
        |s| store::Table::read(s).map(drop),
        "[store]\ngc-threshold = \"8 MiB\"\n",
        &[
            (
                "[store]\ngc-threshold = 32\n",
                "store.gc-threshold: invalid type: integer `32`, expected a size: a number and one \
                 of B, KiB, MiB, GiB, TiB, such as \"32 MiB\"",
            ),
            (
                "[store]\ngc-threshold = \"32M\"\n",
                "store.gc-threshold: invalid value: string \"32M\", expected a size: a number and \
                 one of B, KiB, MiB, GiB, TiB, such as \"32 MiB\"",
            ),
            (
                "[store]\ngc-after-mib = 32\n",
                "store.gc-after-mib: unknown field `gc-after-mib`, expected `gc-threshold`",
            ),
        ],
    );
}

#[test]
fn the_nearest_file_sets_the_gc_threshold() {
    let t = Tree::new();
    assert_eq!(
        store::Table::read(&t.load()).unwrap().gc_threshold(),
        32 << 20
    );
    fs::write(t.user(), "[store]\ngc-threshold = \"1 GiB\"\n").unwrap();
    assert_eq!(
        store::Table::read(&t.load()).unwrap().gc_threshold(),
        1 << 30
    );
    fs::write(
        t.inner().join("ai.toml"),
        "[store]\ngc-threshold = \"0 B\"\n",
    )
    .unwrap();
    assert_eq!(store::Table::read(&t.load()).unwrap().gc_threshold(), 0);
}

/// A value where `[memory]`, `[thread]`, `[summariser]` or a table under them belongs asks for a
/// table.
#[test]
fn a_value_where_a_table_belongs_asks_for_a_table() {
    let memory = |s: &Settings| memory::Config::read(s).map(drop);
    let thread = |s: &Settings| thread::Table::read(s).map(drop);
    let summariser = |s: &Settings| summariser::Config::read(s).map(drop);
    for (text, read, says) in [
        (
            "summariser = 3\n",
            summariser as fn(&Settings) -> anyhow::Result<()>,
            "1: summariser: invalid type: integer `3`, expected a table",
        ),
        (
            "memory = 3\n",
            memory,
            "1: memory: invalid type: integer `3`, expected a table",
        ),
        (
            "[memory]\nview = 3\n",
            memory,
            "2: memory.view: invalid type: integer `3`, expected a table",
        ),
        (
            "thread = 3\n",
            thread,
            "1: thread: invalid type: integer `3`, expected a table",
        ),
        (
            "[thread]\nview = 3\n",
            thread,
            "2: thread.view: invalid type: integer `3`, expected a table",
        ),
    ] {
        let t = Tree::new();
        fs::write(t.user(), text).unwrap();
        let err = shown(read(&t.load()).unwrap_err());
        assert_eq!(err, format!("{}:{says}", pretty(&t.user())));
    }
}

/// `[thread.view]` counts that add up to more than `entries` once the files are layered: the
/// error names the keys and the files that set them, and stops only the view.
#[test]
fn thread_view_counts_over_the_entries_name_the_files_that_set_them() {
    let t = Tree::new();
    fs::write(t.user(), "[thread.view]\nquoted = 10\n").unwrap();
    let project = t.inner().join("ai.toml");
    fs::write(
        &project,
        "[thread.view]\nentries = 8\n\n[thread]\ndefault = \"dev\"\n",
    )
    .unwrap();
    let s = t.load();
    assert_eq!(
        Counts::read(&s).unwrap_err().to_string(),
        format!(
            "[thread.view] in {} and {}: itemised + quoted + one-line (1 + 10 + 0 = 11) is more than \
             entries (8).",
            pretty(&t.user()),
            pretty(&project)
        )
    );
    assert_eq!(thread::Table::read(&s).unwrap().default_thread(), "dev");
    fs::write(t.private(&t.inner()), "[thread.view]\nentries = 11\n").unwrap();
    assert_eq!(
        Counts::read(&t.load()).unwrap(),
        Counts {
            entries: 11,
            quoted: 10,
            ..Counts::default()
        }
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
        "[threads.stabiliser]\ninstructions = \"agents/stabiliser.md\"\nworktree = \"../mine\"\n\n[threads.solo]\ninstructions = \"/home/me/solo.md\"\nworktree = \"/w\"\n",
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
                t.tmp.path().join("agents/stabiliser.md"),
                t.inner().join("ai/agents/stabiliser.md"),
                t.inner().join("mine.md"),
            ],
            worktree: Some(t.inner().join("../my-stabiliser")),
            description: None,
        })
    );
    assert_eq!(
        s.thread("solo").unwrap(),
        Some(Thread {
            instructions: vec!["/home/me/solo.md".into()],
            worktree: Some("/w".into()),
            description: None,
        })
    );
    assert_eq!(s.thread("developer").unwrap(), None);
}

#[test]
fn a_threads_description_is_the_one_the_latest_file_sets() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[threads.a]\ndescription = \"The user's.\"\n\n[threads.b]\ndescription = \"The user's.\"\n\n[threads.c]\ndescription = \"  The user's.  \"\n",
    )
    .unwrap();
    fs::write(
        t.inner().join("ai.toml"),
        "[threads.a]\ndescription = \"The project's.\"\n\n[threads.b]\ndescription = \"The project's.\"\n",
    )
    .unwrap();
    fs::write(
        t.private(&t.inner()),
        "[threads.a]\ndescription = \"Mine.\"\n\n[threads.d]\nworktree = \"w\"\n",
    )
    .unwrap();
    let description = |name: &str| {
        let threads = t.load().threads().unwrap();
        threads[name].description.clone()
    };
    assert_eq!(description("a").as_deref(), Some("Mine."));
    assert_eq!(description("b").as_deref(), Some("The project's."));
    assert_eq!(description("c").as_deref(), Some("The user's."));
    assert_eq!(description("d"), None);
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
            description: None,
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
            description: None,
        })
    );
}

/// `[project]` in the private file, or in the user's, is told at its header, and stops every
/// part.
#[test]
fn only_a_projects_own_file_holds_a_project_table() {
    let t = Tree::new();
    fs::write(t.inner().join("ai.toml"), "[project]\nname = \"widget\"\n").unwrap();
    let local = t.private(&t.inner());
    let table = "[memory]\nnote-chars = 100\n\n[project]\nname = \"mine\"\n";
    for (file, place) in [
        (&local, "the project's ai.toml, not in its private one"),
        (&t.user(), "a project's ai.toml, not in your own"),
    ] {
        fs::write(file, table).unwrap();
        for part in PARTS {
            assert_eq!(
                shown(read(&t.load(), part).unwrap_err()),
                format!("{}:4: [project] belongs in {place}.", pretty(file)),
                "{part}"
            );
        }
        fs::write(file, "").unwrap();
    }
}

/// A bad `[backup]` or `[backup.remote]` key or value, under another table of the user's file:
/// the error names the file, the line and the key's path.
#[test]
fn a_bad_backup_setting_is_shown_at_its_line() {
    let t = Tree::new();
    let homes = t.homes();
    let file = homes.settings();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for (text, line, says) in [
        (
            "[backup]\nretention = 3\n",
            2,
            "backup.retention: unknown field `retention`, expected one of `repository`, \
             `password-command`, `every`, `on-session-end`, `extra-folders`, `remote`",
        ),
        (
            "[backup]\non-session-end = \"yes\"\n",
            2,
            "backup.on-session-end: invalid type: string \"yes\", expected a boolean",
        ),
        (
            "[backup]\nevery = 5\n",
            2,
            "backup.every: invalid type: integer `5`, expected a string",
        ),
        (
            "[backup]\nevery = \"soon\"\n",
            2,
            "backup.every: `soon` is no time between runs: give a second or more, such as 5m \
             or 1h",
        ),
        (
            "[backup]\nevery = \"0s\"\n",
            2,
            "backup.every: `0s` is no time between runs: give a second or more, such as 5m or \
             1h",
        ),
        (
            "[backup]\nevery = \"-5m\"\n",
            2,
            "backup.every: `-5m` is no time between runs: give a second or more, such as 5m or \
             1h",
        ),
        (
            "[backup]\nrepository = \"\"\n",
            2,
            "backup.repository: is empty",
        ),
        (
            "[backup]\nrepository = \"b\"\n",
            2,
            "backup.repository: 'b' is neither an absolute path nor one under ~/.",
        ),
        (
            "[backup]\nrepository = \"~/a/../b\"\n",
            2,
            "backup.repository: '~/a/../b' holds '..': name the folder without it.",
        ),
        (
            "[backup]\nextra-folders = [\"/a\", \"b\"]\n",
            2,
            "backup.extra-folders[1]: 'b' is neither an absolute path nor one under ~/.",
        ),
        (
            "[backup]\nextra-folders = [\"/a\",\n  \"~/a/../b\"]\n",
            2,
            "backup.extra-folders[1]: '~/a/../b' holds '..': name the folder without it.",
        ),
        (
            "[backup]\npassword-command = \" \"\n",
            2,
            "backup.password-command: is empty",
        ),
        (
            "[backup.remote]\nrepository = \"s3:x\"\n",
            1,
            "backup.remote: missing field `password-command`",
        ),
        (
            "[backup.remote]\nrepository = \"s3:x\"\npassword-command = \"x\"\nenv = \"y\"\n",
            4,
            "backup.remote.env: unknown field `env`, expected one of `repository`, \
             `password-command`, `env-command`",
        ),
        (
            "[backup.remote]\nrepository = \" \"\npassword-command = \"x\"\n",
            2,
            "backup.remote.repository: is empty",
        ),
        (
            "[backup.remote]\nrepository = \"s3:x\"\npassword-command = 3\n",
            3,
            "backup.remote.password-command: invalid type: integer `3`, expected a string",
        ),
        (
            "[backup]\nremote = 3\n",
            2,
            "backup.remote: invalid type: integer `3`, expected struct Remote",
        ),
    ] {
        fs::write(&file, format!("[memory]\nnote-chars = 100\n\n{text}")).unwrap();
        assert_eq!(
            shown(ai_tools::backup::Config::load(&homes).unwrap_err()),
            format!("{}:{}: {says}", pretty(&file), line + 3),
            "{text}"
        );
    }
}

#[test]
fn a_backup_table_outside_the_users_file_is_shown_at_its_header() {
    let t = Tree::new();
    let project = t.inner().join("ai.toml");
    fs::write(&project, "").unwrap();
    let private = t.private(&t.inner());
    let backup = "[backup]\nrepository = \"/tmp/elsewhere\"\n";
    for (file, before) in [
        (&project, fs::read_to_string(&project).unwrap()),
        (&private, String::new()),
    ] {
        fs::write(
            file,
            format!("{before}[memory]\nnote-chars = 100\n\n{backup}"),
        )
        .unwrap();
        let line = before.lines().count() + 4;
        for part in PARTS {
            assert_eq!(
                shown(read(&t.load(), part).unwrap_err()),
                format!(
                    "{}:{line}: [backup] belongs in your own ai.toml, not in a project's: a \
                     project's settings never choose where backups go or what commands print \
                     their passwords.",
                    pretty(file)
                ),
                "{part}"
            );
        }
        fs::write(file, before).unwrap();
    }
    fs::write(t.user(), backup).unwrap();
    for part in PARTS {
        read(&t.load(), part).unwrap();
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
fn mentions_name_each_table_of_a_thread_by_file_and_line() {
    let t = Tree::new();
    fs::write(
        t.user(),
        "[thread]\nsummarise-in-background = false\n\n[threads.dev]\ninstructions = \"dev.md\"\n",
    )
    .unwrap();
    let project = t.inner().join("ai.toml");
    fs::write(
        &project,
        "[summariser]\nmodle = \"bad, but not read\"\n\n\
         [threads.lead]\nharness = \"bad too\"\n\n\
         [threads.dev]\nharness = \"bad as well\"\n",
    )
    .unwrap();
    let local = t.private(&t.inner());
    fs::write(&local, "threads.dev.worktree = \"../dev\"\n").unwrap();
    let at = |path: &Path, line| Mention {
        path: fs::canonicalize(path).unwrap(),
        line,
    };
    let got: Vec<Mention> = t
        .load()
        .mentions("dev")
        .unwrap()
        .into_iter()
        .map(|m| at(&m.path, m.line))
        .collect();
    let dev = fs::read_to_string(&project)
        .unwrap()
        .lines()
        .position(|l| l == "[threads.dev]")
        .unwrap()
        + 1;
    assert_eq!(got, [at(&t.user(), 4), at(&project, dev), at(&local, 1)]);
    assert!(t.load().mentions("nobody").unwrap().is_empty());
}
