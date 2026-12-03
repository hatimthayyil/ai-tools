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
