//! `ai acp`: a harness driven through the Agent Client Protocol ([`ai_acp`]), by the adapter that speaks
//! it for that harness. `ai`'s server converses with the same harnesses ([`harnesses`]).

use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use ai_acp::{
    Agent, Error, Event, Events, Permission,
    schema::{ContentBlock, Implementation, PermissionOptionKind, SessionUpdate, StopReason},
};
use ai_server::conversations::Harnesses;
use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use clap_complete::ArgValueCandidates;

use crate::{
    error,
    harness::{Env, Harness},
    tell::tell,
    text::excerpt,
    thread::complete,
};

/// `ai acp`.
#[derive(Args, Debug)]
pub struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    #[command(
        about = "plumbing: send one message to a new session of a harness, in this directory, and print the reply as it arrives.",
        after_help = "Each tool call, and whatever else the harness tells, is a line of its own that begins with [. What is no part of the conversation, such as a new title, waits until the reply's line has ended. What the harness asks permission for is refused. The last line says why the turn ended. It exits 0 when that is end_turn: the agent was done. It does not run inside a session of a harness."
    )]
    Prompt {
        #[arg(help = "the harness, claude or codex", add = ArgValueCandidates::new(complete::harnesses))]
        harness: Harness,
        #[arg(help = "the message")]
        message: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "write every line of the protocol into a new file: after '> ' those to the harness, after '< ' those from it"
        )]
        record: Option<PathBuf>,
    },
}

impl Cli {
    /// Runs in the current directory, printing to stdout.
    pub fn exec(self) -> Result<ExitCode> {
        let Cmd::Prompt {
            harness,
            message,
            record,
        } = self.command;
        refuse_within_session(&|name| env::var(name).ok())?;
        let cwd = env::current_dir().context("Cannot read the current directory.")?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("Cannot start a runtime.")?;
        let reason = runtime.block_on(prompt(
            harness,
            &message,
            record.as_deref(),
            &cwd,
            &mut io::stdout(),
        ))?;
        Ok(match reason {
            StopReason::EndTurn => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        })
    }
}

/// A program that speaks the protocol for a harness, which it runs itself.
struct Adapter {
    program: &'static str,
    /// The variable by which it is told which program of the harness to run. Without it an adapter runs
    /// one that it brings along, which can be of another version than the user's.
    harness: &'static str,
    /// Whether the environment variable of this name changes who pays for the harness's model, or where its
    /// requests go. The user's own login pays, so the harness gets none of these.
    diverts: fn(&str) -> bool,
}

fn adapter(harness: Harness) -> Option<Adapter> {
    match harness {
        Harness::Claude => Some(Adapter {
            program: "claude-agent-acp",
            harness: "CLAUDE_CODE_EXECUTABLE",
            diverts: claude_diverts,
        }),
        Harness::Codex => Some(Adapter {
            program: "codex-acp",
            harness: "CODEX_PATH",
            diverts: codex_diverts,
        }),
        Harness::Pi => None,
    }
}

/// All of `ANTHROPIC_` but the choice of a model and `ANTHROPIC_BETAS`: keys, tokens, profiles, addresses,
/// headers, and what other providers need. Of `CLAUDE_CODE_`, other logins, those of a session or a host
/// among them, and the switches to another provider. One that comes later is more likely of this kind than not.
fn claude_diverts(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("ANTHROPIC_") {
        return !rest.contains("MODEL") && rest != "BETAS";
    }
    name.strip_prefix("CLAUDE_CODE_").is_some_and(|rest| {
        let begins = ["API_KEY_", "CUSTOM_OAUTH_", "HOST_", "OAUTH_", "SESSION_"];
        begins.iter().any(|begin| rest.starts_with(begin))
            || (rest.starts_with("USE_") && rest != "USE_POWERSHELL_TOOL")
            || (rest.starts_with("SKIP_") && rest.ends_with("_AUTH"))
            || rest == "PROVIDER_MANAGED_BY_HOST"
    })
}

