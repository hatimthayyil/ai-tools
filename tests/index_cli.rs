//! `ai memory index` as it is run: what it prints, and what it refuses.

use std::{fs, path::Path, process::Output, thread};

use ai_tools::{
    index::{Index, Names, Note, told},
    memory::{Append, Kind, Message, Place, Site, Store},
    settings_file::Homes,
};
use tempfile::TempDir;

mod common;

use common::{ai, ok, stderr, stdout};

/// Notes invented for these tests, on pottery.
const POTTERY: &[&str] = &[
    "The kiln reached cone 6, and the glaze crawled on two bowls.",
    "Bisque firing: the kiln cracked three bowls; the glazes were not to blame.",
    "The kilns share one flue. Glazing and bisque are done in the other room.",
    "A glaze that crawls means dust on the bisque. Wipe it before the kiln.",
    "The colour of an ash glaze depends on the kiln's draught.",
    "Glazed bowls stay in the kiln, as the bisque does, until it is under 100 degrees.",
    "Glazing twice hides the crawling, and the kiln shelf suffers.",
    "Kiln log: cone 9, copper glaze, reduction from 850.",
];

/// A test's temporary directory, with the user's home in it.
struct Root(TempDir);

/// Before the directory goes, waits for every process that runs of `ai` in it started to end.
impl Drop for Root {
    fn drop(&mut self) {
        common::ended(self.path());
    }
}

impl Root {
    fn path(&self) -> &Path {
        self.0.path()
    }
}

/// A home whose memory holds [`POTTERY`] from note 10 on, among notes on an allotment.
fn home() -> Root {
    let row = |i| format!("Allotment row {i}: peas, beans and the trellis. Licence paid.");
    let mut notes: Vec<String> = (0..50).map(row).collect();
    notes.splice(10..10, POTTERY.iter().map(|n| n.to_string()));
    notes.push("Ask the harbour office about the mooring.".into());
    notes.push("The harbour opens at nine.".into());
    home_with(&notes)
}

/// A home whose memory holds `notes`. It starts no summariser when a note is saved.
fn home_with(notes: &[String]) -> Root {
    let tmp = Root(TempDir::new().unwrap());
    let root = tmp.path();
    fs::create_dir_all(root.join("home/.ai")).unwrap();
    fs::write(
        root.join("home/.ai/ai.toml"),
        "[memory]\nsummarise-in-background = false\n",
    )
    .unwrap();
    ok(&ai(root).arg("init").output().unwrap());
    let dated = notes.iter().map(|n| format!("2031-05-02 {n}\n"));
    let seed = root.join("seed.txt");
    fs::write(&seed, dated.collect::<String>()).unwrap();
    ok(&memory(root, &["import", seed.to_str().unwrap()]));
    tmp
}

fn memory(root: &Path, args: &[&str]) -> Output {
    ai(root).arg("memory").args(args).output().unwrap()
}

/// What `ai memory index` prints for `args`, which it does not refuse.
fn index(root: &Path, args: &[&str]) -> String {
    ok(&memory(root, &[&["index"], args].concat()))
}

#[test]
fn a_word_lists_the_words_found_with_it() {
    let tmp = home();
    common::snapshot!(index(tmp.path(), &["kiln"]));
}

#[test]
fn m_cuts_the_list_and_says_so() {
    let tmp = home();
    common::snapshot!(index(tmp.path(), &["glazing", "-m", "1"]));
}

#[test]
fn a_word_not_written_brings_suggestions() {
    let tmp = home();
    let root = tmp.path();
    common::snapshot!(index(root, &["glase"]));
    // Inside a longer word, in one form of each word, up to the limit of a list.
    common::snapshot!(index(root, &["ing"]));
    assert!(index(root, &["ing", "-m", "2"]).contains("\nsuggestions: 2 of 5, nearest first\n"));
    // Inside a date.
    ok(&memory(root, &["note", "Fired in 20310502-raku-b."]));
    assert_eq!(
        index(root, &["raku-b"]),
        "memory: 61 notes\nraku-b: 0 notes as a word\nsuggestions: 0\n\
         search: ai memory grep -i raku-b\n"
    );
}

