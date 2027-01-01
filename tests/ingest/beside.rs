//! The files that Claude Code keeps beside a session, as `ai thread ingest` archives them.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use ai_server::{
    api::{SessionFile, Span},
    client::Client,
    session_of,
};

use super::*;

/// Each version of the file `name` beside Claude Code's session `key` in the archive of `machine`; none if it
/// has none of it.
fn beside(machine: &Path, key: &str, name: &str) -> Vec<String> {
    let client = Client::new(machine).unwrap();
    let limit = Duration::from_secs(60);
    let file = SessionFile {
        session: session_of("claude", key),
        beside: Some(name.to_owned()),
    };
    let files = client.archived(file.session, limit).unwrap();
    let versions = files.into_iter().find(|its| its.file == file);
    let versions = versions.map_or(Vec::new(), |its| its.versions);
    let bytes = versions.iter().map(|version| {
        assert!(version.is_complete);
        let span = Span {
            file: file.clone(),
            version: version.number,
            from: 0,
            length: version.length,
        };
        String::from_utf8(client.archived_bytes(&span, limit).unwrap()).unwrap()
    });
    bytes.collect()
}

/// Claude Code may write over its notes of a subagent at any time, with as many bytes, and it deletes the
/// session's folder one day. A change that is missed here is then lost.
#[test]
fn what_is_beside_a_session_is_archived_again_each_time_it_changed() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let machine = root.join("moved/.ai");
    let file = root.join("s.jsonl");
    fs::write(&file, lines(&[said("1", "user", None)])).unwrap();
    for folder in ["subagents/calls", "tool-results/nested"] {
        fs::create_dir_all(root.join("s").join(folder)).unwrap();
    }
    let [notes, result, nested] = [
        "subagents/agent-x.meta.json",
        "tool-results/a.txt",
        "tool-results/nested/b c.txt",
    ];
    let path = |name: &str| root.join("s").join(name);
    for name in [notes, result, nested] {
        fs::write(path(name), "one").unwrap();
    }
    // Of a kind that is not known, and a file of a subagent, which is read.
    let others = ["any.json", "subagents/calls/any.jsonl.record"];
    for name in others {
        fs::write(path(name), "any").unwrap();
    }
    let agent = "subagents/agent-x.jsonl";
    fs::write(path(agent), lines(&[said("2", "user", Some("x"))])).unwrap();
    let read = |root: &Path| ingest(ai(root), "claude", "s", &file).output().unwrap();
    let server = Server::start(ai(root));
    common::ok(&read(root));
    for name in [notes, result, nested] {
        assert_eq!(beside(&machine, "s", name), ["one"], "{name}");
    }
    for name in others {
        assert_eq!(beside(&machine, "s", name), ["any"], "{name}");
    }
    assert!(beside(&machine, "s", agent).is_empty());
    // At once, and again once its state is relied on, with the time of its last writing set back.
    fs::write(path(notes), "two").unwrap();
    common::ok(&read(root));
    thread::sleep(Duration::from_millis(2100));
    common::ok(&read(root));
    let written = fs::metadata(path(notes)).unwrap().modified().unwrap();
    fs::write(path(notes), "six").unwrap();
    let rewritten = fs::File::options().append(true).open(path(notes)).unwrap();
    rewritten.set_modified(written).unwrap();
    // One that cannot be read does not keep the others out.
    fs::write(path(result), "two").unwrap();
    fs::set_permissions(path(result), fs::Permissions::from_mode(0o000)).unwrap();
    let failed = read(root);
    assert_eq!(common::code(&failed), 1);
    let why = common::stderr(&failed);
    assert!(why.contains("tool-results/a.txt"), "{why}");
    assert_eq!(beside(&machine, "s", notes), ["one", "two", "six"]);
    fs::set_permissions(path(result), fs::Permissions::from_mode(0o600)).unwrap();
    common::ok(&read(root));
    assert_eq!(beside(&machine, "s", result), ["one", "two"]);
    assert_eq!(beside(&machine, "s", nested), ["one"]);

    let block = |key: &str, begin: char| {
        let archive = ai_server::archive_path(&machine);
        let blocks = fs::read_dir(archive.join(session_of("claude", key).to_string()));
        let mut blocks = blocks.unwrap().map(|file| file.unwrap().path());
        let is_it = |path: &PathBuf| {
            let name = path.file_name().unwrap().to_str().unwrap();
            name.starts_with(begin)
        };
        blocks.find(is_it).unwrap()
    };
    // The server fails at the file of the subagent, as the start of it is damaged in the archive. That keeps
    // out nothing else, as it would each time until the folder is deleted.
    let start = block("s/subagents/agent-x", 's');
    let whole = fs::read(&start).unwrap();
    fs::write(&start, "").unwrap();
    let more = ["2", "3"].map(|id| said(id, "user", Some("x")));
    fs::write(path(agent), lines(&more)).unwrap();
    fs::write(path(others[0]), "new").unwrap();
    let failed = read(root);
    assert_eq!(common::code(&failed), 1);
    let why = common::stderr(&failed);
    assert!(why.contains("The server answered 500"), "{why}");
    assert_eq!(beside(&machine, "s", others[0]), ["any", "new"]);
    fs::write(&start, whole).unwrap();
    common::ok(&read(root));

    // What the archive has of one is damaged, which the server finds as it starts. The file is as it was.
    drop(server);
    let block = block("s", 'b');
    let whole = fs::read(&block).unwrap();
    fs::write(&block, "").unwrap();
    let server = Server::start(ai(root));
    let end = Instant::now() + Duration::from_secs(60);
    let status = || ai(root).args(["server", "status"]).output().unwrap();
    while !common::ok(&status()).contains("is damaged") {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(50));
    }
    let again = read(root);
    assert_eq!(common::code(&again), 1);
    let why = common::stderr(&again);
    assert!(why.contains("b c.txt was archived again"), "{why}");
    common::ok(&read(root));
    fs::write(&block, whole).unwrap();
    assert_eq!(beside(&machine, "s", nested), ["one", "one"]);

    // A store that lacks them, as one that was brought back from before, while what was seen of them stays.
    drop(server);
    let lost = root.join("lost");
    fs::rename(&machine, &lost).unwrap();
    fs::create_dir(&machine).unwrap();
    fs::rename(lost.join("ingest"), machine.join("ingest")).unwrap();
    let _server = Server::start(ai(root));
    common::ok(&read(root));
    assert_eq!(beside(&machine, "s", notes), ["six"]);
    assert_eq!(beside(&machine, "s", nested), ["one"]);
}

