//! The `ai rule` command.

use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    process::ExitCode,
};

use anyhow::{Error, Result, anyhow, bail};
use clap::{
    Args, Parser, Subcommand,
    builder::{PossibleValuesParser, TypedValueParser},
};

use crate::{
    rule::{
        book::{Book, BookFile, HUKMS, hukm_name, hukm_named},
        hook,
        logic::{
            Hukm, Refusal, Rule, RuleBook, add_rule, change_rule, remove_rule, rules_on,
            set_patterns,
        },
    },
    settings_file::Homes,
    text::{flat, word},
};

#[derive(Parser, Debug)]
#[command(
    name = "rule",
    about = "The rule book that you and your agents keep.",
    after_help = "The book is ~/ai/rule/book.toml, which you may also edit by hand; a hand edit is \
                  committed with the next change that a command makes. In Claude Code, the ai plugin \
                  shows an agent the rules on the acts of a Bash command, beside the command's \
                  result. It stops nothing."
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    #[command(about = "print the rules by act, with each act's patterns (the default).")]
    View,
    #[command(about = "enter a rule under a new name.")]
    Add(Add),
    #[command(about = "change the fields you give of a rule.")]
    Change {
        #[arg(help = "the rule's name")]
        name: String,
        #[command(flatten)]
        fields: Fields,
    },
    #[command(about = "take a rule out of the book.")]
    Remove {
        #[arg(help = "the rule's name")]
        name: String,
    },
    #[command(
        about = "set the patterns that identify an act in a Bash command, in place of those it has."
    )]
    Act {
        #[arg(help = "the act, as the rules name it")]
        act: String,
        #[arg(
            value_name = "PATTERN",
            required_unless_present = "none",
            conflicts_with = "none",
            help = "the first words of a command, quoted as one argument: ai rule act commit \"but commit\" \"git commit\""
        )]
        patterns: Vec<String>,
        #[arg(long, help = "leave the act with no pattern")]
        none: bool,
    },
    #[command(
        hide = true,
        about = "plumbing: answer a harness's hook with the rules on what a tool call does."
    )]
    Hook {
        // Any text: clap ends `ai` with code 2 on a value it refuses, which stops the call.
        #[arg(help = "the harness whose hook runs it")]
        harness: String,
    },
}

#[derive(Args, Debug)]
struct Add {
    #[arg(help = "a name that no rule in the book has")]
    name: String,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "what the agent is about to do"
    )]
    act: String,
    #[arg(long, value_parser = hukms(), help = "how binding the rule is")]
    hukm: Hukm,
    #[arg(long, allow_hyphen_values = true, help = "the rule in plain words")]
    says: String,
    #[arg(long, allow_hyphen_values = true, help = "a condition that must hold")]
    shart: Option<String>,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "something that stops the rule"
    )]
    mani: Option<String>,
    #[arg(long, allow_hyphen_values = true, help = "the reason")]
    hikma: Option<String>,
}

/// The fields of a rule to change, of which there must be one.
#[derive(Args, Debug)]
#[group(required = true, multiple = true)]
struct Fields {
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "what the agent is about to do"
    )]
    act: Option<String>,
    #[arg(long, value_parser = hukms(), help = "how binding the rule is")]
    hukm: Option<Hukm>,
    #[arg(long, allow_hyphen_values = true, help = "the rule in plain words")]
    says: Option<String>,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "a condition that must hold; \"\" for none"
    )]
    shart: Option<String>,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "something that stops the rule; \"\" for none"
    )]
    mani: Option<String>,
    #[arg(long, allow_hyphen_values = true, help = "the reason; \"\" for none")]
    hikma: Option<String>,
}

/// Reads a hukm by its name in [`HUKMS`].
fn hukms() -> impl TypedValueParser<Value = Hukm> {
    PossibleValuesParser::new(HUKMS.map(|(name, _)| name))
        .try_map(|name| hukm_named(&name).ok_or_else(|| format!("no hukm is named {name}")))
}

