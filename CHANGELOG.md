# Changelog

## v0.21.1 - 2026-12-04

### Bug fixes

- **thread:** restore a thread that holds folders
- **signal:** a signal between a spawn and its hold still ends the group
- **memory:** a build ends at once when its store is gone

### Features

- **view:** list the project's threads before the thread's view
- **thread:** a thread's description, set in its settings

## v0.21.0 - 2026-12-03

### Upgrading

From 0.20, once on each machine that commits `~/ai`.

1. **Have git 2.36 or newer on PATH.** `ai` now runs `git` for every commit of `~/ai`, with `core.fsync = all` in `~/ai`'s git config, which an older git ignores without a word. The Nix package brings a git of its own, which `ai` runs when PATH holds none; a git of yours on PATH comes first, so it must be 2.36 or newer too.

2. **Delete a `HEAD.lock` or `index.lock` that a killed 0.20.0 left in `~/ai/.git`.** `ai` no longer removes them, and every commit fails until they are gone, naming the lock in git's own words. With no `ai` or `git` running in `~/ai`:

   ```
   rm -f ~/ai/.git/HEAD.lock ~/ai/.git/index.lock
   ```

From 0.20, for every `ai.toml` and for anyone, script or agent instructions that run `ai backup threads`.

1. **Take `reports-to` out of every `[threads.<name>]` table:** your own `~/.ai/ai.toml`, each project's `ai.toml`, and each project's private settings, `~/ai/projects/<project>/ai.toml`. `ai` no longer reads it, and a command that reads that thread's table refuses it as an unknown key. This lists each line that still sets it, with your projects' own files in place of `~/code/*/ai.toml`:

   ```
   grep -nsE 'reports-to' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

2. **Run `ai thread backup` where you ran `ai backup threads`.** It prints the same report, with the same exit codes. This release has no `ai backup threads`: change every script, alias and agent instruction that calls it.

From 0.20, for every `ai.toml`.

1. **Delete the `[summariser.witness]` table, with any `[summariser.witness.keys]`:** your own `~/.ai/ai.toml`, each project's `ai.toml`, and each project's private settings, `~/ai/projects/<project>/ai.toml`. `ai` no longer checks summaries with a second model, and a command that reads `[summariser]` refuses the table as an unknown key, so no summaries are built until it is gone. This lists each line that still opens it, with your projects' own files in place of `~/code/*/ai.toml`:

   ```
   grep -nsE '^[[:space:]]*\[[[:space:]]*summariser[[:space:]]*\.[[:space:]]*witness' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

From 0.20, for every `ai.toml`, and for anyone, script or service that sets `AI_MEMORY_SUMMARISE` or `AI_MEMORY_LOG`.

Each step names a key that `ai` no longer reads: a command that reads its table refuses it as an unknown key until it is renamed. Change your own `~/.ai/ai.toml`, each project's `ai.toml`, and each project's private settings, `~/ai/projects/<project>/ai.toml`. Each grep lists the lines that still set the old key, with your projects' own files in place of `~/code/*/ai.toml`.

1. **`[thread] gc-after-mib = 32` becomes `[store] gc-threshold = "32 MiB"`.** The new table holds the one key, a size with its unit in the value: a number and one of B, KiB, MiB, GiB or TiB, such as "32 MiB" or "1 GiB". A bare number and the decimal units ("32 MB", "32M") are refused. `gc-after-mib = 0` becomes `gc-threshold = "0 B"`.

   ```
   grep -nsE 'gc-after-mib' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

2. **In `[thread.view]`, `total` becomes `entries`, `latest` becomes `itemised`, `recent` becomes `quoted` and `single` becomes `one-line`.** `entries` counts the view's entries, where a quoted or itemised turn is one entry however many lines it prints.

   ```
   grep -nsE '^[[:space:]]*([a-z.[:space:]]*\.)?[[:space:]]*(total|latest|recent|single)[[:space:]]*=' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

3. **`[memory] entry-chars` becomes `[memory] note-chars`.**

   ```
   grep -nsE 'entry-chars' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

4. **`[summariser.keys]` becomes `[summariser.key-commands]`.** Only your own `~/.ai/ai.toml` may hold it.

   ```
   grep -nsE '^[[:space:]]*(\[[[:space:]]*summariser[[:space:]]*\.[[:space:]]*keys[[:space:]]*\]|(summariser[[:space:]]*\.[[:space:]]*)?keys[[:space:]]*=)' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

5. **`[backup] folders` becomes `[backup] extra-folders`.** Only your own `~/.ai/ai.toml` holds `[backup]`.

   ```
   grep -nsE '^[[:space:]]*(backup[[:space:]]*\.[[:space:]]*)?folders[[:space:]]*=' ~/.ai/ai.toml
   ```

6. **`[thread] background` becomes `[thread] summarise-in-background`, and `AI_MEMORY_SUMMARISE=0` becomes `[memory] summarise-in-background = false`.** Both keys default to true. `ai` no longer reads `AI_MEMORY_SUMMARISE`: where a script, service or shell sets it to 0, set the key in `ai.toml` instead.

   ```
   grep -nsE '^[[:space:]]*(thread[[:space:]]*\.[[:space:]]*)?background[[:space:]]*=' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