#[test]
fn a_word_of_the_same_letters_is_the_first_suggestion() {
    let notes = [
        "منزل كبير",
        "منزل صغير",
        "منشار",
        "ذهبت مِن البيت",
        "προσφορά",
    ];
    let tmp = home_with(&notes.map(String::from));
    let root = tmp.path();
    let answer = index(root, &["من", "-m", "1"]);
    let first = "\nsuggestions: 1 of 3, nearest first\nnotes  word\n    1  مِن\n";
    assert!(answer.contains(first), "{answer}");
    // Typed in capitals it ends in a final sigma, which grep finds inside the word.
    assert_eq!(
        index(root, &["ΠΡΟΣ"]),
        "memory: 5 notes\nπρος: 0 notes as a word\n\nsuggestions: 1, nearest first\n\
         notes  word\n    1  προσφορά\n\nsearch: ai memory grep -i 'προς'\n"
    );
}

#[test]
fn a_run_of_more_than_100_letters_is_no_word() {
    let run = "glazekiln".repeat(2000);
    let tmp = home_with(&[format!("Key {run} is not in kiln.json, nor in any json.")]);
    let root = tmp.path();
    assert_eq!(
        index(root, &["glazek"]),
        "memory: 1 note\nglazek: 0 notes as a word\nsuggestions: 0\n\
         search: ai memory grep -i glazek\n"
    );
    let refused = |what: &str| stderr(&memory(root, &["index", what]));
    let typed = &run[..101];
    // Nor is a part of one answered in its place.
    for typed in [typed, &format!("{typed}.json"), &format!("{typed}-kiln")] {
        assert_eq!(
            refused(typed),
            format!(
                "'{typed}' is not one word: a word has at most 100 letters. Search for it: \
                 ai memory grep -F {typed}\n"
            )
        );
    }
    for number in ["7".repeat(101), "0f92".repeat(32)] {
        assert_eq!(
            refused(&number),
            format!(
                "'{number}' holds no word: numbers, hashes and dates are not counted. Search for \
                 it: ai memory grep -F {number}\n"
            )
        );
    }
    assert_eq!(refused("1+1"), "No notes 1+1: there is 1 note.\n");
}

/// "licence" and "license", "kilns" and "kiln's" are one word each.
#[test]
fn any_form_asks_for_the_word() {
    let tmp = home();
    let root = tmp.path();
    // The rows, whose first column is as wide as what was typed.
    let list = |of: &str| -> String {
        let answer = index(root, &[of]);
        let (_, rows) = answer.split_once("  word\n").unwrap();
        rows.lines()
            .map(|l| format!("{}\n", l.trim_start()))
            .collect()
    };
    assert_eq!(list("KILNS"), list("kiln"));
    assert_eq!(list("license"), list("licence"));
    for (of, is) in [
        ("KILNS", "kilns: 8 notes (kiln, kilns)\n"),
        ("licence", "licence: 50 notes\n"),
        ("license", "license: 50 notes (licence)\n"),
    ] {
        let answer = index(root, &[of]);
        assert!(answer.contains(&format!("\n{is}")), "{answer}");
    }
}

#[test]
fn an_id_lists_the_words_that_set_its_notes_apart() {
    let tmp = home();
    let root = tmp.path();
    common::snapshot!(index(root, &["10+8"]));
    // Not a line of the tree, and one note.
    assert!(index(root, &["11+3"]).starts_with("memory: 60 notes\n11+3: 3 notes\n"));
    assert_eq!(
        index(root, &["58"]),
        "memory: 60 notes\n58: 1 note\nkeywords: 0 (6 other words, too weak)\n"
    );
    assert_eq!(
        index(root, &["0+60"]),
        "memory: 60 notes\n0+60: 60 notes\nkeywords: not computed (this is every note)\n"
    );
}

/// The commands that `answer` names, by what each is for: "all", "search" or "open".
fn commands(answer: &str) -> Vec<(&str, &str)> {
    let lines = answer.lines().filter_map(|l| l.split_once(": "));
    lines
        .filter(|(kind, _)| ["all", "search", "open"].contains(kind))
        .collect()
}

