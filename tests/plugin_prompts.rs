//! The prompt files of the Claude Code plugin, which `hooks/register.ts` reads and fills: each is
//! there, keeps the blanks its command is to fill, and has none that would reach the model as
//! written. The plugin's own tests read no file. Nothing here pins what a prompt says.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// Each file of `plugins/claude/prompts`: the blanks it must hold, and those its command fills.
const PROMPTS: &[(&str, &[&str], &[&str])] = &[
    ("catch-me-up.txt", &[], &[]),
    ("fold-pair.txt", &["{thread}"], &["{pair}", "{thread}"]),
    ("fold-thread.txt", &["{pair}"], &["{pair}", "{thread}"]),
    ("pair-brief.txt", &["{pair}"], &["{pair}", "{thread}"]),
    ("pair-critique.txt", &["{thread}"], &["{pair}", "{thread}"]),
    ("recall.txt", &["{direction}"], &["{direction}"]),
];

fn plugin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/claude")
}

/// The text of `file`, a path in the plugin's folder.
fn read(file: &str) -> String {
    fs::read_to_string(plugin().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// The blanks in `text`: `{`, then lowercase letters, `-` or `_`, then `}`.
fn blanks(text: &str) -> impl Iterator<Item = String> {
    text.split('{')
        .skip(1)
        .filter_map(|after| after.split_once('}'))
        .map(|(name, _)| name)
        .filter(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-' || c == '_')
        })
        .map(|name| format!("{{{name}}}"))
}

#[test]
fn every_prompt_a_command_reads_is_there_with_text() {
    for &(file, ..) in PROMPTS {
        let text = read(&format!("prompts/{file}"));
        assert!(!text.trim().is_empty(), "{file} is empty");
    }
}

#[test]
fn every_prompt_file_has_its_row() {
    for entry in fs::read_dir(plugin().join("prompts")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(
            !name.ends_with(".txt") || PROMPTS.iter().any(|&(file, ..)| file == name),
            "{name} has no row in PROMPTS: add one, with its blanks"
        );
    }
}

#[test]
fn every_prompt_keeps_its_blanks() {
    for &(file, keeps, _) in PROMPTS {
        let text = read(&format!("prompts/{file}"));
        for blank in keeps {
            let count = text.matches(blank).count();
            // `recall` in register.ts fills with `replace`, which takes the first `{direction}` alone.
            if file == "recall.txt" {
                assert_eq!(count, 1, "{file} must hold {blank} exactly once");
            } else {
                assert!(count > 0, "{file} has lost the blank {blank}");
            }
        }
    }
}

#[test]
fn no_prompt_holds_a_blank_its_command_leaves_unfilled() {
    for &(file, _, fills) in PROMPTS {
        for blank in blanks(&read(&format!("prompts/{file}"))) {
            assert!(
                fills.contains(&blank.as_str()),
                "{file} holds {blank}, which its command does not fill"
            );
        }
    }
}

#[test]
fn register_ts_fills_every_blank_of_the_table() {
    let code = read("hooks/register.ts");
    for &(file, keeps, _) in PROMPTS {
        for blank in keeps {
            // Quoted, as the call that fills it has it: a comment or `${direction}` does not count.
            assert!(
                code.contains(&format!("'{blank}'")),
                "hooks/register.ts no longer fills {blank}, which {file} holds"
            );
        }
    }
}