7. **`AI_MEMORY_LOG` becomes `AI_LOG`.** It filters the logs of the memory's, the threads' and the notes' summarisers, as an `EnvFilter`, default `info`. `ai` no longer reads `AI_MEMORY_LOG`: rename it wherever a script, service or shell sets it.

From 0.20, for every Home Manager configuration that imports `ai-tools.homeModules.default`.

1. **`services.ai-tools.package` becomes `programs.ai-tools.package`.** The module no longer has `services.ai-tools.package`, and Home Manager refuses a configuration that sets it.

2. **To have the module install `ai`, set `programs.ai-tools.enable = true`, and remove any other install of it**, such as a `nix profile` entry (`nix profile list` shows it, `nix profile remove ai-tools` removes it). One build then serves the command line and `services.ai-tools.backup`, with its shell completions and man pages.

### Breaking changes

- **repo:** commit ~/ai through git, synced to disk

> every commit now needs `git` on PATH, where only
`git gc` did; without it a commit fails and says so. A git older than
2.36 ignores `core.fsync`.

- **config:** delete the reports-to hierarchy

> an ai.toml whose `[threads.<name>]` sets reports-to is
refused as any unknown key is, by the commands that read that thread's
table.

- **thread:** ai backup threads becomes ai thread backup

> ai backup threads is gone; run ai thread backup.

- **summariser:** remove the witness

> `[summariser.witness]` is no longer read, and an ai.toml
that sets it is refused with the unknown-field error.

- **store:** set the gc threshold of ~/ai in [store] gc-threshold, a size with its unit

> [thread] gc-after-mib = 32 is now [store] gc-threshold = "32 MiB"; the old key
is refused as unknown.

- **thread:** name [thread.view]'s counts itemised, quoted and one-line

> [thread.view] latest is now itemised, recent is now quoted and single is now
one-line; the old keys are refused as unknown.

- **memory:** name the note length [memory] note-chars

> [memory] entry-chars is now note-chars; the old key is refused as unknown.

- **summariser:** name the table of API key commands [summariser.key-commands]

> [summariser.keys] is now [summariser.key-commands]; the old table is refused as
an unknown key of [summariser].

- **backup:** name the folders backed up besides the harnesses' [backup] extra-folders

> [backup] folders is now extra-folders; the old key is refused as unknown.

- **settings:** switch background summarising with summarise-in-background, for threads and memory

> [thread] background is now summarise-in-background, and the old key is refused
as unknown. AI_MEMORY_SUMMARISE=0 is now [memory] summarise-in-background = false in ai.toml; the
variable is no longer read.

- **log:** filter the summarisers' logs with AI_LOG

> AI_MEMORY_LOG is now AI_LOG; the old variable is no longer read.

- **thread:** name the number of entries in the view [thread.view] entries

> `[thread.view] total` is now `[thread.view] entries`. A
file that sets `total` is refused as setting an unknown key.

- **threads:** read `[threads.<name>]` through schematic

> a mistake in one thread's `[threads.<name>]` table now
stops ai thread resume and every command that reads thread settings for
any thread, not only for that one.

- **nix:** the Home Manager module installs ai with programs.ai-tools.enable

> services.ai-tools.package is removed; set
programs.ai-tools.package instead.

### Bug fixes

- **memory:** run the compactor's calls in a summariser pool, so a panic fails the call
- **notes:** run the summary calls in a summariser pool, so a panic fails the build
- treat a broken pipe on stdout as success for every command
- **thread:** stop claude agents --json after a minute
- **command:** end the programs ai runs in their own process group when ai ends
- **notes:** spell the placeholder as threads do
- **error:** print a plain line when stderr is not a terminal
- **repo:** keep the user's git settings out of git gc on ~/ai
- **backup:** search explicit snapshots without --host

### Features

- **cli:** ai completions prints a shell completion script
- **cli:** ai man writes the man pages
- **error:** print every error through miette, a settings file's mistake at its line
- **settings:** show a project's [backup] at its header

## v0.20.0 - 2026-11-30

### Upgrading

From 0.19, for anyone, script or agent instructions that run `ai memory grep`, `ai notes grep` or `ai agent grep`.

1. **Write patterns as basic regexes, or pass `-E`.** A pattern is read as GNU grep reads one: a bare `|`, `(`, `)`, `{`, `}`, `+` or `?` matches itself, and `\|`, `\(…\)`, `\{m,n\}`, `\+` and `\?` are the operators. `-E` keeps an extended regex as before. Back-references and `-P` are refused, with exit status 2.

