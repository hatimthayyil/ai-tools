//! The book file, `~/ai/rule/book.toml`: the rules, and the patterns that identify each act. A
//! person may edit it by hand, so a command changes only the part of its text that it is about,
//! and a mistake in it is told at its line.

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    ops::Range,
    path::{Path, PathBuf},
};

use ai_core::rule::{Hukm, Pattern, Rule, RuleBook, WordList, is_valid};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use toml::Spanned;
use toml_edit::{
    Array, Decor, Document, DocumentMut, InlineTable, Item, RawString, Table, TableLike, Value,
};

use crate::{
    error::{self, Located},
    file::{self, AtPath, pretty},
    repo,
    settings_file::Homes,
    tell::tell,
};

/// The book file, relative to `~/ai`.
const BOOK: &str = "rule/book.toml";
/// Relative to `~/.ai`: held by the command that is changing the book.
const LOCK: &str = "rule/book.lock";
/// The file's tables: the patterns by act, and the rules by name.
const ACTS: &str = "acts";
const RULES: &str = "rules";

/// Each hukm by the name that the file and the flags write, for both to read.
pub const HUKMS: [(&str, Hukm); 5] = [
    (hukm_name(Hukm::Wajib), Hukm::Wajib),
    (hukm_name(Hukm::Mandub), Hukm::Mandub),
    (hukm_name(Hukm::Mubah), Hukm::Mubah),
    (hukm_name(Hukm::Makruh), Hukm::Makruh),
    (hukm_name(Hukm::Haram), Hukm::Haram),
];

/// The name of `hukm`.
pub const fn hukm_name(hukm: Hukm) -> &'static str {
    match hukm {
        Hukm::Wajib => "wajib",
        Hukm::Mandub => "mandub",
        Hukm::Mubah => "mubah",
        Hukm::Makruh => "makruh",
        Hukm::Haram => "haram",
    }
}

/// The hukm that [`HUKMS`] has under `name`.
pub fn hukm_named(name: &str) -> Option<Hukm> {
    HUKMS.iter().find(|(n, _)| *n == name).map(|(_, h)| *h)
}

/// What the book file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    pub rules: RuleBook,
    pub acts: WordList,
}

/// The file as it is written, each part that may be a mistake with its place.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    #[serde(default)]
    acts: BTreeMap<Spanned<String>, Spanned<Vec<Spanned<String>>>>,
    #[serde(default)]
    rules: BTreeMap<Spanned<String>, WrittenRule>,
}

/// A `[rules.<name>]` table as it is written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenRule {
    act: Spanned<String>,
    hukm: Spanned<String>,
    says: Spanned<String>,
    #[serde(default)]
    shart: String,
    #[serde(default)]
    mani: String,
    #[serde(default)]
    hikma: String,
}

/// The book that `text`, the text of the file at `path`, holds. The texts of a rule are trimmed.
/// A name with spaces at its ends is a mistake: the commands and the hook would not find it.
pub fn parse(path: &Path, text: &str) -> Result<Book> {
    let mistake =
        |span: Range<usize>, message: String| Located::new(path, text, Some(span), &message);
    let written: Written =
        toml::from_str(text).map_err(|e| Located::new(path, text, e.span(), e.message()))?;
    let mut book = Book::default();
    for (act, patterns) in written.acts {
        let (span, act) = (act.span(), act.into_inner());
        if act.trim().is_empty() {
            return Err(mistake(span, "An act has an empty name.".into()).into());
        }
        if act != act.trim() {
            let message = format!("The act '{act}' has spaces at the ends of its name.");
            return Err(mistake(span, message).into());
        }
        if patterns.get_ref().is_empty() {
            let message = format!("The act '{act}' has no pattern.");
            return Err(mistake(patterns.span(), message).into());
        }
        let mut found = BTreeSet::new();
        for pattern in patterns.into_inner() {
            if pattern.get_ref().trim().is_empty() {
                let message = format!("The act '{act}' has an empty pattern.");
                return Err(mistake(pattern.span(), message).into());
            }
            found.insert(pattern.into_inner());
        }
        book.acts.insert(act, found);
    }
    for (name, written) in written.rules {
        let (span, name) = (name.span(), name.into_inner());
        let Some(hukm) = hukm_named(written.hukm.get_ref()) else {
            let [first @ .., last] = HUKMS.map(|(name, _)| name);
            let message = format!(
                "The hukm of '{name}' is '{}'. It is one of {} and {last}.",
                written.hukm.get_ref(),
                first.join(", ")
            );
            return Err(mistake(written.hukm.span(), message).into());
        };
        let rule = Rule {
            act: written.act.get_ref().trim().into(),
            hukm,
            says: written.says.get_ref().trim().into(),
            shart: written.shart.trim().into(),
            mani: written.mani.trim().into(),
            hikma: written.hikma.trim().into(),
        };
        if !name.trim().is_empty() && name != name.trim() {
            let message = format!("The rule '{name}' has spaces at the ends of its name.");
            return Err(mistake(span, message).into());
        }
        if !is_valid(name.trim(), &rule) {
            let (span, message) = if name.trim().is_empty() {
                (span, "A rule has an empty name.".into())
            } else if rule.act.is_empty() {
                let message = format!("The rule '{name}' has an empty act.");
                (written.act.span(), message)
            } else {
                (
                    written.says.span(),
                    format!("The rule '{name}' says nothing."),
                )
            };
            return Err(mistake(span, message).into());
        }
        book.rules.insert(name, rule);
    }
    Ok(book)
}