/// Else they would be under a session that they are not of, or a file of the user's would be in the archive.
#[test]
fn what_a_session_links_to_is_archived_beside_the_session_that_has_it_and_nothing_else_is() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    let machine = root.join("moved/.ai");
    let project = root.join("project");
    for folder in ["before/subagents", "after/subagents", "after/tool-results"] {
        fs::create_dir_all(project.join(folder)).unwrap();
    }
    // The own file of `before` is gone, so that the store has no session of it.
    let agent = lines(&[said("1", "user", Some("x"))]);
    fs::write(project.join("before/subagents/agent-x.jsonl"), agent).unwrap();
    let notes = "subagents/agent-x.meta.json";
    fs::write(project.join("before").join(notes), "notes").unwrap();
    for name in ["agent-x.jsonl", "agent-x.meta.json"] {
        let [of, link] =
            ["before", "after"].map(|its| project.join(its).join("subagents").join(name));
        symlink(of, link).unwrap();
    }
    let own = project.join("after/tool-results");
    fs::write(own.join("own.txt"), "own").unwrap();
    symlink(&own, own.join("round")).unwrap();
    let file = project.join("after.jsonl");
    fs::write(&file, lines(&[said("2", "user", None)])).unwrap();
    common::ok(&ingest(ai(root), "claude", "after", &file).output().unwrap());
    assert_eq!(beside(&machine, "before", notes), ["notes"]);
    assert!(beside(&machine, "after", notes).is_empty());
    assert_eq!(beside(&machine, "after", "tool-results/own.txt"), ["own"]);

    fs::write(root.join("secret"), "secret").unwrap();
    symlink(root.join("secret"), own.join("secret.txt")).unwrap();
    symlink(root, own.join("all")).unwrap();
    // What the harness keeps beside the folders of sessions is of none of them.
    fs::create_dir(project.join("memory")).unwrap();
    fs::write(project.join("memory/note.md"), "secret").unwrap();
    symlink(project.join("memory/note.md"), own.join("note.md")).unwrap();
    // A subagent's file that is linked from another folder brings nothing that is beside it there.
    let elsewhere = root.join("other/elsewhere");
    for folder in ["subagents", "tool-results"] {
        fs::create_dir_all(elsewhere.join(folder)).unwrap();
    }
    let agent = elsewhere.join("subagents/agent-y.jsonl");
    fs::write(&agent, lines(&[said("3", "user", Some("y"))])).unwrap();
    symlink(&agent, project.join("after/subagents/agent-y.jsonl")).unwrap();
    for name in ["subagents/agent-y.meta.json", "tool-results/theirs.txt"] {
        fs::write(elsewhere.join(name), "secret").unwrap();
    }
    fs::write(
        elsewhere.with_extension("jsonl"),
        lines(&[said("4", "user", None)]),
    )
    .unwrap();
    let passed = ingest(ai(root), "claude", "after", &file).output().unwrap();
    assert_eq!(common::code(&passed), 1);
    let why = common::stderr(&passed);
    for name in ["secret.txt", "all", "note.md", "other/elsewhere"] {
        assert!(why.contains(&format!("{name} was not archived")), "{why}");
    }
    let client = Client::new(&machine).unwrap();
    for (key, count) in [("after", 2), ("elsewhere", 1)] {
        let files = client.archived(session_of("claude", key), Duration::from_secs(60));
        assert_eq!(files.unwrap().len(), count, "{key}");
    }
}