2. **Add `-i` where case should not matter.** Case matters unless `-i`; smart case and `-s` are gone.

3. **Write `--fields` in full.** Its short form `-o`, on `ai memory view`, `zoom` and `grep`, is gone.

4. **Read the exit status as grep's.** A grep that finds nothing prints "No match." and exits 1; one that fails exits 2.

5. **Add the new paragraph to your agent instructions.** The block `ai memory init` prints now says, after "The user's latest words override it.":

   ```
   Search it with `ai memory grep <pattern>`, which takes grep's patterns
   and flags. Its output is bounded; don't pipe it through head, tail or
   grep.
   ```

From 0.19, once on each machine, before agents run on this release.

1. **Run `ai convert`.** This release keeps the memory as files in `~/ai/memory` and no longer reads `refs/ai/memory` of `~/ai`, where 0.19 kept it. Until the memory is converted, every `ai memory` command and `ai view` refuse, naming `ai convert`. Every run converts the memory first, whatever directory it is given, waiting for a summariser of 0.19 still running to finish, and commits `~/ai/memory` to `~/ai`.

2. **Keep the ref, or delete it.** `refs/ai/memory` stays in `~/ai` unchanged, its commits the memory's history, and `ai` never deletes it. Once you have checked the conversion, deleting it is your choice: `git -C ~/ai update-ref -d refs/ai/memory`.

3. **Upgrade any older `ai`.** An ai 0.19 pinned in a project still reads and writes `refs/ai/memory`; once `~/ai/memory` holds notes, this release reads nothing it writes there.

4. **Drop `$AI_MEMORY_DIR` and `$AI_NOTES_DIR`.** `ai` no longer reads either: every command uses the memory in `~/ai/memory` and the notes in `~/.ai/notes`. A memory or notes kept in a folder they named are not found, and `ai convert` converts neither. `$AI_HOME` moves `~/ai` and `~/.ai` instead: set to an absolute path, `ai` uses `$AI_HOME/ai` and `$AI_HOME/.ai` in their place.

From 0.15 to 0.18, first install 0.19.0 and follow the Upgrading steps of each release after yours up to 0.19.0, `ai convert` included. Then run 0.19.0's `ai memory view` once, which brings an older memory to format 3: this release's `ai convert` reads only a format-3 memory in `~/ai`, and refuses, changing nothing, one of another format or one still in `~/.ai/memory`. Then upgrade as from 0.19.

From 0.14 or earlier, first install a release from 0.15 to 0.17 and follow the Upgrading steps of each release after yours up to it: `ai convert` reads a project's agents only as those releases keep them. Then upgrade as from 0.15 to 0.18.

From 0.19, for anyone, script or agent instructions that read `ai view` or `ai thread view` inside a session attached to a thread.

1. **Expect the view to end at the last turn that ended.** A view only reads the thread now. The plugin copies each turn into the thread when it ends, so the turn in progress, the one that runs the view, is not in it.

2. **Run `ai thread sync-session` first where you need the turn in progress.** It copies the session's new entries into its thread, as the view did before. That matters after Claude Code compacts a session mid-turn, and in a session whose turn ends the plugin does not see, as under managed settings that withhold them: there the thread grows only when something syncs it.

3. **Convert nothing.** The threads are stored as before.

From 0.19, for anyone, script or agent instructions that run `ai agent`, for every `ai.toml`, and once on each machine, before agents run on this release.

1. **Call `ai thread` where you called `ai agent`.** `ai agent …` is now `ai thread …`, its `-a/--agent NAME` is now `-t/--thread NAME`, and `ai agent commit` is now `ai commit`. This release has no `ai agent`: change every script, alias and agent instruction that calls it.

2. **Rename the old tables in every `ai.toml`:** your own `~/.ai/ai.toml`, each project's `ai.toml`, and each project's private settings, `~/ai/projects/<project>/ai.toml`.
   - `[agent]` becomes `[thread]`;
   - `[agent.view]` becomes `[thread.view]`;
   - each `[agents.<name>]` becomes `[threads.<name>]`;
   - `background` moves from `[chat]` into `[thread]`, and `[chat]` goes.

   This lists each line that still opens or sets an old table, with your projects' own files in place of `~/code/*/ai.toml`:

   ```
   grep -nsE '^[[:space:]]*(\[[[:space:]]*)?(agents?|chat)[[:space:]]*[].=]' ~/.ai/ai.toml ~/ai/projects/*/ai.toml ~/code/*/ai.toml
   ```

3. **Run `ai convert` on each machine, then restart its Claude Code sessions.** After converting the memory, it moves every project's threads from `~/ai/projects/<project>/agents/threads/` to `~/ai/projects/<project>/threads/`, and this machine's files for them from `~/.ai/agents/<project id>/` to `~/.ai/projects/<project id>/`. Until it runs, every command that opens a project's threads refuses, naming `ai convert`. On a second machine, pull the converted `~/ai` first, then run `ai convert`. A session started before the upgrade still runs the 0.19 plugin, which calls `ai agent`.

