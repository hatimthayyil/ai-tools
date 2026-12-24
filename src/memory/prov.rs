//! Where a memory message comes from: the git repository it was written in, and the harness,
//! model and session that wrote it, read from the environment.

use std::path::Path;

use gix::bstr::ByteSlice;

use crate::{
    harness::{self, Harness, Several},
    memory::record::Place,
    summariser::Who,
};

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

/// What the environment tells of who runs a command.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    /// The agent, model and session; each empty when untold.
    pub who: Who,
    /// Why none of the three is told, when the environment names a session of more than one
    /// harness.
    pub several: Option<Several>,
}

/// The agent, model and session, read through `var`. The agent and the model are `AI_AGENT` and
/// `AI_MODEL` when set, else what the harness of the session the environment names tells
/// ([`harness::detect`]). The session is that session, and `AI_SESSION` only while the
/// environment names none. While it names no session, the agent is the one harness whose
/// variables are set, and none when those of two are. The harness tells the model from the
/// session's transcript, which it looks for from `cwd`.
///
/// When the environment names a session of more than one harness, nothing tells which of them
/// runs the command, so none of the three is told, and [`Told::several`] says why. `AI_AGENT`
/// does not settle it: Claude Code sets it in the commands it runs, as it sets its session, so a
/// session started inside one of its own inherits both.
pub fn who(var: impl Fn(&str) -> Option<String>, cwd: &Path) -> Told {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    let session = match harness::detect(&var) {
        Ok(session) => session,
        Err(several) => {
            return Told {
                who: Who::default(),
                several: Some(several),
            };
        }
    };
    let harness = match &session {
        Some((h, _)) => Some(*h),
        None => {
            let mut present = Harness::ALL
                .into_iter()
                .filter(|h| h.adapter().present(&var));
            match (present.next(), present.next()) {
                (Some(h), None) => Some(h),
                _ => None,
            }
        }
    };
    let agent = var("AI_AGENT").or_else(|| harness.map(|h| agent(h).to_string()));
    let model = var("AI_MODEL").or_else(|| {
        let (h, id) = session.as_ref()?;
        h.adapter().model(&h.adapter().transcript(&var, id, cwd)?)
    });
    let who = Who {
        agent: agent.unwrap_or_default(),
        model: model.unwrap_or_default(),
        session: session
            .map(|(_, id)| id)
            .or_else(|| var("AI_SESSION"))
            .unwrap_or_default(),
    };
    Told { who, several: None }
}

/// The name a memory message gives the agent of harness `h`.
fn agent(h: Harness) -> &'static str {
    match h {
        Harness::Claude => "claude-code",
        Harness::Codex => "codex",
        Harness::Pi => "pi",
    }
}

/// What this process's environment tells of who runs it, its model looked for from the current
/// folder.
pub fn env_who() -> Told {
    let cwd = std::env::current_dir().unwrap_or_default();
    who(|k| std::env::var(k).ok(), &cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(pairs: &[(&str, &str)]) -> Told {
        told_in("/work/app", pairs)
    }

    /// What `pairs` tell a command run in the folder `cwd`.
    fn told_in(cwd: &str, pairs: &[(&str, &str)]) -> Told {
        let var = |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        };
        who(var, Path::new(cwd))
    }

    fn with(pairs: &[(&str, &str)]) -> Who {
        let told = told(pairs);
        assert_eq!(told.several, None);
        told.who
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

    #[test]
    fn the_agent_is_the_harness_of_the_one_session_named() {
        let claude = ("CLAUDE_CODE_SESSION_ID", "s-1");
        let codex = ("CODEX_THREAD_ID", "c-1");
        assert_eq!(with(&[claude]).agent, "claude-code", "without CLAUDECODE");
        let w = with(&[("CLAUDECODE", "1"), codex]);
        assert_eq!((w.agent.as_str(), w.session.as_str()), ("codex", "c-1"));
        let markers = with(&[("CLAUDECODE", "1"), ("CODEX_SANDBOX", "seatbelt")]);
        assert_eq!(markers, Who::default(), "two harnesses and no session");
    }

    #[test]
    fn a_session_of_two_harnesses_tells_no_agent_model_or_session() {
        let both = [
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_SESSION_ID", "s-1"),
            ("CODEX_THREAD_ID", "c-1"),
        ];
        let t = told(&both);
        assert_eq!(t.who, Who::default());
        let several = t.several.expect("it says why");
        assert_eq!(several.harnesses(), [Harness::Claude, Harness::Codex]);
        let set = [
            ("AI_AGENT", "claude-code_2-1-346_agent"),
            ("AI_MODEL", "opus"),
            ("AI_SESSION", "s2"),
        ];
        let t = told(&[&both[..], &set].concat());
        assert_eq!(
            t.who,
            Who::default(),
            "AI_AGENT is inherited as the ids are"
        );
        assert!(t.several.is_some());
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
        // Both folders hold s-3: whichever of them is listed first, the other is found only from
        // the folder ai runs in.
        for (cwd, answered) in [("/work/app", "here"), ("/elsewhere", "there")] {
            let w = told_in(cwd, &[base[0], base[1], ("CLAUDE_CODE_SESSION_ID", "s-3")]).who;
            assert_eq!(
                w.model, answered,
                "the folder ai runs in is looked in first"
            );
        }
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

    /// In a command Pi's model runs, Pi names the session and the agent; in one the user runs
    /// with `!`, only the agent.
    #[test]
    fn pi_models() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path().to_str().unwrap();
        let answer = |m: &str| {
            format!(r#"{{"type":"message","message":{{"role":"assistant","model":"{m}"}}}}"#)
        };
        let id = "019d1e7c-5a00-7000-8000-00000000a1f0";
        write(
            &home.path().join(format!(
                ".pi/agent/sessions/--work-app--/2026-12-14T10-00-00-000Z_{id}.jsonl"
            )),
            &[answer("model-a"), answer("model-b")],
        );
        let shell = [("HOME", h), ("PI_CODING_AGENT", "true"), ("AI_AGENT", "pi")];
        let w = with(&[&shell[..], &[("PI_SESSION_ID", id)]].concat());
        assert_eq!(
            (w.agent.as_str(), w.model.as_str(), w.session.as_str()),
            ("pi", "model-b", id)
        );
        let w = with(&[("HOME", h), ("PI_CODING_AGENT", "true")]);
        assert_eq!((w.agent.as_str(), w.session.as_str()), ("pi", ""));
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
