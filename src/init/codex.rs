//! The step of `ai init` for Codex: the rules that let it run commands of ai outside its sandbox. They loosen
//! a safety setting of another program, so they are written only once the user has seen them and agreed.

use std::{
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use super::within;
use crate::{
    acp, command, error,
    file::{self, AtPath, pretty},
    harness::codex::rules,
    server,
    settings_file::{FILE, Homes},
};

/// Shows the user a text, then asks whether they agree to what it says, with a question of one line.
pub(super) type Agree<'a> = &'a dyn Fn(&str, &str) -> Result<bool>;

/// How long Codex may take to read the rules.
const CHECK: Duration = Duration::from_secs(20);

/// The rules that this ai offers.
struct Rules {
    /// Their file, links to its folder followed.
    path: PathBuf,
    /// The path of ai that they name, with no link in it.
    program: String,
    text: String,
    /// What Codex's sandbox must not be able to write while they hold, for the user.
    warning: String,
}

/// Offers the rules, where Codex is installed, and writes them if the user agrees: the step's line, which
/// also tells why nothing is offered. It is an error only if what the user agreed to cannot be written.
pub(super) fn step(homes: &Homes, cwd: &Path, agree: Option<Agree>) -> Result<String> {
    match rules(homes, cwd) {
        Ok(rules) => offer(&rules, agree, &check),
        Err(why) => Ok(not_offered(&why)),
    }
}

fn not_offered(why: &anyhow::Error) -> String {
    format!("Codex: no rules are offered. {}", error::line(why))
}

/// The rules for the `ai` that is installed, or why none can be offered here.
fn rules(homes: &Homes, cwd: &Path) -> Result<Rules> {
    if let Some(harness) = acp::within_session(&|name| env::var(name).ok()) {
        bail!(
            "This runs in a session of {harness}, and only you can agree to them. Run ai init on a terminal \
             outside any session of a harness."
        );
    }
    let program = program(homes, cwd)?;
    Ok(Rules {
        path: rules::file()?,
        text: rules::text(&program),
        warning: warning(homes, Path::new(&program)),
        program,
    })
}

/// The path of the installed `ai` that the rules name, every link followed, as each link on the way is a place
/// to put another program. A file in a build folder or in the project at or above `cwd` will not do, as Codex
/// writes those as it works, nor one in a [temporary folder](temporary). Any other that the user can write is told of by [`warning`].
fn program(homes: &Homes, cwd: &Path) -> Result<String> {
    let project = project(homes, cwd);
    let is_kept = |ai: &PathBuf| {
        !ai.iter().any(|part| part == "target")
            && !project.is_some_and(|project| within(ai, project))
    };
    let installed = server::installed()?.into_iter();
    let (passing, lasting): (Vec<_>, Vec<_>) = installed
        .filter_map(|ai| fs::canonicalize(ai).ok())
        .partition(|ai| temporary().any(|folder| ai.starts_with(folder)));
    let Some(ai) = lasting.into_iter().find(is_kept) else {
        if let Some(ai) = passing.first() {
            bail!(
                "This ai, {}, is in a temporary folder, where the sandbox of any session of Codex may write: a \
                 session could put another program there and run it outside the sandbox.",
                ai.display()
            );
        }
        bail!(
            "They name ai by the full path of its installed program, and this ai, {}, has none on PATH that is \
             outside this project, a build folder and Nix's store.",
            pretty(&env::current_exe().context("Cannot find this program.")?)
        );
    };
    // Codex takes no quoted or escaped word for the name of a command.
    let is_plain = |c: char| c.is_alphanumeric() || "/._-+@:%,".contains(c);
    match ai.to_str().filter(|ai| ai.chars().all(is_plain)) {
        Some(ai) => Ok(ai.to_owned()),
        None => bail!(
            "They name ai by its full path, and a command line would have to quote this one, which Codex's \
             rules do not match: {}",
            ai.display()
        ),
    }
}

/// The temporary folders that Codex lets its sandbox write in every session, unless its settings say otherwise:
/// `/tmp` and `TMPDIR`, links followed.
fn temporary() -> impl Iterator<Item = PathBuf> {
    [Some("/tmp".into()), env::var_os("TMPDIR")]
        .into_iter()
        .flatten()
        .filter(|folder| !folder.is_empty())
        .filter_map(|folder| fs::canonicalize(folder).ok())
}

/// What the user is told that Codex's sandbox must not be able to write while the rules name the `ai` at
/// `program`: that file, where the user can write it or a folder above it, and what `ai memory note` has ai's
/// server run.
fn warning(homes: &Homes, program: &Path) -> String {
    let ours = pretty(&homes.machine);
    let server = format!(
        "Codex's sandbox must not be able to write {ours}: after a note, ai's server may run a command that \
         {ours}/ai.toml names, to have summaries written. Nor may it write the claude that the server runs for \
         them, or a folder on the server's PATH. So do not start Codex in your home folder, or above it, with a \
         sandbox that lets it write there."
    );
    // The last of them is the uppermost.
    match program.ancestors().filter(|p| is_writable(p)).last() {
        None => server,
        Some(top) => format!(
            "You can write where this ai is, so Codex's sandbox must not: neither {program}, nor a folder that \
             holds it, from {top} down. A session of Codex started in one of these, or above them, could put \
             another program at that path and run it outside the sandbox.\n\n{server}",
            program = program.display(),
            top = top.display(),
        ),
    }
}

/// Whether the user can write at `path`, or can allow themselves to, as the owner can.
fn is_writable(path: &Path) -> bool {
    // SAFETY: geteuid only returns a number.
    let user = unsafe { libc::geteuid() };
    rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
        || fs::metadata(path).is_ok_and(|found| found.uid() == user)
}

/// The folder that Codex may write in where it works in `cwd`: the top of the checkout or the project that
/// holds it, else `cwd`. The user's home is none, nor is what holds it.
fn project<'a>(homes: &Homes, cwd: &'a Path) -> Option<&'a Path> {
    cwd.ancestors()
        .take_while(|dir| !homes.home.starts_with(dir))
        .find(|dir| dir.join(".git").exists() || dir.join(FILE).is_file())
        .or((!homes.home.starts_with(cwd)).then_some(cwd))
}