impl Cli {
    /// Runs on the user's book, printing to stdout.
    pub fn exec(self) -> Result<ExitCode> {
        let file = || Homes::user().map(|homes| BookFile::of(&homes));
        let out = &mut io::stdout().lock();
        match self.command.unwrap_or(Command::View) {
            Command::Hook { harness } => answer_hook(&harness, out),
            Command::View => view(&file()?.read()?, out)?,
            Command::Add(a) => add(&file()?, out, a)?,
            Command::Change { name, fields } => change(&file()?, out, name.trim(), fields)?,
            Command::Remove { name } => remove(&file()?, out, name.trim())?,
            Command::Act { act, patterns, .. } => set_act(&file()?, out, act.trim(), &patterns)?,
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// Answers the hook input on stdin. Nothing here is an error, since a harness may stop the call
/// when its hook fails: input that cannot be read is answered as input that is not the hook's.
fn answer_hook(harness: &str, out: &mut dyn Write) {
    let mut input = Vec::new();
    let _ = io::stdin().lock().read_to_end(&mut input);
    let _ = out.write_all(hook::answer(harness, Homes::user(), &input).as_bytes());
}

/// `text` trimmed, "" for none.
fn trimmed(text: Option<String>) -> String {
    text.unwrap_or_default().trim().into()
}

/// The error of an operation on the rule `name`, given as `rule`, that the logic refused.
fn refused(refusal: Refusal, name: &str, rule: &Rule) -> Error {
    match refusal {
        Refusal::RuleIsInvalid if name.is_empty() => anyhow!("The rule's name is empty."),
        Refusal::RuleIsInvalid if rule.act.is_empty() => anyhow!("The rule's act is empty."),
        Refusal::RuleIsInvalid => anyhow!("The rule says nothing: --says is empty."),
        Refusal::NameIsTaken => anyhow!(
            "A rule named '{}' is in the book already. Change it with: ai rule change {}",
            flat(name),
            word(name)
        ),
        Refusal::NameIsAbsent => absent(name),
    }
}

fn absent(name: &str) -> Error {
    anyhow!(
        "No rule is named '{}'. The names are in: ai rule view",
        flat(name)
    )
}

fn add(file: &BookFile, out: &mut dyn Write, a: Add) -> Result<()> {
    let name = a.name.trim();
    let rule = Rule {
        act: a.act.trim().into(),
        hukm: a.hukm,
        says: a.says.trim().into(),
        shart: trimmed(a.shart),
        mani: trimmed(a.mani),
        hikma: trimmed(a.hikma),
    };
    let act = flat(&rule.act);
    let already = file.change(&format!("add {}", flat(name)), |book| {
        let already = rules_on(&book.rules, &rule.act);
        add_rule(&mut book.rules, name, rule.clone()).map_err(|r| refused(r, name, &rule))?;
        Ok(already)
    })?;
    writeln!(out, "Added {}.", flat(name))?;
    if !already.is_empty() {
        writeln!(out, "Already on {act}:")?;
        print_rules(&already, out)?;
    }
    Ok(())
}

fn change(file: &BookFile, out: &mut dyn Write, name: &str, fields: Fields) -> Result<()> {
    file.change(&format!("change {}", flat(name)), |book| {
        let mut rule = book.rules.get(name).ok_or_else(|| absent(name))?.clone();
        rule.hukm = fields.hukm.unwrap_or(rule.hukm);
        for (field, given) in [
            (&mut rule.act, fields.act),
            (&mut rule.says, fields.says),
            (&mut rule.shart, fields.shart),
            (&mut rule.mani, fields.mani),
            (&mut rule.hikma, fields.hikma),
        ] {
            if let Some(given) = given {
                *field = given.trim().into();
            }
        }
        change_rule(&mut book.rules, name, rule.clone()).map_err(|r| refused(r, name, &rule))
    })?;
    writeln!(out, "Changed {}.", flat(name))?;
    Ok(())
}

fn remove(file: &BookFile, out: &mut dyn Write, name: &str) -> Result<()> {
    file.change(&format!("remove {}", flat(name)), |book| {
        remove_rule(&mut book.rules, name).map_err(|_| absent(name))
    })?;
    writeln!(out, "Removed {}.", flat(name))?;
    Ok(())
}

fn set_act(file: &BookFile, out: &mut dyn Write, act: &str, given: &[String]) -> Result<()> {
    if act.is_empty() {
        bail!("The act's name is empty.");
    }
    let patterns: BTreeSet<String> = given
        .iter()
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    if patterns.contains("") {
        bail!("A pattern is empty.");
    }
    let act_shown = flat(act);
    file.change(&format!("set the patterns of {act_shown}"), |book| {
        set_patterns(&mut book.acts, act, patterns.clone());
        Ok(())
    })?;
    match patterns.is_empty() {
        true => writeln!(out, "{act_shown} has no pattern now.")?,
        false => writeln!(out, "{act_shown} is identified by: {}.", quoted(&patterns))?,
    }
    Ok(())
}

/// The patterns in double quotes: `"but commit", "git commit"`.
fn quoted(patterns: &BTreeSet<String>) -> String {
    let quoted: Vec<String> = patterns
        .iter()
        .map(|p| format!("\"{}\"", flat(p)))
        .collect();
    quoted.join(", ")
}

fn view(book: &Book, out: &mut dyn Write) -> Result<()> {
    let acts: BTreeSet<&String> = book
        .rules
        .values()
        .map(|rule| &rule.act)
        .chain(book.acts.keys())
        .collect();
    if acts.is_empty() {
        writeln!(
            out,
            "No rules yet. Add the first with: ai rule add <name> --act <act> --hukm <hukm> --says \"<text>\""
        )?;
    }
    for (i, act) in acts.into_iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }
        let patterns = match book.acts.get(act) {
            Some(patterns) => quoted(patterns),
            None => "no pattern, so its rules are not shown".into(),
        };
        writeln!(out, "{}: {patterns}", flat(act))?;
        let rules = rules_on(&book.rules, act);
        if rules.is_empty() {
            writeln!(out, "  No rule.")?;
        }
        print_rules(&rules, out)?;
    }
    Ok(())
}

/// Prints each rule under its act: what it says, then the shart, mani' and hikma that it has.
fn print_rules(rules: &RuleBook, out: &mut dyn Write) -> Result<()> {
    for (name, rule) in rules {
        let (hukm, says) = (hukm_name(rule.hukm), flat(&rule.says));
        writeln!(out, "  {} ({hukm}): {says}", flat(name))?;
        for (label, text) in [
            ("shart", &rule.shart),
            ("mani'", &rule.mani),
            ("hikma", &rule.hikma),
        ] {
            if !text.is_empty() {
                writeln!(out, "    {label}: {}", flat(text))?;
            }
        }
    }
    Ok(())
}
