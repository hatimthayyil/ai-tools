//! The harnesses whose files `ai backup` backs up, and where each keeps them.

/// What a place of a harness's is, which tells how it is backed up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A folder, or a file its harness only appends to: backed up as it stands.
    Plain,
    /// A SQLite database, which its harness writes in place: backed up as a copy made first
    /// ([`super::db`]), never as the file itself.
    Db,
    /// A folder of SQLite databases: each `*.db` file in it is backed up as a [`Kind::Db`] is,
    /// and nothing else of the folder.
    Dbs,
}

/// A harness and the folders and files of its that are backed up.
pub struct Harness {
    /// The harness's folder under `$HOME`.
    pub default: &'static str,
    /// Its folders and files, under its folder.
    pub places: &'static [(Kind, &'static str)],
}

/// Every harness whose files are backed up.
pub const HARNESSES: &[Harness] = &[
    Harness {
        default: ".claude",
        places: &[(Kind::Plain, "projects")],
    },
    Harness {
        default: ".codex",
        places: &[
            (Kind::Plain, "sessions"),
            (Kind::Plain, "archived_sessions"),
        ],
    },
    Harness {
        default: ".pi/agent",
        places: &[(Kind::Plain, "sessions")],
    },
    Harness {
        default: ".dsh",
        places: &[(Kind::Plain, "sessions"), (Kind::Plain, "attachments")],
    },
    Harness {
        default: ".gemini",
        places: &[(Kind::Plain, "tmp")],
    },
    // Antigravity's CLI, `agy`, then its desktop app. Only what a conversation is made of is
    // named: their settings, caches and binaries sit beside it, and Google's logins above.
    Harness {
        default: ".gemini/antigravity-cli",
        places: &[
            (Kind::Plain, "brain"),
            (Kind::Dbs, "conversations"),
            (Kind::Db, "conversation_summaries.db"),
            (Kind::Plain, "annotations"),
            (Kind::Plain, "media_cas"),
            (Kind::Plain, "voice_chats"),
            (Kind::Plain, "history.jsonl"),
        ],
    },
    Harness {
        default: ".gemini/antigravity",
        places: &[
            (Kind::Plain, "brain"),
            (Kind::Dbs, "conversations"),
            (Kind::Db, "conversation_summaries.db"),
            (Kind::Plain, "annotations"),
            (Kind::Plain, "media_cas"),
            (Kind::Plain, "voice_chats"),
        ],
    },
    Harness {
        default: ".local/share/opencode",
        places: &[(Kind::Plain, "storage"), (Kind::Db, "opencode.db")],
    },
    Harness {
        default: ".hermes",
        places: &[(Kind::Plain, "sessions"), (Kind::Db, "state.db")],
    },
];