/// All of `OPENAI_`, and of `CODEX_` the keys, the tokens, and the addresses. `CODEX_CONFIG`, `MODEL_PROVIDER`
/// and `DEFAULT_AUTH_REQUEST` are the adapter's own: the first two can name another provider, and the last
/// another way to sign in.
fn codex_diverts(name: &str) -> bool {
    name.starts_with("OPENAI_")
        || matches!(name, "MODEL_PROVIDER" | "DEFAULT_AUTH_REQUEST")
        || name.strip_prefix("CODEX_").is_some_and(|rest| {
            matches!(rest, "API_KEY" | "ACCESS_TOKEN" | "CONFIG")
                || rest.starts_with("APP_SERVER_LOGIN_")
                || rest.contains("_URL")
        })
}

/// What starts the adapter of `harness`, to run the harness that is installed. It gets the environment of
/// this process without what diverts the harness, and without what tells of a session around this process.
/// `path` is what an error calls the `PATH`.
fn command(harness: Harness, path: &str) -> Result<Command> {
    let Some(adapter) = adapter(harness) else {
        bail!("ai does not drive {harness} through the Agent Client Protocol.");
    };
    let Some(installed) = on_path(harness.name()) else {
        bail!("{harness} is not on {path}, and ai runs the one that is installed there.");
    };
    let Some(program) = on_path(adapter.program) else {
        bail!(
            "{} is not on {path}. It is the program through which ai drives {harness}.",
            adapter.program
        );
    };
    let mut command = Command::new(program);
    let names = env::vars_os().filter_map(|(name, _)| name.into_string().ok());
    for name in left_out(&adapter, names, &|name| env::var(name).ok()) {
        command.env_remove(name);
    }
    command.env(adapter.harness, installed);
    Ok(command)
}

/// The harnesses that `ai`'s server converses with, as its `PATH` has them each time it starts one.
pub fn harnesses() -> Harnesses {
    Harnesses::new(|name| command(name.parse()?, "the PATH of ai's server"))
}

/// The program `name`: the first file of that name on the `PATH` that may run. An entry of the `PATH` that
/// is empty or relative is passed over: it would name a folder in the directory that the harness works in,
/// and run what lies there.
fn on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

/// The variables that say who writes to the memory, beside what the harness says. A harness tells them, or
/// who started it.
const WHO: [&str; 3] = ["AI_AGENT", "AI_MODEL", "AI_SESSION"];

/// Those of the variables `names` that the harness of `adapter` does not get. `var` reads the environment.
fn left_out(adapter: &Adapter, names: impl IntoIterator<Item = String>, var: Env) -> Vec<String> {
    let harnesses = Harness::ALL.map(Harness::adapter);
    // It sets more for what it runs in a session than is known by name, and that changes from version to
    // version. Its configuration folder is the user's to choose.
    let in_claude = Harness::Claude.adapter().present(var);
    let tells_of_session = |name: &str| {
        let alone = |of: &str| (of == name).then(|| var(of)).flatten();
        WHO.contains(&name)
            || harnesses
                .iter()
                .any(|h| h.session_var() == name || h.present(&alone))
            || (in_claude && name.starts_with("CLAUDE") && name != "CLAUDE_CONFIG_DIR")
    };
    let is_left_out = |name: &String| (adapter.diverts)(name) || tells_of_session(name);
    names.into_iter().filter(is_left_out).collect()
}

/// Refuses inside a session of a harness, as `var` tells by the environment: a program in it would start or
/// drive a harness that it may not, and answer for the user what that one asks permission for.
pub(crate) fn refuse_within_session(var: Env) -> Result<()> {
    match within_session(var) {
        Some(harness) => bail!(
            "This runs inside a session of {harness}. A program there must not drive another harness, and \
             answer what it asks permission for."
        ),
        None => Ok(()),
    }
}

/// The harness of the session in which this runs, as `var` tells by the environment.
pub(crate) fn within_session(var: Env) -> Option<Harness> {
    let is_within = |h: &Harness| h.adapter().present(var) || h.adapter().session(var).is_some();
    Harness::ALL.into_iter().find(is_within)
}