4. **Restore a thread from an older commit by hand.** `ai thread restore <name> --commit <commit>` refuses a commit from before this release. Put the thread's folder back where that commit holds it, then have `ai convert` move it:

   ```
   git -C ~/ai restore --source=<commit> -- projects/<project>/agents/threads/<name>
   ai convert
   ```

   If a thread of the project already has the name, move the restored folder to a free name in `agents/threads/` before running `ai convert`.

5. **Commit in `~/ai` only through `ai`.** `~/ai` now refuses `git commit` and merge commits made by hand. Change any script that commits there.

### Breaking changes

- **grep:** read patterns and flags as GNU grep does

> a grep's pattern is a basic regex, as grep's: write `a\|b`, `\(…\)`, `\+` and `\?`, or pass -E. Case matters unless -i; smart case and -s are gone. --fields, on view, zoom and grep, lost its short form -o. A grep that finds nothing exits 1, and one that fails exits 2.

- **memory:** keep the memory in files

> this ai reads no refs/ai/memory. A memory kept there is
refused, by every ai memory command, init among them, until ai convert moves
it into ~/ai/memory. ai convert no longer moves a memory from ~/.ai/memory.

- **memory:** drop AI_MEMORY_DIR

> ai no longer reads AI_MEMORY_DIR. A memory kept in the
folder it named is not found: every command uses the one in
~/ai/memory.

- **notes:** drop AI_NOTES_DIR

> ai no longer reads AI_NOTES_DIR. Notes kept in the
folder it named are not found: every command uses ~/.ai/notes. AI_HOME
moves ~/ai and ~/.ai, the notes with them, instead.

- **repo:** ai commit commits ~/ai

> `ai agent commit` is now `ai commit`.

- **thread:** ai agent becomes ai thread

> `ai agent` is now `ai thread`, and its `-a/--agent`
flag is now `-t/--thread`. In every ai.toml, rename `[agent]` to
`[thread]`, `[agent.view]` to `[thread.view]` and `[agents.<name>]` to
`[threads.<name>]`, and move `[chat] background` into `[thread]`; a
file that still holds an old table fails every command that reads
settings.

- **repo:** refuse hand commits in ~/ai

> git commit, and git merge's merge commits, are refused in ~/ai; only ai commits there.

- **thread:** read a view without syncing the session

> ai view and ai thread view no longer show a turn that has not been synced. Mid-turn, the turn in progress is missing from the view until it ends; run `ai thread sync-session` first to read it there.

- **thread:** keep threads in `projects/<p>/threads`

> a thread store of format 6, in
`~/ai/projects/<project>/agents` and `~/.ai/agents/<project id>`, is
refused until `ai convert` converts it.

### Bug fixes

- **agent:** refuse a session resume can't continue, and restore only when asked
- **git:** remove the git locks an ai cut short left, and no other
- **repo:** move HEAD only once the index matches it, so a git commit by hand never takes back ai's
- **memory:** list grep's matches newest first
- **agent:** print grep's newest match first
- **jsonl:** sync each append to disk
- **config:** read the user's settings from the homes in use
- **thread:** use the homes a command is given
- **eval:** read the compactor eval's notes and trees from the memory's files

### Features

- **convert:** convert the memory ref to files
- **config:** AI_HOME moves ~/ai and ~/.ai
- **thread:** resume a default thread, main unless ai.toml says otherwise
- **convert:** move threads into `projects/<p>/threads`

## v0.19.0 - 2026-11-24

### Upgrading

From 0.18, once on each machine, before agents run on this release. Close every agent session first, so no hook runs `ai` halfway through. A memory that `$AI_MEMORY_DIR` names stays whole in its directory and needs none of this.

1. **Know what moves.** The memory's ref, `refs/ai/memory`, is kept in `~/ai`'s git repository, with its whole history. This machine's files of the memory stay in `~/.ai/memory`, outside git: `origin`, locks, logs, recorded calls and usage.

2. **Have `git` on your PATH,** and let no `ai` be writing or summarising the memory: `ai convert` refuses while one is, naming the lock it holds.

3. **Run `ai convert`.** Every run moves the memory first, whatever directory it is given, making `~/ai` a repository if there is none. `ai convert --dry-run` changes nothing and prints `memory: would convert N messages (M commits) from ~/.ai/memory to ~/ai.`; without `--dry-run` it prints `memory: converted …`, and a later run prints `memory: already converted to ~/ai.` No `ai memory init` is needed afterwards. Until the memory is converted, every `ai memory` command and `ai view` refuse, naming `ai convert`.