/// What `command` prints in a shell in `dir`, where it must succeed.
fn shell(root: &Path, dir: &Path, command: &str) -> String {
    let bin = Path::new(env!("CARGO_BIN_EXE_ai")).parent().unwrap();
    let path = format!("{}:{}", bin.display(), common::path());
    let mut sh = common::isolated("sh", root);
    let sh = sh.current_dir(dir).env("PATH", &path);
    ok(&sh.args(["-c", command]).output().unwrap())
}

/// Runs each command that `answer`, to a question about `asked`, names, in a shell in `dir`, and
/// checks that it finds what it is for. What they are for, in order, is `named`.
fn run_as_printed(root: &Path, dir: &Path, asked: &str, answer: &str, named: &[&str]) {
    let commands = commands(answer);
    let kinds: Vec<&str> = commands.iter().map(|(kind, _)| *kind).collect();
    assert_eq!(kinds, named, "{answer}");
    let shell = |command: &str| shell(root, dir, command);
    // The lines of the table: its header, then the rows.
    let table = |answer: &str| -> Vec<String> {
        let lines = answer.lines().skip_while(|l| !l.ends_with("  word"));
        let lines = lines.take_while(|l| !l.is_empty());
        lines.map(String::from).collect()
    };
    for (kind, command) in commands {
        let found = shell(command);
        match kind {
            "all" => {
                let every = table(&found).len() - 1;
                assert!(command.ends_with(&format!(" -m {every}")), "{found}");
                assert!(!found.contains("\nall: "), "{found}");
                assert!(answer.contains(&format!(" of {every}, ")), "{answer}");
            }
            "search" => {
                let matches = shell(&format!("{command} -c"));
                let n: usize = matches.split(' ').next().unwrap().parse().unwrap();
                // Of keywords, as many as the first number of the first row; else some.
                let least = match answer.contains("\nkeywords: ") {
                    true => table(answer)[1].split_whitespace().next().unwrap().parse(),
                    false => Ok(1),
                };
                assert!(n >= least.unwrap(), "{command}: {found}");
            }
            _ => assert!(found.to_lowercase().contains(asked), "{command}: {found}"),
        }
    }
}

#[test]
fn the_commands_printed_run_as_printed() {
    let tmp = home();
    let root = tmp.path();
    ok(&memory(
        root,
        &["note", "The word خزف is on the kiln's door."],
    ));
    for (args, named) in [
        (&["kiln", "-m", "1"][..], &["all", "search"][..]),
        (&["10+8", "-m", "1"], &["all", "search"]),
        (&["glazing"], &["search"]),
        (&["mooring"], &["open"]),
        (&["ing", "-m", "2"], &["all", "search"]),
        (&["خز"], &["search"]),
        (&["glase"], &[]),
    ] {
        run_as_printed(root, root, args[0], &index(root, args), named);
    }
    // The command that a refusal names.
    ok(&memory(root, &["note", "Vent -- then cool."]));
    let refusal = stderr(&memory(root, &["index", "--", "--"]));
    let (_, search) = refusal.split_once(" Search for it: ").unwrap();
    assert!(shell(root, root, search).contains("Vent -- then cool."));
}

#[test]
fn answers_without_a_list_say_why() {
    let tmp = home();
    let root = tmp.path();
    for (asked, said) in [
        (
            "(Porcelain)",
            "porcelain: 0 notes as a word\nsuggestions: 0\n",
        ),
        (
            "Mooring",
            "mooring: 1 note\nkeywords: not computed (1 note only)\nopen: ai memory zoom 58\n",
        ),
        (
            "harbour",
            "harbour: 2 notes\nkeywords: 0 (8 other words, too weak)\n",
        ),
    ] {
        assert_eq!(index(root, &[asked]), format!("memory: 60 notes\n{said}"));
    }
    ok(&memory(root, &["note", "2031"]));
    assert_eq!(
        index(root, &["60"]),
        "memory: 61 notes\n60: 1 note\nkeywords: not computed (no words)\n"
    );
    ok(&memory(root, &["note", "Raku!"]));
    ok(&memory(root, &["note", "Raku."]));
    assert_eq!(
        index(root, &["raku"]),
        "memory: 63 notes\nraku: 2 notes\nkeywords: 0 (no other words)\n"
    );
}

