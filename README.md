# ai-tools

`ai` is a command-line tool for people who work with AI coding agents over many sessions. It gives agents a memory that lasts, keeps each conversation whole across sessions, and backs up the transcripts.

Threads run in Claude Code for now. A Codex or Pi session can be attached to a thread by hand, but `ai thread resume` cannot start or continue one yet.

`ai` keeps its data in two folders:

- `~/ai` holds the threads and each project's private settings, as plain files in a git repository. `ai` makes the commits and does not push them.
- `~/.ai` holds the memory, in a database that `ai`'s server alone opens, and what belongs to this machine: your settings in `ai.toml`, logs, and the backup with its encryption key.

## Features

### Memory

`ai memory` is one memory shared by every agent in every project. An agent records what it learns with `ai memory note`. Older notes are folded into a tree of summaries, so `ai memory view` prints the whole memory as one short page. Any line of that page opens into the notes it was made from, and `ai memory grep` searches every note.

The memory is kept by `ai server`, which runs in the background. The first command that needs it installs it as a systemd user service; without systemd, start it with `ai server run`. It also writes the summaries. `ai server status` tells how far it is, and `ai memory pause` and `ai memory resume` stop it and let it go on.

Given a word, `ai memory index` lists keywords: the words found in the same notes more often than chance would have it. Given a span, such as `2048+128` for the 128 notes from note 2048 on, it lists the words distinctive of those notes. For a word that no note has, it suggests words that are spelled much like it or contain it. `-m` sets how many it lists. Unlike `grep`, it counts whole words, ignores case, and joins the forms of a word, such as `license` and `licensed`.

### Rules