/// The fields of `rule` by their keys in the file, in the order that a new rule has them.
fn fields(rule: &Rule) -> [(&'static str, &str); 6] {
    [
        ("act", &rule.act),
        ("hukm", hukm_name(rule.hukm)),
        ("says", &rule.says),
        ("shart", &rule.shart),
        ("mani", &rule.mani),
        ("hikma", &rule.hikma),
    ]
}

/// `text`, which holds `before`, edited to hold `after`. What the two have in common stays as it
/// is written, with its comments and its order.
fn edited(text: &str, before: &Book, after: &Book) -> Result<String> {
    let mut text = text.to_string();
    for name in before.rules.keys() {
        match after.rules.get(name) {
            None => text = without(&text, &[RULES, name])?,
            Some(rule) => {
                let old = fields(&before.rules[name]);
                for ((key, new), (_, old)) in fields(rule).into_iter().zip(old) {
                    if new.is_empty() && !old.is_empty() {
                        text = without(&text, &[RULES, name, key])?;
                    }
                }
            }
        }
    }
    for act in before.acts.keys() {
        if !after.acts.contains_key(act) {
            text = without(&text, &[ACTS, act])?;
        }
    }

    let mut doc: DocumentMut = text.parse()?;
    for (act, patterns) in &after.acts {
        if before.acts.get(act) != Some(patterns) {
            if !doc.contains_key(ACTS) {
                let acts = table_at_end(&mut doc);
                doc.insert(ACTS, Item::Table(acts));
            }
            let acts = table(doc.as_table_mut(), ACTS)?;
            match acts.get_mut(act).and_then(Item::as_array_mut) {
                Some(old) => relist(old, patterns),
                None => set(acts, act, list(patterns)),
            }
        }
    }
    for (name, rule) in &after.rules {
        match before.rules.get(name) {
            None => add(&mut doc, name, rule)?,
            Some(old) => {
                for ((key, new), (_, old)) in fields(rule).into_iter().zip(fields(old)) {
                    if new != old && !new.is_empty() {
                        let rules = table(doc.as_table_mut(), RULES)?;
                        set(table(rules, name)?, key, new.into());
                    }
                }
            }
        }
    }
    Ok(doc.to_string())
}

/// Adds the table of `rule` at the end of `doc`, or in the `rules` that is written as a value.
fn add(doc: &mut DocumentMut, name: &str, rule: &Rule) -> Result<()> {
    let mut new = match doc.get(RULES).is_some_and(Item::is_value) {
        true => Item::Value(InlineTable::new().into()),
        false => Item::Table(table_at_end(doc)),
    };
    if let Some(new) = new.as_table_like_mut() {
        for (key, text) in fields(rule) {
            if !text.is_empty() {
                set(new, key, text.into());
            }
        }
    }
    doc.entry(RULES).or_insert_with(|| {
        let mut rules = Table::new();
        rules.set_implicit(true);
        Item::Table(rules)
    });
    table(doc.as_table_mut(), RULES)?.insert(name, new);
    Ok(())
}

/// The patterns as the file lists them, in the set's order.
fn list(patterns: &BTreeSet<Pattern>) -> Value {
    patterns
        .iter()
        .map(String::as_str)
        .collect::<Array>()
        .into()
}

/// Makes `array` list `patterns`: one that it lacks goes at its end, in the set's order, and one
/// that is not among them goes, with the comment beside it and the one directly above it. The
/// rest stays as it is written.
fn relist(array: &mut Array, patterns: &BTreeSet<Pattern>) {
    let raw = |r: Option<&RawString>| {
        r.and_then(RawString::as_str)
            .unwrap_or_default()
            .to_string()
    };
    // Each element with what is written before it, from the comma or the bracket on, and what is
    // written after the last.
    let mut items: Vec<(String, Value)> = array
        .iter()
        .map(|v| (raw(v.decor().prefix()), v.clone()))
        .collect();
    let mut tail = String::new();
    if !array.trailing_comma()
        && let Some((_, last)) = items.last_mut()
    {
        tail = raw(last.decor().suffix());
        last.decor_mut().set_suffix("");
    }
    tail.push_str(&raw(Some(array.trailing())));

    let written: BTreeSet<&str> = array.iter().filter_map(Value::as_str).collect();
    let indent = items
        .iter()
        .rev()
        .find_map(|(before, _)| before.rsplit_once('\n'))
        .map_or("  ", |(_, indent)| indent)
        .to_string();
    for new in patterns.iter().filter(|p| !written.contains(p.as_str())) {
        let before = match tail.rsplit_once('\n') {
            Some((above, close)) => {
                let before = format!("{above}\n{indent}");
                tail = format!("\n{close}");
                before
            }
            None => " ".into(),
        };
        items.push((before, new.as_str().into()));
    }

    let mut i = 0;
    while i < items.len() {
        if items[i].1.as_str().is_some_and(|p| patterns.contains(p)) {
            i += 1;
            continue;
        }
        let (before, _) = items.remove(i);
        let last = i == items.len();
        let after = items.get_mut(i).map_or(&mut tail, |(before, _)| before);
        *after = joined(&before, after, i == 0, last);
    }

    array.clear();
    for (before, mut value) in items {
        value.decor_mut().set_prefix(before);
        array.push_formatted(value);
    }
    array.set_trailing(tail);
}

/// What is left between the neighbours of an element of an array that is removed, which had
/// `before` and `after` on its two sides. A comment on a line that the element shares with
/// another one stays.
fn joined(before: &str, after: &str, first: bool, last: bool) -> String {
    match (before.rsplit_once('\n'), after.find('\n')) {
        (Some((mut above, _)), end) if end.is_some() || last => {
            while let Some((rest, line)) = above.rsplit_once('\n')
                && line.trim_start().starts_with('#')
            {
                above = rest;
            }
            format!("{above}{}", end.map_or("\n", |end| &after[end..]))
        }
        (None, Some(end)) if first => after[end..].into(),
        (None, _) if !first && (last || after.contains('\n')) => after.into(),
        _ => before.into(),
    }
}

/// The table under `key` in `parent`, however it is written.
fn table<'a>(parent: &'a mut dyn TableLike, key: &str) -> Result<&'a mut dyn TableLike> {
    parent
        .get_mut(key)
        .and_then(Item::as_table_like_mut)
        .with_context(|| format!("{key} is not a table."))
}

