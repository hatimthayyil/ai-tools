//! One summary line from a model: the request, the tags its reply holds the line between, and the
//! retries that hold it to its form and length.

use std::fmt;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    log,
    summariser::{
        backend::{Backend, Block, Conversation},
        spend::{Spend, TRIES, ask},
    },
    text::flat,
};

/// Filler words whose length [`ruler`] shows a model.
pub const SCALE: &str = include_str!("prompts/scale.txt");

/// The longest summary line, in characters: the longest line of a memory view.
pub const NODE: usize = 512;

/// The length a summariser is asked for, the only one it sees: about 365 characters at the 7.3
/// characters a word summary lines average, so a model overshooting it still fits [`NODE`].
pub const WORDS: usize = 50;

/// The tags a reply holds its line between, as the system prompts ask. Only what is between them is
/// saved, so a remark the model makes beside the line never is.
const OPEN: &str = "<summary>";
const CLOSE: &str = "</summary>";

/// The most characters of an untagged reply its error and the log show.
const START: usize = 100;

/// The most characters a line asked for in `words` words is accepted at: [`NODE`] for [`WORDS`], in
/// proportion, so every target keeps the same margin.
pub fn limit(words: usize) -> usize {
    words * NODE / WORDS
}

/// Who wrote a line: the harness or API, its model, and the session it wrote in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Who {
    pub agent: String,
    pub model: String,
    pub session: String,
}

/// What every task starts with: the size of a line of `words` words, [`SCALE`]'s words repeated
/// to that many.
pub fn ruler(words: usize) -> String {
    let filler: Vec<&str> = SCALE.split_whitespace().cycle().take(words).collect();
    format!(
        "This is how long {words} words is. The text is filler and means nothing:\n{}\n\n",
        filler.join(" ")
    )
}

/// Asks for `target` words, or fewer for a line whose words are long enough to overrun its
/// [`limit`] in fewer: as many as fill the room `target` words take on average.
pub(super) fn retry_text(line: &str, target: usize) -> String {
    let words = line.split_whitespace().count();
    let want = (words * target * 73 / 10 / line.chars().count()).clamp(1, target);
    format!(
        "That came to {words} words, which is too long to save. Write it again in at most {want} words, between the same tags. Say less about each subject before you drop any, and keep the meaning of what stays."
    )
}

/// The line in `reply`: all from its first [`OPEN`] to its last [`CLOSE`], as the line itself may
/// mention the tags. The error says what is missing.
fn tagged(reply: &str) -> Result<String, &'static str> {
    let (_, rest) = reply.split_once(OPEN).ok_or("no <summary> tag")?;
    let (line, _) = rest
        .rsplit_once(CLOSE)
        .ok_or("no </summary> tag after <summary>")?;
    match line.trim() {
        "" => Err("nothing between <summary> and </summary>"),
        line => Ok(flat(line)),
    }
}

/// Asks again after a reply with no line [`tagged`], `missing` saying what it lacks.
fn untagged_text(missing: &str) -> String {
    format!(
        "Your reply has {missing}, so nothing was saved. Write the summary again, between <summary> and </summary>."
    )
}

/// The line the model writes for `message`, which asks for `words` words, under the system
/// prompt `system`, held to its tags and their [`limit`] by [`fit`]. Returns who wrote it, and
/// the line; `node` names it in the log. What every request took goes into `spent`, even when the
/// line fails.
pub fn write_line(
    backend: &dyn Backend,
    system: &str,
    message: &[Block],
    words: usize,
    node: &dyn fmt::Display,
    spent: &mut Spend,
) -> Result<(Who, String)> {
    let mut conv = backend.open(system)?;
    let reply = ask(&mut *conv, message, false, spent)?;
    let line = fit(&mut *conv, &reply, words, node, spent)?;
    let who = Who {
        agent: backend.agent().into(),
        model: backend.model().into(),
        session: conv.session(),
    };
    Ok((who, line))
}

/// The line in `reply`, which `conv`'s model wrote for `words` words, retried in the same
/// conversation while over their [`limit`] in characters, up to [`TRIES`]; the shortest try wins.
/// A reply with no line [`tagged`] is not one of these tries: the model is asked for the tags once,
/// and the second such reply is an error.
fn fit(
    conv: &mut dyn Conversation,
    reply: &str,
    words: usize,
    node: &dyn fmt::Display,
    spent: &mut Spend,
) -> Result<String> {
    let max = limit(words);
    let mut reply = reply.to_string();
    let mut tries: Vec<String> = Vec::new();
    let mut untagged = false;
    loop {
        let line = match tagged(&reply) {
            Ok(line) => line,
            Err(missing) => {
                let start: String = flat(reply.trim()).chars().take(START).collect();
                if untagged {
                    bail!("asked twice, the model's reply has {missing}; it starts {start:?}");
                }
                warn!(node = %node, missing, reply = start, "untagged");
                untagged = true;
                reply = ask(conv, &[Block::new(untagged_text(missing))], true, spent)?;
                continue;
            }
        };
        let n = line.chars().count();
        if n > max {
            let u = conv.used();
            warn!(
                node = %node,
                chars = n,
                attempt = tries.len() + 1,
                input = u.input,
                cache_write = u.cache_write,
                cache_read = u.cache_read,
                output = u.output,
                cost = log::usd(u.cost),
                "over limit"
            );
        }
        if n <= max || tries.len() + 1 >= TRIES {
            tries.push(line);
            break;
        }
        reply = ask(conv, &[Block::new(retry_text(&line, words))], true, spent)?;
        tries.push(line);
    }
    Ok(tries
        .into_iter()
        .min_by_key(|l| l.chars().count())
        .expect("one try at least"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_is_the_spec_s() {
        assert_eq!(SCALE.split_whitespace().count(), WORDS);
        assert!(SCALE.starts_with("Lorem ipsum") && SCALE.is_ascii() && !SCALE.contains('\n'));
    }

    #[test]
    fn retries_ask_for_the_target_in_words() {
        let r = retry_text(&"word ".repeat(104), WORDS);
        assert!(r.starts_with(
            "That came to 104 words, which is too long to save. Write it again in at most 50 words, between the same tags."
        ));
        assert!(r.ends_with("keep the meaning of what stays.") && !r.contains("bytes"));
        let dense = retry_text("0123456789ab ".repeat(45).trim_end(), WORDS);
        assert!(dense.contains("at most 28 words,"), "{dense}");
        let long = retry_text(&"word ".repeat(300), 150);
        assert!(long.contains("at most 150 words,"), "{long}");
    }

    #[test]
    fn the_ruler_is_as_long_as_the_target() {
        assert_eq!(
            ruler(WORDS),
            format!(
                "This is how long 50 words is. The text is filler and means nothing:\n{SCALE}\n\n"
            )
        );
        let r = ruler(120);
        let filler = r.lines().nth(1).unwrap();
        assert!(
            r.starts_with("This is how long 120 words is. The text is filler and means nothing:\n")
        );
        assert!(filler.starts_with(SCALE) && filler.split_whitespace().count() == 120);
    }
}
