//! The help of `ai` and of every subcommand, each found in the list of commands of its parent's
//! help.

use tempfile::TempDir;

mod common;

/// The subcommands that `help` lists under `Commands:`, but `help` itself.
fn subcommands(help: &str) -> Vec<String> {
    let Some((_, list)) = help.split_once("\nCommands:\n") else {
        return Vec::new();
    };
    list.lines()
        .take_while(|l| l.starts_with("  "))
        .filter(|l| !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .map(String::from)
        .collect()
}

#[test]
fn every_command_has_its_help() {
    let tmp = TempDir::new().unwrap();
    let mut todo = vec![vec!["ai".to_string()]];
    let mut seen = 0;
    while let Some(path) = todo.pop() {
        let o = common::ai(tmp.path())
            .args(&path[1..])
            .arg("--help")
            .output()
            .unwrap();
        let help = common::ok(&o);
        for c in subcommands(&help) {
            todo.push([path.clone(), vec![c]].concat());
        }
        insta::assert_snapshot!(path.join("-"), help);
        seen += 1;
    }
    assert!(seen > 40, "only {seen} helps");
}

/// `--version` gives the package's version, then the commit and its date when the build set
/// them; `-V` gives the package's version alone.
#[test]
fn version_long_and_short() {
    let tmp = TempDir::new().unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let long = common::ok(&common::ai(tmp.path()).arg("--version").output().unwrap());
    assert!(long.starts_with(&format!("ai {version}")), "{long}");
    let short = common::ok(&common::ai(tmp.path()).arg("-V").output().unwrap());
    assert_eq!(short, format!("ai {version}\n"));
}

/// `--notices` prints THIRD-PARTY-NOTICES.txt as it is, where `ai` was never set up.
#[test]
fn notices_need_no_setup() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("home")).unwrap();
    let o = common::ai(tmp.path()).arg("--notices").output().unwrap();
    assert_eq!(common::ok(&o), include_str!("../THIRD-PARTY-NOTICES.txt"));
}

/// Help written to a pipe is plain: no escape byte, though help is coloured on a terminal.
#[test]
fn help_to_a_pipe_is_plain() {
    let tmp = TempDir::new().unwrap();
    let o = common::ai(tmp.path()).arg("--help").output().unwrap();
    let help = common::ok(&o);
    assert!(!help.contains('\x1b'), "{help:?}");
}