/// Sets `key` to `value` in `table`. A value there keeps the space and the comment beside it.
fn set(table: &mut dyn TableLike, key: &str, mut value: Value) {
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            table.insert(key, Item::Value(value));
        }
    }
}

/// A new table for the end of `doc`: under the comment that ends the file, if any, and a blank
/// line.
fn table_at_end(doc: &mut DocumentMut) -> Table {
    let mut above = doc.trailing().as_str().unwrap_or_default().to_string();
    doc.set_trailing("");
    if !above.is_empty() && !above.ends_with('\n') {
        above.push('\n');
    }
    let first = doc.is_empty() && above.is_empty();
    if !first && above != "\n" && !above.ends_with("\n\n") {
        above.push('\n');
    }
    let mut table = Table::new();
    table.decor_mut().set_prefix(above);
    table.set_position(Some(isize::MAX));
    table
}

/// `text` without what is at `path`, a path of keys, and without the comment directly above it.
fn without(text: &str, path: &[&str]) -> Result<String> {
    let doc = Document::parse(text)?;
    let (name, parents) = path.split_last().context("No key to remove.")?;
    let mut parent = doc.as_table();
    for key in parents {
        match parent.get(key).and_then(Item::as_table) {
            Some(table) => parent = table,
            None => return without_inline(doc.into_mut(), parents, name),
        }
    }
    let Some((key, item)) = parent.get_key_value(name) else {
        return Ok(text.into());
    };
    let placed = |span: Option<Range<usize>>| {
        span.with_context(|| format!("Cannot find where {} is written.", path.join(".")))
    };
    let mut parts: Vec<(&Decor, Range<usize>)> = Vec::new();
    match item {
        Item::Table(table) if !table.is_dotted() => {
            let mut whole = placed(table.span())?;
            for (_, value) in table.get_values() {
                whole.end = whole.end.max(placed(value.span())?.end);
            }
            parts.push((table.decor(), whole));
        }
        // `name.act = ".."` and so on: a line for each, which need not be together.
        Item::Table(table) => {
            for (keys, value) in table.get_values() {
                let key = keys.last().context("A value has no key.")?;
                parts.push((key.leaf_decor(), placed(value.span())?));
            }
        }
        item => parts.push((key.leaf_decor(), placed(item.span())?)),
    }
    parts.sort_by_key(|(_, span)| span.start);
    let mut out = text.to_string();
    for (decor, span) in parts.into_iter().rev() {
        let above = decor.prefix().and_then(|p| p.span());
        out = cut(&out, above.map_or(span.start, |a| a.start), span);
    }
    Ok(out)
}

