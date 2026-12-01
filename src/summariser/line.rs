//! One summary line from a model: the request, the retries that hold it to its length, the
//! witness's checks, and what the requests took.

use std::{fmt, ops::AddAssign};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    log,
    summariser::{
        backend::{Backend, Block, Conversation, Usage},
        witness::settle,
    },
    text::flat,
};

/// Filler words whose length [`ruler`] shows a model.
pub const SCALE: &str = include_str!("prompts/scale.txt");

/// Tries a model gets to give a reply in the form and length asked.
pub const TRIES: usize = 5;

/// The longest summary line, in characters: the longest line of a memory view.
pub const NODE: usize = 512;

/// The length a summariser is asked for, the only one it sees: about 365 characters at the 7.3
/// characters a word summary lines average, so a model overshooting it still fits [`NODE`].
pub const WORDS: usize = 50;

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
        "For scale only, this meaningless filler is exactly {words} words:\n{}\n\n",
        filler.join(" ")
    )
}

/// Asks for `target` words, or fewer for a line whose words are long enough to overrun its
/// [`limit`] in fewer: as many as fill the room `target` words take on average.
pub(super) fn retry_text(line: &str, target: usize) -> String {
    let words = line.split_whitespace().count();
    let want = (words * target * 73 / 10 / line.chars().count()).clamp(1, target);
    format!(
        "That line is {words} words, too long. Rewrite it whole, as one complete line of at most {want} words: shorten the minor items, never cut it off."
    )
}

/// What the requests for lines took: all of them, and the retries among them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spend {
    pub requests: u64,
    pub retries: u64,
    pub all: Usage,
    pub retried: Usage,
}

impl Spend {
    fn add(&mut self, u: Usage, retry: bool) {
        self.requests += 1;
        self.all += u;
        if retry {
            self.retries += 1;
            self.retried += u;
        }
    }
}

impl AddAssign for Spend {
    fn add_assign(&mut self, s: Spend) {
        self.requests += s.requests;
        self.retries += s.retries;
        self.all += s.all;
        self.retried += s.retried;
    }
}

/// Logs event `$msg` at `$level` with `$fields`, then what the requests of `$spend`, a
/// [`Spend`], took: all of them, and the retries among them.
macro_rules! spend {
    ($level:ident, $spend:expr, { $($fields:tt)+ }, $msg:literal) => {{
        let s: $crate::summariser::Spend = $spend;
        ::tracing::$level!(
            $($fields)+,
            requests = s.requests,
            retries = s.retries,
            tokens = s.all.tokens(),
            thinking = s.all.thinking,
            cost = $crate::log::usd(s.all.cost),
            retry_tokens = s.retried.tokens(),
            retry_cost = $crate::log::usd(s.retried.cost),
            $msg
        )
    }};
}
pub(crate) use spend;

/// `conv`'s reply to `message`; what the request took goes into `spent`, failed or not.
pub(super) fn ask(
    conv: &mut dyn Conversation,
    message: &[Block],
    retry: bool,
    spent: &mut Spend,
) -> Result<String> {
    let reply = conv.say(message);
    spent.add(conv.used(), retry);
    reply
}

/// The line the model writes for `message`, which asks for `words` words, under the system
/// prompt `system`: held to their [`limit`] by [`fit`], then, when `backend` has a witness,
/// checked by it until it finds nothing wrong ([`settle`]).
/// Returns who wrote it, and the line; `node` names it in the log. What every request took
/// goes into `spent`, even when the line fails.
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
    let mut line = fit(&mut *conv, &reply, words, node, spent)?;
    if let Some(witness) = backend.witness() {
        line = settle(
            witness,
            &mut *conv,
            &request(message, words),
            line,
            String::clone,
            |conv, reply, spent| fit(conv, reply, words, node, spent),
            node,
            spent,
        )?;
    }
    let who = Who {
        agent: backend.agent().into(),
        model: backend.model().into(),
        session: conv.session(),
    };
    Ok((who, line))
}

/// What `message` asks, without the [`ruler`] it starts with: the request a witness reads.
fn request(message: &[Block], words: usize) -> String {
    let text: Vec<&str> = message.iter().map(|b| b.text.as_str()).collect();
    let text = text.join("\n");
    match text.strip_prefix(&ruler(words)) {
        Some(rest) => rest.to_string(),
        None => text,
    }
}

/// The line in `reply`, which `conv`'s model wrote for `words` words, retried in the same
/// conversation while over their [`limit`] in characters, up to [`TRIES`]; the shortest try wins.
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
    loop {
        let line = flat(reply.trim());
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
        if line.is_empty() {
            bail!("empty reply");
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
            "That line is 104 words, too long. Rewrite it whole, as one complete line of at most 50 words:"
        ));
        assert!(r.ends_with("never cut it off.") && !r.contains("bytes"));
        let dense = retry_text("0123456789ab ".repeat(45).trim_end(), WORDS);
        assert!(dense.contains("at most 28 words"), "{dense}");
        let long = retry_text(&"word ".repeat(300), 150);
        assert!(long.contains("at most 150 words"), "{long}");
    }

    #[test]
    fn the_ruler_is_as_long_as_the_target() {
        assert_eq!(
            ruler(WORDS),
            format!("For scale only, this meaningless filler is exactly 50 words:\n{SCALE}\n\n")
        );
        let r = ruler(120);
        let filler = r.lines().nth(1).unwrap();
        assert!(r.starts_with("For scale only, this meaningless filler is exactly 120 words:\n"));
        assert!(filler.starts_with(SCALE) && filler.split_whitespace().count() == 120);
    }
}
