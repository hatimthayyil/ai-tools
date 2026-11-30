//! What the integration tests that run a built `ai` share.

/// Variables of the tester's own setup that must not reach an `ai` under test: the homes, the
/// harness and session it runs in, and git's identity and transport.
pub const ISOLATE: [&str; 19] = [
    "AI_HOME",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "AI_AGENT",
    "AI_MODEL",
    "AI_SESSION",
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "GIT_DIR",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "EMAIL",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
];