/// `doc` without `name` in the table at `parents`, which is written as a value.
fn without_inline(mut doc: DocumentMut, parents: &[&str], name: &str) -> Result<String> {
    let mut parent: &mut dyn TableLike = doc.as_table_mut();
    for key in parents {
        parent = table(parent, key)?;
    }
    parent.remove(name);
    Ok(doc.to_string())
}

/// `text` without the lines of `span` and the comment lines directly above them. What is above
/// them, up to the item before, starts at `above`. Of the blank lines on both sides, one goes.
fn cut(text: &str, above: usize, span: Range<usize>) -> String {
    let start = text[..span.start].rfind('\n').map_or(0, |n| n + 1);
    let end = text[span.end..]
        .find('\n')
        .map_or(text.len(), |n| span.end + n + 1);
    let comment: usize = text[above.min(start)..start]
        .split_inclusive('\n')
        .rev()
        .take_while(|line| line.trim_start().starts_with('#'))
        .map(str::len)
        .sum();
    let (mut before, mut after) = (&text[..start - comment], &text[end..]);
    if before.is_empty() || before.ends_with("\n\n") {
        after = after.strip_prefix('\n').unwrap_or(after);
    }
    if after.is_empty() && before.ends_with("\n\n") {
        before = &before[..before.len() - 1];
    }
    format!("{before}{after}")
}

/// The book file of a user.
pub struct BookFile {
    homes: Homes,
}

impl BookFile {
    pub fn of(homes: &Homes) -> BookFile {
        BookFile {
            homes: homes.clone(),
        }
    }

    /// Where the book is: `~/ai/rule/book.toml`.
    pub fn path(&self) -> PathBuf {
        self.homes.repo.join(BOOK)
    }

    /// The book, which is empty with no file. It takes no lock: a change replaces the file in one
    /// step.
    pub fn read(&self) -> Result<Book> {
        parse(&self.path(), &self.text()?)
    }