/// What the index of `messages` says to "kiln", worked out from them alone.
fn of_kiln(messages: &[Message]) -> String {
    let notes = (messages.iter())
        .map(|m| Note {
            text: &m.text,
            pieces: vec![m.text.as_str().into()],
        })
        .collect();
    let names = Names {
        ai: "ai memory",
        store: "memory".into(),
        note: "note",
        id: &|n| n.to_string(),
    };
    let answer = Index::new(notes, Default::default()).word("kiln", 30);
    told(&answer, "kiln", &names).unwrap()
}

/// The answer is what the notes said at one moment between the command's start and its end, though
/// notes are added all the while.
#[test]
fn answer_is_of_one_moment_of_the_run() {
    let tmp = home();
    let root = tmp.path();
    let messages = || {
        let store = Store::open(&Site(Homes::at(&root.join("home")))).unwrap();
        let snap = store.snapshot().unwrap();
        let n = snap.log_len().unwrap();
        (0..n).map(|i| snap.message(i).unwrap()).collect::<Vec<_>>()
    };
    let (mut seen, mut added) = (Vec::new(), 0);
    thread::scope(|s| {
        let writer = s.spawn(|| {
            for i in 0..30 {
                ok(&memory(root, &["note", &format!("Kiln {i}: raku glaze.")]));
            }
        });
        while !writer.is_finished() {
            let before = messages().len();
            let said = index(root, &["kiln"]);
            seen.push((before, said, messages().len()));
        }
    });
    let all = messages();
    for (before, said, after) in seen {
        let moment = (before..=after).find(|&n| of_kiln(&all[..n]) == said);
        assert!(moment.is_some(), "of no moment: {said}");
        added += usize::from(after > before);
    }
    assert!(added > 0, "no note was added while an index was made");
}

#[test]
fn what_is_neither_a_word_nor_notes_that_there_are_is_refused() {
    let tmp = home();
    let root = tmp.path();
    let refused = |what: &str| {
        let o = memory(root, &["index", what]);
        assert_eq!((common::code(&o), stdout(&o)), (1, String::new()));
        stderr(&o)
    };
    assert_eq!(
        refused("ash glaze"),
        "'ash glaze' holds 2 words. Ask for one at a time.\n"
    );
    assert_eq!(refused("58+3"), "No notes 58+3: there are 60 notes.\n");
    assert_eq!(refused("5+0"), "No notes 5+0: there are 60 notes.\n");
    assert_eq!(
        refused("2031-05-02"),
        "'2031-05-02' holds no word: numbers, hashes and dates are not counted. Search for it: \
         ai memory grep -F 2031-05-02\n"
    );
}

/// "kilns" is a form of "kiln", but "bowls", the name of a repository, is none of "bowl".
#[test]
fn a_projects_name_is_a_form_of_no_word() {
    let tmp = Root(TempDir::new().unwrap());
    let root = tmp.path();
    let homes = Homes::at(&root.join("home"));
    let said = [
        "A bowl from the kiln.",
        "The bowls wait for two kilns.",
        "This bowl broke in the kiln.",
        "All bowls, all kilns.",
        "Peas.",
    ];
    ok(&ai(root).arg("init").output().unwrap());
    let notes = Append {
        msg: "note".into(),
        items: said
            .map(|s| Message {
                place: Place {
                    repo: "example.org/someone/Bowls".into(),
                    ..Place::default()
                },
                ..Message::new(Kind::Note, s)
            })
            .into(),
    };
    notes.apply(&Store::open(&Site(homes)).unwrap()).unwrap();

    for (word, said) in [
        ("kilns", "\nkilns: 4 notes (kiln, kilns)\n"),
        ("bowls", "\nbowls: 2 notes\n"),
    ] {
        let answer = index(root, &[word]);
        assert!(answer.contains(said), "{answer}");
    }
}