/// Sends `message` to a new session of `harness` in `cwd`, writes to `out` what comes of it, and tells why
/// the turn ended.
async fn prompt(
    harness: Harness,
    message: &str,
    record: Option<&Path>,
    cwd: &Path,
    out: &mut dyn Write,
) -> Result<StopReason> {
    let mut command = command(harness, "the PATH")?;
    command.current_dir(cwd);
    let record = record
        .map(|path| {
            File::create_new(path).with_context(|| format!("Cannot create {}", path.display()))
        })
        .transpose()?;
    let client = Implementation::new("ai", env!("CARGO_PKG_VERSION"));
    let agent = Agent::start(command, client, record).await?;
    let told = converse(&agent, message, cwd, out).await;
    let stopped = agent.stop().await;
    // How the turn failed says more than how the agent ended.
    let reason = told?;
    match stopped {
        Ok(_) => {}
        Err(e @ Error::Record(_)) => return Err(e.into()),
        // It had done what it was asked, and ended before it was told to.
        Err(Error::Exited { status, .. }) if status.success() => {}
        Err(e) => tell(format!("After the turn: {}", error::line(&e.into()))),
    }
    Ok(reason)
}

async fn converse(
    agent: &Agent,
    message: &str,
    cwd: &Path,
    out: &mut dyn Write,
) -> Result<StopReason> {
    let (session, mut events) = agent.new_session(cwd, None).await?;
    let mut page = Page {
        out,
        is_open: false,
        held: Vec::new(),
    };
    page.line(&format!("[session {}]", session.id()))?;
    session.prompt(message)?;
    let ended = until_end(&mut events, &mut page).await;
    page.close()?;
    let reason = ended?;
    let name = serde_json::to_value(reason)?;
    page.line(&format!("[ended: {}]", name.as_str().unwrap_or("?")))?;
    Ok(reason)
}

/// Writes what comes to `page`, until the turn has ended, and tells why it has.
async fn until_end(events: &mut Events, page: &mut Page<'_>) -> Result<StopReason> {
    while let Some(event) = events.next().await {
        match event {
            Event::Update(told) => match &told.update {
                SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
                    ContentBlock::Text(text) => page.text(&text.text)?,
                    other => page.json("reply", other)?,
                },
                update => {
                    if matches!(
                        update,
                        SessionUpdate::ToolCall(_) | SessionUpdate::ToolCallUpdate(_)
                    ) {
                        page.close()?;
                    }
                    let mut json = serde_json::to_value(update)?;
                    let kind = json
                        .as_object_mut()
                        .and_then(|fields| fields.remove("sessionUpdate"));
                    let kind = kind.as_ref().and_then(|kind| kind.as_str());
                    page.json(kind.unwrap_or("update"), &json)?;
                }
            },
            Event::Other(message) => page.json(&message.method, &message.params)?,
            Event::Permission(question) => {
                let told = refuse(question)?;
                page.close()?;
                page.line(&told)?;
            }
            // Each question is answered as it comes, and `refuse` tells when it was too late.
            Event::Withdrawn(_) => {}
            Event::TurnEnded(answer) => return Ok(answer?.stop_reason),
        }
    }
    bail!("The session ended before its turn did.")
}

/// Refuses what `question` asks for, this once, and tells how.
fn refuse(question: Permission) -> Result<String> {
    let call = &question.request.tool_call;
    let title = call.fields.title.as_deref();
    let title = excerpt(title.unwrap_or(&call.tool_call_id.0), None);
    let no = question
        .request
        .options
        .iter()
        .find(|option| option.kind == PermissionOptionKind::RejectOnce)
        .cloned();
    let (answered, how) = match no {
        Some(no) => (
            question.choose(no.option_id),
            format!("refused, {:?}", no.name),
        ),
        None => (
            question.cancel(),
            "cancelled, as there is no option to refuse it once".into(),
        ),
    };
    let how = match answered {
        Err(Error::Withdrawn) => "no longer asked for".into(),
        answered => answered.map(|()| how)?,
    };
    Ok(format!("[permission for {title}: {how}]"))
}