/// Offers `rules`, unless their file holds them, and only once `check` has found that Codex reads them.
fn offer(
    rules: &Rules,
    agree: Option<Agree>,
    check: &dyn Fn(&Rules) -> Result<()>,
) -> Result<String> {
    let Rules {
        path,
        text,
        warning,
        ..
    } = rules;
    let at = pretty(path);
    if path.is_symlink() {
        return Ok(format!(
            "Codex: {at} is a link, where Codex reads no rules; left as it is."
        ));
    }
    let held = match fs::read(path) {
        Ok(held) => Some(held),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Ok(not_offered(&Err::<(), _>(e).at(path).unwrap_err())),
    };
    if held.as_deref() == Some(text.as_bytes()) {
        return Ok(format!("Codex: ai's rules are in {at} already."));
    }
    let Some(agree) = agree else {
        return Ok(format!(
            "Codex: {at} is not written, as there is no terminal to show you its rules and ask on. Run ai \
             init on one."
        ));
    };
    if let Err(why) = check(rules) {
        return Ok(not_offered(&why));
    }
    let (now, question) = match held {
        None => (
            format!("These rules let some of them through. They go in {at}, a new file:"),
            format!("Write these rules to {at}?"),
        ),
        Some(_) => (
            format!("{at} holds something else than the rules of this ai for that, which are:"),
            format!("Replace {at} with these rules?"),
        ),
    };
    let shown = format!(
        "Codex's sandbox blocks the connection to ai's server, so commands of ai fail in a Codex session. {now}\n\n\
         {text}\n\
         With them, Codex runs these commands outside its sandbox, without asking you, with your full rights and \
         whatever arguments it gives them, where a command line names ai by this path. It ignores such rules for \
         some models. Codex can then read your whole memory and your threads, and add notes to the memory. Every \
         agent that reads the memory reads those notes. An update of ai that changes its path leaves these rules \
         to the older ai: run ai init again then.\n\n\
         {warning}\n"
    );
    if !agree(&shown, &question)? {
        return Ok(format!("Codex: {at} is not written."));
    }
    write(path, text).context("Cannot write Codex's rules")?;
    Ok(format!(
        "Codex: rules written to {at}. Codex reads them as a session starts."
    ))
}

/// Writes `text` at `path`, making its folder if that is missing, but not the home that holds it.
fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(folder) = path.parent()
        && !folder.exists()
    {
        fs::create_dir(folder).at(folder)?;
    }
    file::replace(path, text.as_bytes())
}