`ai rule` keeps a rule book that you and your agents share. Each rule is about an act, such as committing. It holds how binding it is (its hukm: wajib, mandub, mubah, makruh or haram) and what it says, and it may hold a condition (shart), something that stops it (mani') and the reason (hikma). The book is `~/ai/rule/book.toml`, which you may also edit by hand. Every change that `ai rule` makes to it is committed, with what you edited there since the one before.

In Claude Code, the plugin shows the agent the rules on the acts that a Bash command does, beside the command's result. It stops nothing. Only Bash commands are looked at.

### Threads

A thread is a named, long-running conversation in a project, such as `main` or `review`. Sessions attach to it, and every message, reply and tool call is recorded. The thread's view shows the newest turns in full and the older ones as summaries you can open. `ai thread index` lists keywords as `ai memory index` does, for a word or a span of turns. `/fold` ends a full session with a handoff and goes on in a new one, which starts from the memory and the thread's view.

`ai app` shows the threads in the store of `ai`'s server in a browser, under their projects. The threads of `ai thread` are not in that store yet, so for now the list is empty, and the field to write in, which stands under an open thread, cannot be reached. A click opens a thread at its newest part, with its Markdown rendered, and what comes to it shows at once. Under it you write to Claude Code or Codex, and each turn is added to the thread once it has ended. A message goes on in the session that is open on the branch that is shown, or begins a new one. Where that session is of the other harness, the new one gets a branch of its own. It writes nothing to `~/ai`, and only the browser that opens the address it prints is answered. When it starts, it can install or start the server's service, or stop an older server.

### Backup

`ai backup` backs up the transcripts of Claude Code, Codex, pi, DSH (DeepSeek Harness), Gemini, Antigravity, opencode and Hermes with [restic](https://restic.net). It keeps every snapshot, so a transcript can be restored after a harness rewrites or deletes it. A remote repository is optional and receives a copy of every snapshot.

For Antigravity, both the `agy` CLI and the desktop app, it takes each conversation's logs, files and database, the list of conversations and the prompts typed in the CLI, and leaves out logins, settings, caches and binaries. A database that a harness writes in place is never read as a file: `ai` copies it with SQLite first and backs up the copy, which stays in `~/.ai/backup-staging`.

`ai thread resume <name> --restore` puts back the files of a thread's newest session, then continues it. Other transcripts are restored with restic itself. The local repository is encrypted, and its password is in `~/.ai/backup.key` unless you set another. Keep a copy of that file elsewhere: the backup cannot be read without it.

## Needs

- git 2.36 or newer.
- [Claude Code](https://code.claude.com), for threads and, by default, for writing the summaries of the memory and the threads. Claude Sonnet writes them in the background, through `claude -p`, which uses your own Claude allowance. [Settings](#settings) shows how to use another model.
- [restic](https://restic.net), for `ai backup` only.
- [`claude-agent-acp`](https://github.com/agentclientprotocol/claude-agent-acp) and [`codex-acp`](https://github.com/agentclientprotocol/codex-acp), the adapters through which `ai` drives Claude Code and Codex, for that only. `claude-agent-acp` 0.120.1 needs Claude Code 2.1.327 or newer.

The Nix package brings git, restic and the two adapters; your own on `PATH` are used first. With `codex-acp` comes nixpkgs' own Codex, about 640 MiB, which `ai` never runs with the `codex-acp` of the flake's own nixpkgs, the only one it was tried with: it runs the Claude Code and the Codex that you installed.

## Install

With cargo, which also needs a C compiler:

```sh
cargo install --git https://github.com/hatimthayyil/ai-tools ai-tools --locked
```

The `ai-tools` on crates.io is an old version, 0.6.3, without most of what is described here.

Or with Nix:

```sh
nix profile add github:hatimthayyil/ai-tools
```

or with the flake's Home Manager module, `ai-tools.homeModules.default`, which installs `ai` and can run the backup as a systemd user service with the same build:

```nix
programs.ai-tools.enable = true;
services.ai-tools.backup.enable = true;
```

Threads also need the Claude Code plugin. The Nix package ships it in `<prefix>/share/ai/plugins`, where `<prefix>` is where the package is installed, such as `~/.nix-profile`:

```sh
claude plugin marketplace add <prefix>/share/ai/plugins
claude plugin install ai@ai
```

cargo does not install the plugin, so take it from a clone of this repository. Claude Code reads it from there: keep the clone, and update it when you update `ai`.

```sh
git clone https://github.com/hatimthayyil/ai-tools
claude plugin marketplace add ./ai-tools/plugins
claude plugin install ai@ai
```

In a session attached to a thread, the plugin turns off Claude Code's automatic compaction, so run `/fold` before the context fills. Attaching a session turns it off from then on, and detaching it leaves it to your settings again. To keep automatic compaction in threads too, set `"autoCompactEnabled": true` in Claude Code's `settings.json`.

## First steps

1. In the top directory of a project, a git checkout, run `ai init`. It makes `~/ai`, asks which harness (the program your agent runs in) threads start in, and makes the directory a project by writing an `ai.toml` there. Where Codex is installed, it also shows rules that let Codex run some commands of `ai` outside its sandbox, which blocks them otherwise, and writes them if you agree. Codex then has to name `ai` by the full path in them. After an update of `ai` that changes that path, run `ai init` again.

2. The first time, `ai init` also prints a block of instructions. Paste it at the top of your agent's `AGENTS.md` or `CLAUDE.md`; `~/.claude/CLAUDE.md` covers Claude Code in every project. It tells the agent how to read the memory and what to note.

3. Create a thread, and open Claude Code on it:

   ```sh
   ai thread new main
   ai resume main
   ```

4. Work as usual. Each turn is recorded in the thread as it ends. Run `/fold` when the context is nearly full, and `ai resume main` to come back later.

### Pi sessions

Pi has no plugin yet, but a Pi session can be attached to a thread by hand. Have Pi's model run `ai thread attach <name>`, and `ai thread sync` whenever the thread should catch up with the session: Pi tells `ai` which session it is only in the commands its model runs. From outside the session, add `--harness pi --session <id>` to either command.

`ai` looks for the session's file under `~/.pi/agent/sessions`, or where `PI_CODING_AGENT_DIR` or `PI_CODING_AGENT_SESSION_DIR` says. It does not read Pi's `--session-dir` flag or `sessionDir` setting, and `pi --session <path>` can give the file any name: name such a file with `--transcript <path>` after the session's id. A session whose file is not found is not attached, unless the thread already knows the file.

`ai` cannot yet start, resume or fold a Pi session, or sync one by itself. While a Pi session is the thread's newest, `ai thread resume <name>` needs `--harness claude`, which starts a Claude Code session from the thread's view.

## Settings

Your settings are in `~/.ai/ai.toml`. For example, to have another provider's model write the summaries, and to copy each backup to a remote repository:

```toml
[summariser]
backend = "api"
model = "deepseek/deepseek-flash"  # <provider>/<model>; its key is read from DEEPSEEK_API_KEY

[backup.remote]
repository = "s3:https://s3.example.com/bucket/ai"
password-command = "pass show backup/ai"
```

Claude Code, started by `ai resume`, keeps its temporary files in the project's `.ai/tmp`, and with them what agents write there for you to read. git ignores that folder, and ai never empties it. To keep them elsewhere, set `CLAUDE_CODE_TMPDIR` under `env` in `~/.claude/settings.json`.

## Commands

```sh
# Set up: run it in each project's top directory, a git checkout
ai init                        # ~/ai, the harness threads start in (it asks, or --harness claude), this project, Codex's rules for ai (it asks)

# Memory
ai memory note "<text>"        # record one short line
ai memory view                 # print the memory as one view
ai memory zoom <id>            # open a line of the view
ai memory grep <pattern>       # search every note, newest first
ai memory index <word|id>      # list the words found with a word, or distinctive of a span of notes

# Rules
ai rule view                   # print the rules by act, with each act's patterns
ai rule add <name>             # enter a rule: --act, --hukm and --says, with --shart, --mani and --hikma if it has them
ai rule change <name>          # change the fields you give of a rule
ai rule remove <name>          # take a rule out of the book
ai rule act <act> <pattern>    # set the patterns that identify an act in a Bash command, or --none

# Threads
ai thread new <name>           # create an empty thread
ai resume [name]               # continue a thread's newest session, or start one
ai thread list                 # list the project's threads and their sessions
ai thread view [name]          # print a thread's view
ai thread zoom <id>            # open a line of the view, or any turn
ai thread grep <pattern>       # search a thread, newest first
ai thread index <word|id>      # list the words found near a word, or distinctive of a span of turns
ai thread attach <name>        # attach this session to a thread
ai thread detach               # detach this session from its thread
ai thread rename <old> <new>   # rename a thread
ai thread move <thread> <to>   # move a thread to another project, its sessions with it
ai thread remove <name>        # remove a thread
ai thread backup               # where the transcripts each thread read are: backed up, not yet, or lost

# Backup
ai backup run                  # back up what every harness wrote since the last run
ai backup watch                # run again and again, a set time apart
ai backup status               # what is backed up, where to, and how the last run went
ai backup check                # have restic check the repositories

# Projects and the rest
ai view                        # the whole memory, the project's threads, then the thread's view
ai app                         # the threads in the store of ai's server, which has none of ai thread's yet, in a browser, for this machine only
ai git status                  # the GitButler workspace in plain text, from but status --json
ai page <view>:<part>          # print one part of a long output
ai commit                      # commit what waits to be committed to ~/ai
ai convert                     # take the memory that ai 0.21 kept as files to the server's store
ai completions <shell>         # print a completion script for bash, zsh, fish, elvish or powershell

# In a Claude Code session
/ai new <name> | attach <name> | detach  # create a thread, attach this session to one, or detach it
/fold [direction]              # write a handoff, then go on in a new session
/clear                         # Claude Code's own: the new session stays on the thread, with no view
/background                    # Claude Code's own: the session stays on the thread as it goes on in the background
/recall <message>              # a read-only fork briefs you from the memory, the thread and the repository
/catch-me-up [direction]       # Claude catches you up on what happened since your last message, with numbered items to answer
/pair [direction]              # send a brief to the thread's pair, <name>.pair, which checks its work; in the pair, send its critique back
/reply                         # quote Claude's latest answer into the prompt box
```

Each command's `--help` has the detail.

## Credits

`ai memory` ports Victor Taelin's [OptMem](https://github.com/VictorTaelin/OptMem) to Rust.

`ai` has two word tables built in, made from [VarCon](http://wordlist.aspell.net/) and the [English Speller Database](https://github.com/en-wl/wordlist). `ai app` sends the browser [Datastar](https://data-star.dev), which is built in too. `ai --notices` prints the notices of all three.

## Licence

[Apache-2.0](LICENSE). The word tables built into `ai` are made from others' data, and Datastar is its authors', on the terms in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

The adapter `claude-agent-acp` in the Nix package contains the Claude Agent SDK, which is not free software: Anthropic's [terms](https://code.claude.com/docs/en/legal-and-compliance) apply to it. So the adapter is marked unfree. The flake permits it, and its package and Home Manager module need no setting from you. If you build `nix/package.nix` with a nixpkgs of your own, permit the unfree package `claude-agent-acp` there, such as with `allowUnfreePredicate`.
