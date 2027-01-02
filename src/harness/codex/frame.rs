//! What Codex puts around the words of an agent, inside the message that the store keeps.

use super::entries::ENCRYPTED;
use crate::harness::Framed;

/// The types of message whose envelope is known: a subagent's finished report, a message, and a task. A
/// `CHANNEL_POST` has other lines, and is not among them.
const TYPES: [&str; 3] = ["FINAL_ANSWER", "MESSAGE", "NEW_TASK"];

/// The words of the agent `from` without the envelope above them, which is four lines:
///
/// ```text
/// Message Type: FINAL_ANSWER
/// Task name: /root
/// Sender: /root/word
/// Payload:
/// ```
///
/// A message is whole unless it begins with just these, of a known type, and its sender is `from`, which
/// Codex names apart from the message.
pub(super) fn open(from: &str, message: &str) -> Framed {
    opened(from, message).unwrap_or_else(|| Framed::bare(message))
}

fn opened(from: &str, message: &str) -> Option<Framed> {
    let (kind, rest) = message.strip_prefix("Message Type: ")?.split_once('\n')?;
    let (task, rest) = rest.strip_prefix("Task name: ")?.split_once('\n')?;
    let (sender, rest) = rest.strip_prefix("Sender: ")?.split_once('\n')?;
    let payload = rest.strip_prefix("Payload:\n")?;
    // The task is named by the path of an agent.
    if !TYPES.contains(&kind) || !task.starts_with('/') || sender != from {
        return None;
    }
    let envelope = message.strip_suffix(payload)?.trim_end();
    Some(Framed {
        notice: Some(envelope.into()),
        // An encrypted payload is a part of its own, which the reader puts on the next line.
        body: match payload.strip_prefix('\n') {
            Some(ENCRYPTED) => ENCRYPTED.into(),
            _ => payload.into(),
        },
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{harness::codex::read, thread::model::Kind};

    const SESSION: &str = "0199c0de-0001-7000-8000-00000000c0de";

    /// `envelopes.jsonl` holds an envelope of each type, and one whose sender is not the message's author.
    #[test]
    fn the_words_are_shown_without_the_envelope_that_they_are_stored_in() {
        let file =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex/envelopes.jsonl");
        let items = read::items(SESSION, &file).unwrap();
        let envelope = |kind: &str, sender: &str| {
            format!("Message Type: {kind}\nTask name: /root\nSender: {sender}\nPayload:")
        };
        let opened = |notice: &str, body: &str| Framed {
            notice: Some(notice.into()),
            body: body.into(),
        };
        let answer = "The kiln is cold.\n\nPayload:\nNone.";
        let [finished, said, asked] =
            ["FINAL_ANSWER", "MESSAGE", "NEW_TASK"].map(|kind| envelope(kind, "/root/kiln"));
        let other = envelope("FINAL_ANSWER", "/root/glaze") + "\nThe kiln is hot.";
        let expected = [
            (format!("{finished}\n{answer}"), opened(&finished, answer)),
            (
                format!("{said}\n\n[encrypted]"),
                opened(&said, "[encrypted]"),
            ),
            (
                format!("{asked}\n\n[encrypted]"),
                opened(&asked, "[encrypted]"),
            ),
            (other.clone(), Framed::bare(&other)),
        ];
        assert_eq!(items.len(), expected.len());
        for (item, (stored, shown)) in items.iter().zip(expected) {
            let Kind::Work { from, text } = &item.kind else {
                panic!("{:?}", item.kind);
            };
            assert_eq!((from.as_str(), text), ("/root/kiln", &stored));
            assert_eq!(open(from, text), shown);
        }
    }

    #[test]
    fn a_report_without_words_has_its_envelope_still() {
        let envelope = "Message Type: FINAL_ANSWER\nTask name: /root\nSender: /root/kiln\nPayload:";
        let shown = open("/root/kiln", &format!("{envelope}\n"));
        assert_eq!(
            (shown.notice.as_deref(), &*shown.body),
            (Some(envelope), "")
        );
    }

    #[test]
    fn a_message_of_any_other_form_is_whole() {
        let others = [
            "The kiln is cold.",
            // Another sender than the author that the session's file names.
            "Message Type: MESSAGE\nTask name: /root\nSender: /root/glaze\nPayload:\nCold.",
            "Message Type: MESSAGE\nTask name: /root\nSender: /root/kiln/door\nPayload:\nCold.",
            // A type that ai does not know, and the one that has other lines.
            "Message Type: REPORT\nTask name: /root\nSender: /root/kiln\nPayload:\nCold.",
            "Message Type: CHANNEL_POST\nSender: /root/kiln\nChannel: heat\nMessage ID: a\n\
             Thread ID: a\nPayload:\nCold.",
            // A line that is missing, out of its place, added, or not as Codex writes it.
            "Message Type: MESSAGE\nTask name: /root\nSender: /root/kiln\nCold.",
            "Message Type: MESSAGE\nTask name: /root\nSender: /root/kiln\nPayload:",
            "Message Type: MESSAGE\nTask name: /root\nSender: /root/kiln\nPayload: Cold.",
            "Message Type: MESSAGE\nSender: /root/kiln\nPayload:\nCold.",
            "Message Type: MESSAGE\nSender: /root/kiln\nTask name: /root\nPayload:\nCold.",
            "Message Type: MESSAGE\nTask name: /root\nHeat.\nSender: /root/kiln\nPayload:\nCold.",
            "Message Type: MESSAGE\nTask name: the kiln\nSender: /root/kiln\nPayload:\nCold.",
            "message type: MESSAGE\nTask name: /root\nSender: /root/kiln\nPayload:\nCold.",
            "So:\nMessage Type: MESSAGE\nTask name: /root\nSender: /root/kiln\nPayload:\nCold.",
        ];
        for message in others {
            assert_eq!(open("/root/kiln", message), Framed::bare(message));
        }
    }
}