/// What is printed: the reply as it is, as it comes, and lines of their own. Those of the conversation end
/// the reply's line ([`Page::close`]); the others wait until it has ended.
struct Page<'a> {
    out: &'a mut dyn Write,
    /// Whether the reply has stopped within a line.
    is_open: bool,
    /// The lines that wait until it has not.
    held: Vec<String>,
}

impl Page<'_> {
    /// A piece of the reply.
    fn text(&mut self, text: &str) -> Result<()> {
        for piece in text.split_inclusive('\n') {
            self.out.write_all(piece.as_bytes())?;
            self.is_open = !piece.ends_with('\n');
            if !self.is_open {
                self.release()?;
            }
        }
        Ok(self.out.flush()?)
    }

    /// A line of its own, now or once the reply's line has ended.
    fn line(&mut self, line: &str) -> Result<()> {
        self.held.push(line.to_owned());
        match self.is_open {
            true => Ok(()),
            false => self.release(),
        }
    }

    /// Ends the reply's line, and prints what waited for that.
    fn close(&mut self) -> Result<()> {
        if std::mem::take(&mut self.is_open) {
            writeln!(self.out)?;
        }
        self.release()
    }

    fn release(&mut self) -> Result<()> {
        for line in self.held.drain(..) {
            writeln!(self.out, "{line}")?;
        }
        Ok(self.out.flush()?)
    }

    /// The start of `value` as JSON, which tells it in full only when it is short.
    fn json(&mut self, kind: &str, value: &impl serde::Serialize) -> Result<()> {
        let json = excerpt(&serde_json::to_string(value)?, None);
        self.line(&format!("[{kind}] {json}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_harness_gets_what_the_user_chose_and_no_more() {
        let left_out = |harness: Harness, env: &[(&str, &str)]| {
            let var = |name: &str| {
                let set = env.iter().find(|(of, _)| *of == name);
                set.map(|(_, value)| value.to_string())
            };
            let names = env.iter().map(|(name, _)| name.to_string());
            left_out(&adapter(harness).unwrap(), names, &var)
        };
        let chosen = [
            ("HOME", "/h"),
            ("AI_HOME", "/h"),
            ("ANTHROPIC_MODEL", "m"),
            ("CLAUDE_CONFIG_DIR", "/c"),
            ("CLAUDE_CODE_TMPDIR", "/t"),
            ("CODEX_HOME", "/x"),
            ("HTTPS_PROXY", "p"),
        ];
        let claudes = [
            ("ANTHROPIC_API_KEY", "k"),
            ("ANTHROPIC_AUTH_TOKEN", "t"),
            ("ANTHROPIC_BASE_URL", "u"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "t"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("CLAUDE_CODE_SKIP_VERTEX_AUTH", "1"),
        ];
        let codexs = [
            ("OPENAI_API_KEY", "k"),
            ("OPENAI_BASE_URL", "u"),
            ("CODEX_API_KEY", "k"),
            ("CODEX_ACCESS_TOKEN", "t"),
            ("CODEX_REFRESH_TOKEN_URL_OVERRIDE", "u"),
            ("CODEX_CONFIG", "{}"),
            ("MODEL_PROVIDER", "p"),
        ];
        let all = [&chosen[..], &claudes, &codexs].concat();
        assert_eq!(
            left_out(Harness::Claude, &all),
            claudes.map(|(name, _)| name)
        );
        assert_eq!(left_out(Harness::Codex, &all), codexs.map(|(name, _)| name));

        let within = [
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_CHILD_SESSION", "1"),
            ("CODEX_THREAD_ID", "t"),
            ("CODEX_SANDBOX", "seatbelt"),
            ("PI_SESSION_ID", "p"),
            ("AI_AGENT", "claude-code"),
            ("AI_SESSION", "s"),
        ];
        let chosen = chosen
            .into_iter()
            .filter(|(name, _)| *name != "CLAUDE_CODE_TMPDIR");
        let all: Vec<_> = within.into_iter().chain(chosen).collect();
        assert_eq!(left_out(Harness::Codex, &all), within.map(|(name, _)| name));
    }
}