4. **Delete the old repository once you have checked the conversion.** Its git files are kept as `~/.ai/memory-converted.git`, still a repository and no longer read. `ai` never deletes it.

5. **Name `~/ai` in the backup.** `ai backup` saves `~/ai` only when `[backup] folders` in your own `~/.ai/ai.toml` names it:

   ```toml
   [backup]
   folders = ["~/ai"]
   ```

   An entry naming `~/.ai/memory` now saves this machine's files of the memory, and no notes.

6. **Upgrade any older `ai`.** One pinned in a project still reads `~/.ai/memory`, which is no longer a repository: its `ai memory` commands fail with "No memory at ~/.ai/memory", and its `ai memory init` refuses the directory as not empty.

### Breaking changes

- **memory:** keep the memory's ref in ~/ai

> ai memory reads refs/ai/memory in ~/ai. A memory at
~/.ai/memory is refused until it is converted.

### Bug fixes

- **git:** move a store's ref with ai's own compare-and-swap
- **repo:** commit as git does, so git run by hand beside ai loses nothing

### Features

- **plugin:** turn Claude Code's automatic compaction off
- **convert:** move the memory from ~/.ai/memory into ~/ai

## v0.18.4 - 2026-11-18

### Bug fixes

- **error:** tell a gix error tree on one line
- **repo:** write ~/ai's index without git's index.lock
- **agent:** don't warn when Claude Code rewrites a subagent's meta file

## v0.18.3 - 2026-11-18

### Bug fixes

- **agent:** make hooks' commits in a committer outside their processes

### Features

- **agent:** count a plugin's prompt sent as the user's words as theirs
- **plugin:** /fold has Claude write a handoff before it folds
- **plugin:** `/fold <direction>` aims the handoff and starts the new session on it

## v0.18.2 - 2026-11-17

### Bug fixes

- **cli:** print the whole error chain
- **repo:** remove git's lock files when a signal ends ai

## v0.18.1 - 2026-11-17

### Bug fixes

- **backup:** say whether ai backup watch is running
- **nix:** link the system aws-lc and sqlite, as nixpkgs' cargo hook now asks

## v0.18.0 - 2026-11-12

### Upgrading

From 0.17, once on each machine, before agents run on this release. Close every agent session first, so no hook runs `ai` halfway through.

1. **Back up the harnesses' transcripts.** Threads keep no copy of a session's files: the harness's own files and the backup hold those bytes. Enable `services.ai-tools.backup` in Home Manager (or run `ai backup run` yourself), set `[backup]` in your own `~/.ai/ai.toml` if its defaults don't suit, and `[backup.remote]` for a copy off this machine. Run `ai backup run` once and check `ai backup status` before converting.

2. **Let `~/ai` be made, or make it.** `ai` makes `~/ai` a git repository on its first write. If `~/ai` already exists and holds files, make it a repository first (`git init ~/ai`); a `~/ai` that holds files but is no repository is refused. Give it a remote of your own if it should leave this machine.

3. **Convert each project.** `ai convert --dry-run ~/code/*/` tells what it would do for every project there; run it again without `--dry-run`. With no directory, it converts the current directory's project. For each project whose `.ai/local/` holds agents or private settings, it moves them to `~/ai/projects/<project>/`, relinks `ai.local.toml` and commits `~/ai`, naming any session file it had to write back into the harness's files. Until a project is converted, the commands that open its agents, hooks and `/fold` included, and `ai init` refuse it, naming `ai convert`.

4. **Keep `.ai/local/`.** It is the project's private working data and stays ignored by the project's git; `ai init` adds `/.ai/local/` to `.gitignore` where it is missing. `ai convert` never changes or removes it; the agents in it are no longer read once converted, and once you have checked the conversion, are yours to delete.

5. **Give each API provider its key** if the summariser runs on `backend = "api"`: `[summariser.keys]` in your own `~/.ai/ai.toml` maps each provider to a command that prints its key, such as `deepseek = "pass show api/deepseek"`. Without it, the provider's usual environment variable is read.

6. **Fold with `/fold`.** It replaces the conversation as bare `/ai` did, and takes no arguments. Bare `/ai` now prints its usage.

7. **Drop any permission rule that names `mcp__ai__compress`.** The model no longer has that tool, so asking it in words no longer folds.

### Breaking changes

- **agent:** keep threads in ~/ai, pointing at the harness files

> agent stores are format 6, in `~/ai/projects/<project>/agents/`, and a project's private settings are `~/ai/projects/<project>/ai.toml`. A store ai 0.17 kept in .ai/local is refused until moved; see the upgrade notes.

- **plugin:** fold with /fold, and drop the model's compress tool

> bare /ai no longer folds; type /fold. The model no longer has the compress tool (mcp__ai__compress).

### Bug fixes