    /// The file's text, "" with no file.
    fn text(&self) -> Result<String> {
        let p = self.path();
        match fs::read_to_string(&p) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            r => r.at(&p),
        }
    }

    /// Changes the book by `change`, whose result it returns, and asks for the file to be
    /// committed as `rule: <msg>`, in the background. Changes at once wait for each other. An
    /// error of `change`, and a change that leaves the book as it was, leave the file as it is.
    ///
    /// The new text is read back before it is written. If it does not hold the changed book, that is
    /// an error, and the file stays as it is.
    ///
    /// The change stands whatever happens to its commit, so a problem with that is only told.
    pub fn change<R>(&self, msg: &str, change: impl FnOnce(&mut Book) -> Result<R>) -> Result<R> {
        let homes = &self.homes;
        repo::ensure(&homes.repo)?;
        let lock = homes.machine.join(LOCK);
        make_parent(&lock)?;
        let held = file::lock(&lock)?;
        let (p, text) = (self.path(), self.text()?);
        let before = parse(&p, &text)?;
        let mut after = before.clone();
        let r = change(&mut after)?;
        if after == before {
            return Ok(r);
        }
        let text = edited(&text, &before, &after)
            .with_context(|| format!("Cannot edit {}", pretty(&p)))?;
        if !parse(&p, &text).is_ok_and(|held| held == after) {
            bail!(
                "Cannot edit {}: the new text would not hold the book as changed. The book was left \
                 as it is. This is a fault in ai: please report it, with the book.",
                pretty(&p)
            );
        }
        make_parent(&p)?;
        file::replace_via(&repo::git_dir(&homes.repo), &p, text.as_bytes())?;
        drop(held);
        let cwd = env::current_dir().unwrap_or_else(|_| homes.home.clone());
        if let Err(e) = repo::commit_later(homes, &cwd, Path::new(BOOK), &format!("rule: {msg}")) {
            tell(format!("Cannot commit {}: {}", pretty(&p), error::line(&e)));
        }
        repo::tell_failed(homes);
        Ok(r)
    }
}

