//! Where a memory message comes from: the git repository it was written in, and the harness,
//! model and session that wrote it, read from the environment.

use std::path::Path;

use gix::bstr::ByteSlice;

use crate::{harness::Harness, memory::record::Place, summariser::Who};

/// The git repository at `cwd`: its identity, `HEAD` and branch.
pub fn place(cwd: &Path) -> Place {
    let Ok(repo) = gix::discover(cwd) else {
        return Place::default();
    };
    Place {
        repo: identity(&repo).unwrap_or_default(),
        project: String::new(),
        head: repo
            .head_id()
            .map(|id| id.to_hex_with_len(12).to_string())
            .unwrap_or_default(),
        branch: repo
            .head_name()
            .ok()
            .flatten()
            .map(|n| n.shorten().to_string())
            .unwrap_or_default(),
    }
}

fn identity(repo: &gix::Repository) -> Option<String> {
    let url = repo.config_snapshot().string("remote.origin.url");
    url.and_then(|u| owner_name(u.as_bstr())).or_else(|| {
        let root = repo.workdir().unwrap_or(repo.git_dir());
        Some(root.file_name()?.to_string_lossy().into_owned())
    })
}

fn owner_name(url: &gix::bstr::BStr) -> Option<String> {
    let url = gix::url::parse(url).ok()?;
    let path = url.path.to_str_lossy();
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.rsplit(['/', ':']).filter(|p| !p.is_empty());
    let name = parts.next()?;
    Some(format!("{}/{name}", parts.next()?))
}

/// The agent, model and session, read through `var`: `AI_AGENT`, `AI_MODEL` and `AI_SESSION`
/// when set, else what the first harness the environment names tells. The harness tells the
/// model from the session's transcript, which it looks for from `cwd`.
pub fn who(var: impl Fn(&str) -> Option<String>, cwd: &Path) -> Who {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    let agent = var("AI_AGENT").or_else(|| {
        Harness::ALL
            .into_iter()
            .find(|h| h.adapter().present(&var))
            .map(|h| agent(h).to_string())
    });
    let session = Harness::ALL
        .into_iter()
        .find_map(|h| Some((h, h.adapter().session(&var)?)));
    let model = var("AI_MODEL").or_else(|| {
        let (h, id) = session.as_ref()?;
        h.adapter().model(&h.adapter().transcript(&var, id, cwd)?)
    });
    Who {
        agent: agent.unwrap_or_default(),
        model: model.unwrap_or_default(),
        session: session
            .map(|(_, id)| id)
            .or_else(|| var("AI_SESSION"))
            .unwrap_or_default(),
    }
}

/// The name a memory message gives the agent of harness `h`.
fn agent(h: Harness) -> &'static str {
    match h {
        Harness::Claude => "claude-code",
        Harness::Codex => "codex",
    }
}