- **repo:** write the index before HEAD moves in a commit
- **memory:** keep system prompt files in the cache, not a folder per process
- **config:** fail only the commands that read a broken setting
- **config:** read a project's private settings by its id, and check its name before minting one
- **plugin:** show what an ai agent command that went through warned of
- **repo:** write the index before HEAD moves in commit_paths
- **summariser:** say why no summariser starts, where it would be started
- **summariser:** make an agent build's backend only once it holds the thread's lock
- **agent:** close the gaps a review found in attaching, renaming, removing and restoring
- **plugin:** report a cancelled fold as cancelled, not as a TypeError
- **cli:** wrap help text at word boundaries

### Features

- **config:** read reports-to and compile it into read grants
- **agent:** rename an agent with ai agent rename
- **agent:** name each agent's Claude Code sessions by its address
- **backup:** back up every harness's transcripts with restic, and read a thread's bytes back from it
- **agent:** remove an agent with ai agent remove
- **summariser:** read each provider's API key from its command in your own ai.toml
- **agent:** carry a thread into the session /fold starts
- **convert:** convert what ai 0.17 kept with ai convert, outside ai's library
- **plugin:** `/recall <message>` briefs you on what you want to work on
- **plugin:** /fold goes on in a new session
- **reply:** ai reply quotes the assistant's answers, ready to reply inline
- **plugin:** /reply quotes an answer into the prompt box
- **plugin:** name a session attached in place by its agent's address

## v0.17.0 - 2026-10-28

### Breaking changes

- **agent:** make build --dry-run print the plan only; --preview writes without storing
- **memory:** rebuild into a copy of the current tree, switch once built

> the memory store moves to format 3, which installed ai releases cannot read.
New `tree` commands: list, rebuild, reroll, use, drop, diff.

### Bug fixes

- **memory:** switch trees without copying, rebuild long messages, finish an interrupted copy

### Features

- **summariser:** write summaries through a provider API with backend = "api"
- **summariser:** set thinking effort and parallel calls in [summariser]
- **summariser:** check every summary with a witness model in [summariser.witness]
- **build:** show the plan, a bar per level and each summary as it is written
- **build:** show [summariser] jobs in ai agent build's plan

## v0.16.0 - 2026-10-26

### Breaking changes

- **agent:** size the view by counts in [agent.view]

> [agent.view] lines is removed; use total.

- drop ai/comments

### Bug fixes

- **agent:** keep hashes and work minutiae out of thread summaries
- **memory:** keep hashes and ids out of memory summaries
- **agent:** reword the thread summariser prompt around its future reader
- **memory:** reword the compaction prompt around its future reader
- **memory:** remind agents to recall before acting, not to note

### Features

- **agent:** number summariser input within its turn
- **view:** reword the memory and thread headers, kept as text files
- **memory:** print the tightened memory instructions from ai init

### Performance

- **jsonl:** split lines with memchr

## v0.15.0 - 2026-10-24

### Upgrading

From 0.14, do these once, before any `ai` command of this release runs. Close agent sessions first, so no hook runs `ai` halfway through. Where `$AI_CHAT_DIR` or `$AI_FILES_DIR` is set, use it in place of `~/.ai/chat` or `~/.ai/files`; neither is read any more.

1. **Move the summariser's model to `[summariser]`.** In `~/.ai/ai.toml`, and in any project's `ai.toml` that sets `model` under `[chat]`:

   ```toml
   [summariser]
   model = "sonnet"
   ```

   A `model` left under `[chat]` fails every command as an unknown key. `$AI_MEMORY_MODEL` is no longer read; set `[summariser] model` instead.

2. **Move `view-lines` to `[memory.view] lines`.** In the same files, replace

   ```toml
   [memory]
   view-lines = 96
   ```

   with

   ```toml
   [memory.view]
   lines = 96
   ```

   A file that still sets `view-lines` fails to load.

3. **Move each project's agents into the project.** Threads move from `~/.ai/chat/<project id>/` to `.ai/local/agents/` in the project's main checkout. In the main checkout of every project that has threads (not in a linked worktree):

   ```sh
   id=$(ai init)
   mv ~/.ai/chat/"$id" .ai/local/agents
   ```

   `ai init` prints the project's id, creates `.ai/local/ai.toml`, links `ai.local.toml` to it, and adds `/.ai/local/` and `/ai.local.toml` to `.gitignore`. Commit the `.gitignore` change. Once every project's threads are moved, remove `~/.ai/chat`.

4. **Convert each project's agents to format 4.** Each growing file of an agent's thread is now a directory of 1 MiB segments, and a format-3 store is refused, by hooks and `/ai` too, until it is converted. In each project with agents, run any `ai agent` command on a terminal, such as `ai agent list`, and answer `y` when it asks to convert. It converts the store, checking every byte, and commits `.ai/local` once as `ai agent: convert to format 4`. Answering `n` leaves the store unchanged.