/// Has the installed Codex read `rules` in a temporary folder, which is also its home meanwhile: one file of
/// rules that it cannot read would take the user's own rules away too.
fn check(rules: &Rules) -> Result<()> {
    let codex = super::programs("codex")
        .find(|codex| codex.is_absolute())
        .context("No codex is at an absolute path on PATH to check them with.")?;
    let folder = tempfile::tempdir().context("Cannot make a temporary folder")?;
    let file = folder.path().join("ai.rules");
    fs::write(&file, &rules.text).at(&file)?;
    let mut check = Command::new(&codex);
    check
        .args(["execpolicy", "check", "--rules"])
        .arg(&file)
        .args(["--", &rules.program, "view"])
        .current_dir(folder.path())
        .env("CODEX_HOME", folder.path())
        .stderr(Stdio::piped());
    let output = command::output(&mut check, CHECK)
        .with_context(|| format!("Cannot run {}", pretty(&codex)))?
        .with_context(|| {
            format!(
                "{} did not say within {} seconds whether it can read them.",
                pretty(&codex),
                CHECK.as_secs()
            )
        })?;
    let said: Option<Value> = serde_json::from_slice(&output.stdout).ok();
    let is_allowed = said.is_some_and(|said| said["decision"] == "allow");
    match output.status.success() && is_allowed {
        true => Ok(()),
        false => Err(
            anyhow!("{}", String::from_utf8_lossy(&output.stderr).trim())
                .context(format!("{} cannot read them", pretty(&codex))),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use tempfile::TempDir;

    use super::*;

    /// A Codex home whose rules folder holds the user's own rules, and the rules of an `ai` for it.
    fn codex() -> (TempDir, Rules) {
        let home = TempDir::new().unwrap();
        fs::create_dir(home.path().join("rules")).unwrap();
        fs::write(home.path().join("rules/default.rules"), "# mine\n").unwrap();
        let rules = Rules {
            path: home.path().join("rules/ai.rules"),
            program: "/bin/ai".into(),
            text: rules::text("/bin/ai"),
            warning: "Mind the path.".into(),
        };
        (home, rules)
    }

    /// What is offered to a user who answers `answer`, by a Codex that reads the rules.
    fn answered(rules: &Rules, answer: bool) -> String {
        offer(rules, Some(&|_, _| Ok(answer)), &|_| Ok(())).unwrap()
    }

    /// The names of the files in the rules folder of `home`.
    fn rules_in(home: &TempDir) -> Vec<String> {
        let names = fs::read_dir(home.path().join("rules")).unwrap();
        let mut names: Vec<String> = names
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn codexs_rules_are_written_once_shown_and_agreed_to() {
        let (home, rules) = codex();
        let shown = RefCell::new(String::new());
        let no = |text: &str, _: &str| {
            shown.replace(text.to_owned());
            Ok(false)
        };
        let line = offer(&rules, Some(&no), &|_| Ok(())).unwrap();
        assert!(line.ends_with("is not written."), "{line}");
        for said in [&rules.text, &rules.warning] {
            assert!(shown.borrow().contains(said), "{}", shown.borrow());
        }
        assert_eq!(rules_in(&home), ["default.rules"]);

        answered(&rules, true);
        assert_eq!(fs::read_to_string(&rules.path).unwrap(), rules.text);
        assert_eq!(rules_in(&home), ["ai.rules", "default.rules"]);
        let mine = home.path().join("rules/default.rules");
        assert_eq!(fs::read_to_string(mine).unwrap(), "# mine\n");

        let asked = |_: &str, _: &str| -> Result<bool> { panic!("asked again") };
        let line = offer(&rules, Some(&asked), &|_| Ok(())).unwrap();
        assert!(line.ends_with("already."), "{line}");
    }

    #[test]
    fn other_rules_in_ais_file_are_replaced_only_once_agreed_to() {
        let (_home, rules) = codex();
        let held = || fs::read_to_string(&rules.path).unwrap();
        fs::write(&rules.path, "# older\n").unwrap();
        offer(&rules, None, &|_| Ok(())).unwrap();
        answered(&rules, false);
        assert_eq!(held(), "# older\n");
        answered(&rules, true);
        assert_eq!(held(), rules.text);
    }

    #[test]
    fn a_link_at_ais_file_is_left_alone() {
        let (home, rules) = codex();
        let other = home.path().join("other");
        fs::write(&other, "# theirs\n").unwrap();
        std::os::unix::fs::symlink(&other, &rules.path).unwrap();
        answered(&rules, true);
        assert!(rules.path.is_symlink());
        assert_eq!(fs::read_to_string(&other).unwrap(), "# theirs\n");
    }
}