/// Makes the folder of `p` unless it is there.
fn make_parent(p: &Path) -> Result<()> {
    match p.parent() {
        Some(dir) => fs::create_dir_all(dir).at(dir),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BY_HAND: &str = r#"# The rules that we keep.

[acts]
commit = ["but commit", "git commit"] # by but or by git
push = ["but push"]

# Of messages.

# A reader has the message alone.
[rules.say-why]
act = "commit"
hukm = "mandub"
says = "Say why in the message." # in its body

# Of files.

# The workspace has changes of others.
[rules.name-the-files]
act = "commit"
hukm = "wajib"
says = "Name the files."
# Said on Monday.
hikma = "The workspace is shared."

[rules.ask-first]
act = "push"
hukm = "haram"
says = "Do not push unasked."
"#;

    /// The book that `text` holds.
    fn read(text: &str) -> Book {
        parse(Path::new("/b.toml"), text).unwrap()
    }

    /// `text` as [`edited`] leaves it after `change`, which it must then hold.
    fn edit(text: &str, change: impl FnOnce(&mut Book)) -> String {
        let before = read(text);
        let mut after = before.clone();
        change(&mut after);
        let new = edited(text, &before, &after).unwrap();
        assert_eq!(read(&new), after, "{new}");
        new
    }

    fn rule(act: &str, hukm: Hukm, says: &str) -> Rule {
        Rule {
            act: act.into(),
            hukm,
            says: says.into(),
            shart: String::new(),
            mani: String::new(),
            hikma: String::new(),
        }
    }

    fn patterns(patterns: &[&str]) -> BTreeSet<Pattern> {
        patterns.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn an_edit_keeps_comments_and_order() {
        let changed = edit(BY_HAND, |b| {
            b.rules.get_mut("say-why").unwrap().hukm = Hukm::Makruh;
        });
        assert_eq!(changed, BY_HAND.replace("mandub", "makruh"));
        let changed = edit(BY_HAND, |b| {
            b.rules.get_mut("say-why").unwrap().says = "Say why.".into();
        });
        assert_eq!(
            changed,
            BY_HAND.replace("Say why in the message.", "Say why.")
        );

        let full = Rule {
            shart: "It is yours.".into(),
            mani: "It is unsaved.".into(),
            hikma: "It cannot be undone.".into(),
            ..rule("delete", Hukm::Mubah, "Delete it.")
        };
        let added = edit(BY_HAND, |b| {
            b.rules.insert("delete-yours".into(), full);
        });
        let table = r#"
[rules.delete-yours]
act = "delete"
hukm = "mubah"
says = "Delete it."
shart = "It is yours."
mani = "It is unsaved."
hikma = "It cannot be undone."
"#;
        assert_eq!(added, format!("{BY_HAND}{table}"));
        let added = edit(&format!("{BY_HAND}\n# The end.\n"), |b| {
            b.rules
                .insert("a".into(), rule("push", Hukm::Wajib, "Pull before."));
        });
        let table = "[rules.a]\nact = \"push\"\nhukm = \"wajib\"\nsays = \"Pull before.\"\n";
        assert_eq!(added, format!("{BY_HAND}\n# The end.\n\n{table}"));

        let (head, rest) = BY_HAND.split_once("# A reader").unwrap();
        let (_, tail) = rest.split_once("# in its body\n\n").unwrap();
        let removed = edit(BY_HAND, |b| {
            b.rules.remove("say-why");
        });
        assert_eq!(removed, format!("{head}{tail}"));
        let (head, _) = BY_HAND.split_once("\n[rules.ask-first]").unwrap();
        let removed = edit(BY_HAND, |b| {
            b.rules.remove("ask-first");
        });
        assert_eq!(removed, head);
        let removed = edit(BY_HAND, |b| {
            b.rules.get_mut("name-the-files").unwrap().hikma.clear();
        });
        let gone = "# Said on Monday.\nhikma = \"The workspace is shared.\"\n";
        assert_eq!(removed, BY_HAND.replace(gone, ""));

        let set = edit(BY_HAND, |b| {
            b.acts
                .insert("commit".into(), patterns(&["jj commit", "git commit"]));
        });
        let new = r#"["git commit", "jj commit"]"#;
        let old = r#"["but commit", "git commit"]"#;
        assert_eq!(set, BY_HAND.replace(old, new));
        let set = edit(BY_HAND, |b| {
            b.acts.insert("merge".into(), patterns(&["but merge"]));
        });
        let push = "push = [\"but push\"]\n";
        let both = format!("{push}merge = [\"but merge\"]\n");
        assert_eq!(set, BY_HAND.replace(push, &both));
        let unset = edit(BY_HAND, |b| {
            b.acts.remove("push");
        });
        assert_eq!(unset, BY_HAND.replace(push, ""));
    }

    #[test]
    fn an_edit_of_patterns_keeps_the_comments_among_them() {
        let text = r#"[acts]
commit = [
  "git commit", # plain git
  # GitButler
  "but commit",
]
"#;
        let set = |text: &str, to: &[&str]| {
            edit(text, |b| {
                b.acts.insert("commit".into(), patterns(to));
            })
        };
        let added = set(
            text,
            &["git commit", "but commit", "jj commit", "hg commit"],
        );
        let but = "  \"but commit\",\n";
        let new = "  \"hg commit\",\n  \"jj commit\",\n";
        assert_eq!(added, text.replace(but, &format!("{but}{new}")));
        let removed = set(&added, &["git commit", "jj commit"]);
        assert_eq!(
            removed,
            r#"[acts]
commit = [
  "git commit", # plain git
  "jj commit",
]
"#
        );
        let removed = set(text, &["but commit"]);
        let git = "  \"git commit\", # plain git\n";
        assert_eq!(removed, text.replace(git, ""));

        // The last element has no comma, and a comment beside it.
        let text = "[acts]\ncommit = [\n  \"a\",\n  \"b\" # of b\n]\n";
        assert_eq!(
            set(text, &["a", "b", "c"]),
            "[acts]\ncommit = [\n  \"a\",\n  \"b\", # of b\n  \"c\"\n]\n"
        );
        assert_eq!(set(text, &["a"]), "[acts]\ncommit = [\n  \"a\"\n]\n");
        // Two share a line and its comment.
        let text = "[acts]\ncommit = [\n  # Both.\n  \"a\", \"b\", # of git\n]\n";
        assert_eq!(set(text, &["a"]), text.replace(" \"b\",", ""));
        assert_eq!(set(text, &["b"]), text.replace("\"a\", ", ""));
    }

    #[test]
    fn tables_written_another_way_can_be_edited() {
        let inline = r#"acts = { commit = ["git commit"], push = ["git push"] }
rules = { a = { act = "commit", hukm = "wajib", says = "A.", hikma = "H." }, b = { act = "push", hukm = "haram", says = "B." } }
"#;
        let values = r#"[acts]
commit = ["git commit"]
push = ["git push"]

[rules]
# Of a.
a = { act = "commit", hukm = "wajib", says = "A.", hikma = "H." }
# Of b.
b = { act = "push", hukm = "haram", says = "B." }
"#;
        let dotted = r#"acts.commit = ["git commit"]
acts.push = ["git push"]
rules.a.act = "commit"
rules.a.hukm = "wajib"
rules.b.act = "push"
rules.b.hukm = "haram"
rules.b.says = "B."
rules.a.says = "A."
rules.a.hikma = "H."
"#;
        for text in [inline, values, dotted] {
            let all: Book = read(text);
            assert_eq!((all.rules.len(), all.acts.len()), (2, 2));
            edit(text, |b| {
                let a = b.rules.get_mut("a").unwrap();
                (a.hukm, a.shart, a.hikma) = (Hukm::Mubah, "S.".into(), String::new());
            });
            edit(text, |b| {
                b.rules.insert("c".into(), rule("push", Hukm::Wajib, "C."));
                b.acts.insert("merge".into(), patterns(&["git merge"]));
            });
            let removed = edit(text, |b| {
                b.rules.remove("a");
                b.acts.remove("push");
            });
            assert!(!removed.contains("Of a."), "{removed}");
            assert_eq!(
                removed.contains("Of b."),
                text.contains("Of b."),
                "{removed}"
            );
        }
    }

    #[test]
    fn the_first_rule_makes_the_file() {
        let made = edit("", |b| {
            b.acts
                .insert("commit".into(), patterns(&["git commit", "but commit"]));
            let named = Rule {
                hikma: "The workspace is shared.".into(),
                ..rule("commit", Hukm::Wajib, "Name the files or hunks.")
            };
            b.rules.insert("name-the-files".into(), named);
        });
        assert_eq!(
            made,
            r#"[acts]
commit = ["but commit", "git commit"]

[rules.name-the-files]
act = "commit"
hukm = "wajib"
says = "Name the files or hunks."
hikma = "The workspace is shared."
"#
        );
    }

    #[test]
    fn names_with_spaces_and_quotes_are_kept() {
        let (name, act) = (r#"a "b" c.d"#, "delete a file");
        let text = edit("", |b| {
            b.acts.insert(act.into(), patterns(&["rm"]));
            b.rules
                .insert(name.into(), rule(act, Hukm::Haram, "Keep it."));
        });
        let book = read(&text);
        assert_eq!(book.rules.keys().collect::<Vec<_>>(), [name]);
        assert_eq!(book.acts.keys().collect::<Vec<_>>(), [act]);
    }

    #[test]
    fn a_book_with_a_mistake_is_named() {
        let table = |fields: &str| format!("# Ours.\n[rules.x]\n{fields}\n");
        let whole = [
            (
                table("act = \"commit\"\nhukm = \"must\"\nsays = \"A.\""),
                "4: The hukm of 'x' is 'must'. It is one of wajib, mandub, mubah, makruh and haram.",
            ),
            (
                table("hukm = \"wajib\"\nact = \"\"\nsays = \"A.\""),
                "4: The rule 'x' has an empty act.",
            ),
            (
                table("hukm = \"wajib\"\nact = \"commit\"\nsays = \"\""),
                "5: The rule 'x' says nothing.",
            ),
            (
                "\n[rules.\"\"]\nact = \"commit\"\nhukm = \"wajib\"\nsays = \"A.\"\n".into(),
                "2: A rule has an empty name.",
            ),
            (
                "[acts]\npush = [\"git push\"]\ncommit = []\n".into(),
                "3: The act 'commit' has no pattern.",
            ),
            (
                "\n[rules.\" x \"]\nact = \"commit\"\nhukm = \"wajib\"\nsays = \"A.\"\n".into(),
                "2: The rule ' x ' has spaces at the ends of its name.",
            ),
            (
                "[acts]\n\"commit \" = [\"git commit\"]\n".into(),
                "2: The act 'commit ' has spaces at the ends of its name.",
            ),
            (
                "[acts]\n\"\" = [\"x\"]\n".into(),
                "2: An act has an empty name.",
            ),
            (
                "[acts]\ncommit = [\n  \"git commit\",\n  \" \",\n]\n".into(),
                "4: The act 'commit' has an empty pattern.",
            ),
        ];
        let told = |text: &str| error::line(&parse(Path::new("/b.toml"), text).unwrap_err());
        for (text, wrong) in whole {
            assert_eq!(told(&text), format!("/b.toml:{wrong}"), "{text}");
        }
        for (text, line) in [
            (table("act = commit"), 3),
            (
                table("act = \"commit\"\nhukm = \"wajib\"\nsays = \"A.\"\nbecause = \"B.\""),
                6,
            ),
            (table("act = \"commit\"\nhukm = \"wajib\""), 2),
        ] {
            let told = told(&text);
            assert!(told.starts_with(&format!("/b.toml:{line}: ")), "{told}");
        }
    }
}