5. **Delete the file summaries.** `ai files` is gone, so nothing reads them:

   ```sh
   rm -rf ~/.ai/files
   ```

6. **Use `ai agent` in place of `ai chat`** in scripts and shell aliases, with `-a <name>` in place of `-t <name>`, and `ai agent resume <name>` in place of `start`.

### Breaking changes

- **config:** `[summariser]` chooses the backend and model for every summary
- **agent:** `ai agent` replaces `ai chat`, and only `ai agent new` creates an agent

> `ai chat` is removed; run `ai agent` wherever you ran
`ai chat`, in scripts and shell aliases too. Existing threads are agents
already; create a new one with `ai agent new <name>` before
`/ai attach <name>` or `ai agent resume <name>`.

- **agent:** `-a/--agent` names the agent, and `grep` takes several

> use `-a <name>` where you used `-t <name>`.

- **agent:** an agent's thread lives in its project, shared by its worktrees

> threads are no longer read from `~/.ai/chat`; the upgrade
steps move them into each project. `$AI_CHAT_DIR` is no longer read.

- **agent:** `ai agent resume` starts a new session when there is none to continue

> `start` is gone; `ai agent resume <name>` takes its place.

- **memory:** `ai memory view`'s size is `[memory.view] lines`
- remove `ai files`
- **agent:** an agent's growing files are kept in 1 MiB segments
- **page:** paged output continues with `ai page <view>:<part>`

### Bug fixes

- **plugin:** /ai refuses where Claude Code withholds its session events

### Features

- **plugin:** the package ships a Claude Code marketplace for its plugin
- **config:** `ai.local.toml` overrides a project's settings for one user
- **config:** `[agents.<name>]` names an agent's instructions and worktree
- **config:** an agent's instructions resolve from the file that names them
- **agent:** an agent's sessions run in its worktree with its instructions
- **plugin:** `/ai new <name>` creates an agent and attaches the session to it
- **plugin:** `/ai` compacts an unattached session into the memory alone
- **config:** an agent's instructions add up across settings files
- **config:** a linked worktree reads the main checkout's `ai.local.toml`
- `ai resume <name>` is `ai agent resume <name>`
- **agent:** `[agent.view] lines` sets how many lines the view folds older turns into
- a project's private store is a git repository
- **agent:** a project's private store commits on events, such as `/ai` or a session's end
- **project:** a project's private data lives in `.ai/local`, and `ai.local.toml` links there
- **memory:** a note may run 40 characters past `entry-chars`
- text limits count characters, not bytes
- **agent:** `/ai` waits however long its lines take, and Esc stops it

## v0.14.0 - 2026-10-22

### Upgrading

From 0.13, do these once, before any `ai` command of this release runs. Close agent sessions first, so no hook runs `ai` halfway through. Where `$AI_MEMORY_DIR` or `$AI_CHAT_DIR` is set, use it in place of `~/.ai/memory` or `~/.ai/chat`.

1. **Copy memory's origin.** The memory store's id moves from the store's git config to a plain file:

   ```sh
   git --git-dir ~/.ai/memory config ai.memory.origin > ~/.ai/memory/origin
   ```

   Every memory note records this id. Without the file, the store mints a new id when it next opens, and every later note looks as if it came from another store.

2. **Move settings to `ai.toml`.** `ai` no longer reads git config. Yours go in `~/.ai/ai.toml`; a project's `ai.toml` overrides them key by key.

   | Old git config key | Where it was set | `ai.toml` |
   |---|---|---|
   | `ai.chat.model` | the repo | `model` in `[chat]` |
   | `ai.chat.background` | the repo | `background` in `[chat]` |
   | `ai.memory.viewLines` | the memory store | `view-lines` in `[memory]` |
   | `ai.memory.entryChars` | the memory store | `entry-chars` in `[memory]` |

   For example:

   ```toml
   [chat]
   background = false

   [memory]
   view-lines = 96
   ```

   `ai memory config` only prints the sizes now; edit `ai.toml` to change them.

3. **Make each project.** Chat and `ai files` now need a project: the directory of the nearest `ai.toml`, holding an id that `ai init` mints. In each repository where you used `ai chat`, at its top directory:

   ```sh
   old=$(git config ai.root)
   new=$(ai init)
   mv ~/.ai/chat/"$old" ~/.ai/chat/"$new"
   ```

   Commit the `ai.toml` that `ai init` writes, so every clone shares the id. On another machine, pull it first; the same three lines then move that machine's store. Where `git config ai.root` prints nothing, that repository has no chat to move, and `ai init` alone is enough.

4. **Remove the old keys.** Nothing reads them now:

   ```sh
   git config --remove-section ai.chat
   git config --unset ai.root
   git --git-dir ~/.ai/memory config --remove-section ai.memory
   ```

   Run the first two in each repository; each fails harmlessly where nothing is set.

### Breaking changes

