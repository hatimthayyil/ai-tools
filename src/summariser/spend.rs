//! What a summariser's requests take: each request to a model, and the tokens and cost of all
//! of them and of the retries among them.

use std::ops::AddAssign;

use anyhow::Result;

use crate::summariser::backend::{Block, Conversation, Usage};

/// Tries a model gets to give a reply in the form and length asked.
pub const TRIES: usize = 5;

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