/// The agent, model and session, read from this process's environment and current folder.
pub fn env_who() -> Who {
    let cwd = std::env::current_dir().unwrap_or_default();
    who(|k| std::env::var(k).ok(), &cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(pairs: &[(&str, &str)]) -> Who {
        let var = |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        };
        who(var, Path::new("/work/app"))
    }

    #[test]
    fn agents() {
        assert_eq!(with(&[]), Who::default());
        assert_eq!(with(&[("CLAUDECODE", "1")]).agent, "claude-code");
        assert_eq!(with(&[("CODEX_SANDBOX", "seatbelt")]).agent, "codex");
        let w = with(&[
            ("CLAUDECODE", "1"),
            ("AI_AGENT", "pi"),
            ("AI_MODEL", "opus"),
            ("AI_SESSION", "s2"),
            ("CLAUDE_CODE_SESSION_ID", "s1"),
        ]);
        assert_eq!(
            (w.agent.as_str(), w.model.as_str(), w.session.as_str()),
            ("pi", "opus", "s1")
        );
        assert_eq!(
            with(&[("AI_SESSION", "s2"), ("AI_AGENT", "")]).session,
            "s2"
        );
    }

    fn write(path: &Path, lines: &[String]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
    }

    fn assistant(model: &str) -> String {
        format!(r#"{{"type":"assistant","message":{{"model":"{model}","role":"assistant"}}}}"#)
    }

    fn padding(n: usize) -> Vec<String> {
        let line = format!(
            r#"{{"type":"user","message":{{"content":"{}"}}}}"#,
            "x".repeat(1000)
        );
        vec![line; n]
    }

    #[test]
    fn claude_models() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path().to_str().unwrap();
        let mut lines = vec![assistant("claude-old"), assistant("claude-opus-5-5")];
        lines.push(assistant("<synthetic>"));
        lines.extend(padding(200));
        write(
            &home.path().join(".claude/projects/-elsewhere/s-1.jsonl"),
            &lines,
        );
        write(
            &home.path().join(".claude/projects/-other/s-2.jsonl"),
            &[r#"{"type":"user","message":{"model":"x"}}"#.into()],
        );
        let base = [("CLAUDECODE", "1"), ("HOME", h)];
        let model = |id: &str| with(&[base[0], base[1], ("CLAUDE_CODE_SESSION_ID", id)]).model;
        assert_eq!(model("s-1"), "claude-opus-5-5");
        assert_eq!(model("s-2"), "");
        assert_eq!(model("missing"), "");
        assert_eq!(model("../s-1"), "");
        for (project, answered) in [("-work-app", "here"), ("-elsewhere", "there")] {
            let path = format!(".claude/projects/{project}/s-3.jsonl");
            write(&home.path().join(path), &[assistant(answered)]);
        }
        assert_eq!(
            model("s-3"),
            "here",
            "the folder ai runs in is looked in first"
        );
        let w = with(&[
            base[0],
            base[1],
            ("CLAUDE_CODE_SESSION_ID", "s-1"),
            ("AI_MODEL", "override"),
        ]);
        assert_eq!(w.model, "override");
        let cfg = home.path().join(".claude");
        let w = with(&[
            ("CLAUDE_CONFIG_DIR", cfg.to_str().unwrap()),
            ("CLAUDE_CODE_SESSION_ID", "s-1"),
        ]);
        assert_eq!(w.model, "claude-opus-5-5");
    }

    #[test]
    fn codex_models() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path().to_str().unwrap();
        let ctx = |m: &str| format!(r#"{{"type":"turn_context","payload":{{"model":"{m}"}}}}"#);
        write(
            &home
                .path()
                .join(".codex/sessions/2026/10/05/rollout-2026-10-05T17-24-56-0a1b2c3d-1111-4222-8333-444455556666.jsonl"),
            &[ctx("gpt-a"), ctx("gpt-b")],
        );
        let id = "0a1b2c3d-1111-4222-8333-444455556666";
        let w = with(&[("HOME", h), ("CODEX_THREAD_ID", id)]);
        assert_eq!(
            (w.agent.as_str(), w.model.as_str(), w.session.as_str()),
            ("codex", "gpt-b", id)
        );
        let other = "0a1b2c3d-1111-4222-8333-444455557777";
        assert_eq!(with(&[("HOME", h), ("CODEX_THREAD_ID", other)]).model, "");
        let part = with(&[("HOME", h), ("CODEX_THREAD_ID", "444455556666")]);
        assert_eq!(part.model, "", "a part of an id finds no session");
    }

    #[test]
    fn repo_names() {
        for (url, want) in [
            ("git@github.com:acme/widget.git", Some("acme/widget")),
            ("https://github.com/acme/widget", Some("acme/widget")),
            (
                "https://gitlab.com/group/sub/widget.git/",
                Some("sub/widget"),
            ),
            ("/srv/git/widget.git", Some("git/widget")),
            ("widget", None),
        ] {
            assert_eq!(owner_name(url.into()).as_deref(), want, "{url}");
        }
    }
}