- **notes:** name notes `<id>--<slug>.md`, as Denote does
- read settings from ai.toml instead of git config

> ai.chat.model, ai.chat.background,
ai.memory.viewLines, ai.memory.entryChars and ai.memory.origin in git
config are no longer read; `ai memory config NAME=VALUE` is gone.

- find the project through ai.toml and its minted id

> chat and files need `ai init`; their stores move from
`<root commit>` to `<project id>`, and memory's `root` field becomes
`project`.

### Features

- **files:** store file summaries by content hash
- **files:** walk a project's text files into a Merkle tree
- **files:** summarise files and directories at their byte sizes
- **files:** build and view a project's file summaries

## v0.13.1 - 2026-10-21

### Bug fixes

- **memory:** the Nix build no longer fails the init test

## v0.13.0 - 2026-10-21

### Bug fixes

- **memory:** the parent-death test reads the pid file only once it is whole
- **memory:** the call-record test writes its stub claude through a child process

### Features

- **chat:** a fork's report opens its own turn, from the fork's description

## v0.12.0 - 2026-10-21

### Breaking changes

- rename wake to view, summarise to build, ai.chat.summarise to ai.chat.background

### Bug fixes

- **memory:** summariser calls use Claude Code's prompt cache
- **chat:** hide plugin-only flags from help; name attach's argument

### Features

- **chat:** ai chat list shows threads newest first
- ai chat and ai memory alone print their view
- **chat:** the view names its branch when the thread has several
- **chat:** a thread is named, else attached, else the only one, else picked on a terminal
- one paging rule for ai view, ai memory view and ai chat view
- **chat:** summary line targets scale with the AI's words and tool calls
- zoom and grep print whole on a terminal, else in parts pinned by --part --at
- **chat:** a turn's work is summarised apart from its message and final reply
- **chat:** the view is one list of every turn, detail growing toward the present

## v0.11.0 - 2026-10-20

### Bug fixes

- release file locks explicitly on drop
- **chat:** view writes no line; an unsummarised turn shows its message
- **memory:** word target leaves room below the byte limit
- **memory:** word target reads about 60 words
- **chat:** a snapshot reads the records before the items they name
- **memory,chat:** summarisers see a 50-word target, never the 512-byte ceiling

### Features

- **chat:** the view header says when to zoom
- **compact:** state a word target with the byte limit
- **chat:** a turn closes where the harness ends it
- **plugin:** /ai compacts into the thread view; /compact stays Claude Code's
- **chat:** one failure rule for summary lines
- **chat:** ai chat summarise shows its progress on a terminal
- **memory:** keep every summariser call whole; log its tokens and cost
- ai view prints the whole memory, then the session's thread; /ai compacts into it

### Performance

- count chat list turns from item heads and kind tags

## v0.10.0 - 2026-10-19

### Bug fixes

- archive complete chat sources and retry fresh observations
- require explicit chat detachment and serialize session ownership
- confirm legacy chat imports through normal terminal commands
- restrict chat import confirmation to foreground jobs
- catch up before detaching a chat session

### Features

- keep chat stores in ~/.ai/chat by root commit

## v0.9.0 - 2026-10-16

### Bug fixes

- **notes:** no repeated summaries in single-child chains; claims-only gists
- **chat:** sync and compact once Claude Code has flushed its transcript
- **chat:** compact waits for a running nap instead of building its lines
- **chat:** summarise names a failed line by its printed id

### Features

- **notes:** ai notes layer 1: store, add, mv, link, summaries, grep, view, zoom, show
- **notes:** required note titles; view collapses single-child chains
- **chat:** Claude Code plugin for ai chat
- **chat:** harness-neutral item model
- **chat:** Claude Code transcript adapter
- **chat:** messages from other agents are work items
- **chat:** thread store in repo git and session sync
- **chat:** the view: fold, user rail, open exchange; zoom
- **chat:** ai chat CLI and the Claude Code launcher
- **chat:** write many lines at once, read all lines, nap log path
- **chat:** roll-up compactor
- **chat:** the roll-up behind compact, sync and nap; one item renderer
- **chat:** ai chat resume passes claude args
- **chat:** seed a launched session with its thread's view
- **chat:** porcelain and plumbing commands; summarise with --rebuild, --model, --dry-run
- **chat:** view syncs and writes the lines it needs
- **chat:** turn ids; zoom two levels down; tool output on request
- **chat:** ai chat grep
- **chat:** fold the view into 64 lines; head a seed's last turn as the previous session's
- **chat:** summarise <id> writes or rewrites one line

## v0.8.0 - 2026-10-13

### Features

- **memory:** resumable wake, date headers, bare message ids
- **memory:** format 2 with named headers and automatic upgrade

## v0.7.0 - 2026-10-11

### Features

- rename MyAI to ai-tools; crate ai-tools, npm @hatimthayyil/ai
