# ai-tools

`ai` is a command-line tool for people who work with AI coding agents over many sessions. It gives agents a memory that lasts, keeps each conversation whole across sessions, and backs up the transcripts.

It keeps its data as plain files in `~/ai`, a git repository of your own. Claude Code is the only harness supported for now.

## Features

### Memory

`ai memory` is one memory shared by every agent in every project. An agent records what it learns with `ai memory note`. Older notes are folded into a tree of summaries, so `ai memory view` prints the whole memory as one short page. Any line of that page opens into the notes it was made from, and `ai memory grep` searches every note.

### Threads

A thread is a named, long-running conversation in a project, such as `main` or `review`. Sessions attach to it, and every message, reply and tool call is recorded. The thread's view shows the newest turns in full and the older ones as summaries you can open. `/fold` ends a full session with a handoff and goes on in a new one, which starts from the memory and the thread's view.

### Backup

`ai backup` backs up the transcripts of Claude Code, Codex, pi, DSH, Gemini, opencode and Hermes with [restic](https://restic.net). It keeps every snapshot, so a transcript can be restored after a harness rewrites or deletes it. A remote repository is optional and receives a copy of every snapshot.

## Install

```sh
cargo install ai-tools
```

or with Nix:

```sh
nix profile add github:hatimthayyil/ai-tools
```

or with the flake's Home Manager module, `ai-tools.homeModules.default`, which installs `ai` and can run the backup as a systemd user service with the same build:

```nix
programs.ai-tools.enable = true;
services.ai-tools.backup.enable = true;
```

`ai thread` needs the Claude Code plugin, which the Nix package ships in `<prefix>/share/ai/plugins`, where `<prefix>` is where the package is installed, such as `~/.nix-profile`:

```sh
claude plugin marketplace add <prefix>/share/ai/plugins
claude plugin install ai@ai
```

The same folder holds a plugin for Codex, `plugins/codex`, which `.agents/plugins/marketplace.json` offers to Codex in place of the Claude Code plugin. It holds only its manifest for now, so there is nothing to install yet.

## Commands

```sh
# Set up: run it in each project's top directory, a git checkout
ai init                        # your memory, the harness threads start in (it asks, or --harness claude), this project

# Memory
ai memory note "<text>"        # record one short line
ai memory view                 # print the memory as one view
ai memory zoom <id>            # open a line of the view
ai memory grep <pattern>       # search every note, newest first

# Threads
ai thread new <name>           # create an empty thread
ai resume [name]               # continue a thread's newest session, or start one
ai thread list                 # list the project's threads and their sessions
ai thread view [name]          # print a thread's view
ai thread zoom <id>            # open a line of the view, or any turn
ai thread grep <pattern>       # search a thread, newest first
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
ai page <view>:<part>          # print one part of a long output
ai commit                      # commit what waits to be committed to ~/ai
ai convert                     # move what an earlier ai kept elsewhere into ~/ai
ai completions <shell>         # print a completion script for bash, zsh, fish, elvish or powershell

# In a Claude Code session
/ai new <name> | attach <name> | detach  # create a thread, attach this session to one, or detach it
/fold [direction]              # write a handoff, then go on in a new session
/clear                         # Claude Code's own: the new session stays on the thread, with no view
/recall <message>              # a read-only fork briefs you from the memory, the thread and the repository
/catch-me-up [direction]       # Claude catches you up on what happened since your last message, with numbered items to answer
/reply                         # quote Claude's latest answer into the prompt box
```

Each command's `--help` has the detail.

## Credits

`ai memory` ports Victor Taelin's [OptMem](https://github.com/VictorTaelin/OptMem) to Rust.

## Licence

[Apache-2.0](LICENSE)
