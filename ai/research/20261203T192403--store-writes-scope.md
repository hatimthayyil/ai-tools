# One write path for the `ai` store: scope of step 1

Step 1 routes every write to the store through typed operations, with no change in behaviour. Operations are plain values that one place applies. No queue, owner process, daemon or socket is built, no lock changes, no id or format changes, and the commit queue stays in `~/ai/.git`.

The code read is the working tree of `/hatimthayyil/code/ai-tools`, whose `src/` and `tools/` are `main` at 37453089 (0.21.0). Both reports were read: the survey `ai/research/20261203T075228--store-ownership-survey.md` and the shapes report `ai/research/20261203T184920--single-writer-shapes.md` (branch `docs/single-writer-shapes`, applied). Every claim below was checked against the code unless it says otherwise. Section 7 lists where the reports are wrong or incomplete.

## 0. What counts as the store

| Place | Store for this step? | Why |
|---|---|---|
| `~/ai/memory/**` (`format`, `notes.jsonl`, `trees/<n>.jsonl`, `state`) | Yes | The memory's record, committed to `~/ai`. |
| `~/ai/projects/<folder>/{id, ai.toml, format}` | Yes | Written when a project claims its folder (`src/project.rs:253-280`) and when the thread store starts (`src/thread/store.rs:291-296`). |
| `~/ai/projects/<folder>/threads/<name>/*.jsonl`, `subagents/<harness>/<agent>.jsonl` | Yes | The thread records. |
| `~/ai/projects/<folder>/threads/<name>/calls/<id>.jsonl` | Yes, but kept as an exception (section 4, item 1) | The summariser streams each model call's record there for the call's whole life (`src/summariser/claude.rs:150-179`, `src/summariser/api.rs:247`). It is committed with the project folder: commits stage the folder with `git add --all` (`src/repo.rs:583`), ignore the user's excludes (`src/repo.rs:429-431`), and `ai` writes no `.gitignore` into `~/ai`. |
| `~/.ai/memory/origin` | Yes | Machine state that is stamped on every note and node (`src/memory/store.rs:282-285`), so it decides what the store holds. |
| `~/.ai/notes/**` | A second store; recommended in scope, see question Q1 | User content in its own git repository. It has the same lock-then-commit pattern as `~/ai`. |
| `~/ai/.git`: `ai-queue/`, `ai-commit-failed`, `ai-gc`, `config`, objects, index, refs | No: the commit backend | Written only by `src/repo.rs` and the `git` it runs. The operations reach it through a `Commit` operation (thread) or the memory's own commit request. `repo.rs` stays as it is. |
| Scratch in `~/ai/.git`: memory temp files, `ai-remove-*`, `ai-restore-*` | Part of the operations that use them | They exist only inside one operation (`src/memory/store.rs:456-461`, `src/thread/store.rs:516-520, 564-567`). |
| `~/.ai/projects/<id>/threads/<name>/compact.log`, `compact.removed-*.log` | Log, but moved by thread operations | Create, rename, remove and restore move it (`src/thread/store.rs:395-397, 475, 521, 597, 864-894`). The moves stay inside those operations. |
| Lock files and their directories | No | They carry no data. They are made by `src/file.rs:66-104`, `src/thread/store.rs:298-304, 827-831`. |

Writes that are not store writes:

| Write | Where | Why it is not the store |
|---|---|---|
| `~/.ai/memory/usage.jsonl` | `src/memory/usage.rs:69-78`, from `src/memory/cli.rs:406` (every memory command, the prompt hook included) | A per-machine usage log, appended in one unlocked write and never committed. |
| `summarise.log`, `compact.log` appends, `ai-committer.log` | `src/log.rs:21-63`; opened at `src/memory/cli.rs:330, 649`, `src/notes/cli.rs:187, 528`, `src/thread/summarise.rs:54, 121, 148, 197, 251, 331`, `src/repo.rs:239-247` | Logs. |
| Memory and notes call records | `~/.ai/memory/calls` (`src/memory/cli.rs:356, 731`), `~/.ai/notes/.git/calls` (`src/notes/cli.rs:149, 561`) | Local logs outside any commit, unlike the thread call records in `~/ai`. |
| `~/.cache/ai/views`, `~/.cache/ai/prompts` | `src/page.rs:240-282`, `src/summariser/claude.rs:350-359` | Caches. |
| Backup state and restic | `src/backup/mod.rs:147, 294-300, 351, 449`, `src/backup/db.rs:42-71` | Backup never writes `~/ai` or `~/.ai` store files. |
| Harness folders | `src/thread/source.rs:175-210` (`ai thread resume --restore`) | The harness's transcripts, not the store. |
| Project checkout: `ai.toml` id, `.gitignore` | `src/project.rs:387-393, 402-423` | The user's project, not the store. The checkout's `ai.local.toml` link is written inside the claim (`src/project.rs:278, 351-361`), so it moves with that operation. |
| `~/.ai/ai.toml` | None | No code writes user settings. `toml_edit` is used only for the checkout's `ai.toml` (`src/project.rs:387-393`). |
| `~/.ai/converted/` and the whole of `ai convert` | `tools/convert/` | A one-shot migration, kept as an exception (section 4, item 7). |

## 1. The write operations

The names are proposals. "Commit" means how the change reaches `~/ai`'s history: **Now** is `Store::commit`, which queues an ask and drains the queue in-process (`src/thread/store.rs:606-613, 1535-1539`). **Later** queues an ask and starts a detached committer (`src/repo.rs:223-259`). **Sync** is a synchronous `repo::commit` of the notes repository. **None** leaves the change for the next event's commit. For thread operations the commit is decided by the command, not by the operation (`src/thread/cli.rs:439-527`).

### Thread store: applied to a project's `thread::store::Store`

| Op | Carries | Writes | Lock today | Commit | Call sites |
|---|---|---|---|---|---|
| `Create` | thread name | The project claim (see `Claim`) if this is the first write; `projects/<f>/format`; `threads/`; `threads/<name>/`. It also moves a former thread's `compact.log` aside. (`src/thread/store.rs:291-296, 390-405`) | `config.lock` if the config needs writing; `ai-commit.lock` during the claim (`src/project.rs:254-255`) | Now, "ai thread new" (`src/thread/cli.rs:497`) | `src/thread/cli.rs:780` |
| `Rename` | old, new | Renames `threads/<old>` to `threads/<new>` without replacing; moves `compact.log` (`src/thread/store.rs:456-483`) | `still`: both compactor locks, the attached sessions' locks, both writer locks (`:413-445`); then `ai-commit.lock` (`:467`) | Now (`src/thread/cli.rs:498`) | `src/thread/cli.rs:799` |
| `Remove` | name | A synchronous commit of the folder first (`src/thread/store.rs:513`); renames the thread into `~/ai/.git/ai-remove-*` (`:516-520`); moves the log aside; deletes the copy later (`Removed::delete`, `:745-753`) | `still`; the committer locks inside the commit; `ai-commit.lock` (`:514`) | Now twice: inside, and by the command (`src/thread/cli.rs:499`) | `src/thread/cli.rs:843`; delete at `:863` |
| `Restore` | name, commit id | The claim; `threads/`; a checkout into `~/ai/.git/ai-restore-*` (`src/repo.rs:691-728`); a `Detached` event in the staged copy (`src/thread/store.rs:593`); the log moved aside; a rename into place (`:550-604`) | Session locks (`:585-588`); `ai-commit.lock` (`:598`) | Now (`src/thread/cli.rs:500`) | `src/thread/cli.rs:876` |
| `Sync` | harness, session, transcript path (optional) | `sources.jsonl`, `subagents/<h>/<a>.jsonl` (making its folder), `items.jsonl`, `subagents.jsonl` (ingest, `src/thread/store.rs:1413-1484`); `sessions.jsonl` when the track changed (`src/thread/sync.rs:188-190`) | Session lock (`src/thread/sync.rs:141`); the transcript is read between the two locks (`:177`); writer lock (`:185`) | None for `sync-session` (`src/thread/cli.rs:518`) and `ai reply`; Later for `compact-session` and `end-session` (`:507-508`) | `src/thread/cli.rs:1309` (through the free function `src/thread/sync.rs:97-108`), `src/thread/cli.rs:1378` |
| `Attach` | thread, harness, session, transcript path | As `Sync`, then an `Attached` event in `attachments.jsonl` (`src/thread/sync.rs:222-279`) | Session lock (`:234`), then writer lock (`:247`) | Now (`src/thread/cli.rs:501`; resume `:284, 770`) | `src/thread/cli.rs:1063` (launch), `:1141` (resume), `:1280` (attach) |
| `Detach` | harness, session | For each owner: a catch-up as `Sync`, then a `Detached` event (`src/thread/sync.rs:290-313`; `src/thread/store.rs:903-906`) | Session lock; writer lock for each owner | Now (`src/thread/cli.rs:502`) | `src/thread/cli.rs:1297` |
| `Carry` | harness, from, to, transcript path | A catch-up of `from`, then an attach of `to` grafted after `from` (`src/thread/sync.rs:330-353`) | Session lock of `from`, then of `to`; writer lock | Later (`src/thread/cli.rs:509`) | `src/thread/cli.rs:1349` |
| `PutLines` | thread, `[(Key, Line)]` (`put_line` is the one-line form) | `lines.jsonl`: one `Put` for each key not yet built (`src/thread/store.rs:978-1011`) | Writer lock, inside the compactor lock | Now for a foreground build (`src/thread/cli.rs:503-505`) and for resume; Later for `compact-session`; None for `--background` (`:517`) | `src/thread/summarise.rs:568, 638` |
| `DropLines` | thread | `lines.jsonl`: `Clear` (`src/thread/store.rs:953-960`) | Writer lock | Now | `src/thread/summarise.rs:206` |
| `DropKeys` | thread, keys | `lines.jsonl`: `Drop` (`src/thread/store.rs:963-975`) | Writer lock | Now | `src/thread/summarise.rs:276` |
| `Commit` | message, `Now` or `Later` | An ask in `~/ai/.git/ai-queue` (`src/repo.rs:79-103`). Now drains the queue (`src/repo.rs:156-198`) and may start `git gc` (`src/thread/store.rs:1545-1568`). Later starts `ai commit` (`src/repo.rs:226-259`). | `ai-committer.lock`, `config.lock`, `ai-commit.lock`, git's own locks | Is the commit | `src/thread/cli.rs:452, 453, 770`; `src/thread/store.rs:513` |

`ai commit` (`src/thread/cli.rs:298-309`) drains the queue without asking for a commit. It is the committer, not an operation, so it keeps calling `commit_asked`.

### Project: applied in `src/project.rs`

| Op | Carries | Writes | Lock | Commit | Call sites |
|---|---|---|---|---|---|
| `Claim` | project (id, name, home) | `repo::ensure` (git init, the guard hook, `core.fsync`); `projects/<f>/`; `id` (create-new); an empty `ai.toml` (create-new); the checkout's `ai.local.toml` link (`src/project.rs:253-280`) | `config.lock` if needed; `ai-commit.lock` | None (`ai init` commits nothing; `ai thread new` and `restore` commit afterwards) | `src/project.rs:157` (`init_in`, from `ai init` at `:451`); `src/thread/store.rs:294` (inside `Create` and `Restore`) |

### Memory: applied to `memory::store::Store`

Every operation except `Init`, `EnsureOrigin` and `Import` goes through `mutate` (`src/memory/store.rs:404-420`). `mutate` takes `~/.ai/memory/write.lock`, loads the memory, computes the change, and writes it with `write(Changes)` (`:424-442`): notes, then tree lines, then a copied tree (replaced through `~/ai/.git`, `:456-461`), then `state`, then a tree's drop. It releases the lock and then asks for a Later commit "memory: <msg>" of `memory/` (`:465-472`).

| Op | Carries | Writes | Call sites |
|---|---|---|---|
| `Init` | nothing | `repo::ensure`; `memory/format`; `~/.ai/memory/`; `origin`; no write lock; Later "memory: init" when new (`src/memory/store.rs:204-222`) | `src/memory/cli.rs:470` |
| `EnsureOrigin` | nothing | `~/.ai/memory/origin` when absent, by no-clobber rename, no lock, no commit (`src/memory/store.rs:256-270`) | Every open (`src/memory/store.rs:247`), so every memory command and `ai view` |
| `Append` | message ("note", "import", "chat"), messages | `notes.jsonl`; the free nodes in the working and current trees (`src/memory/store.rs:478-489`) | `src/memory/cli.rs:572` (note), `:1104` (import); `src/memory/compact.rs:232` (`Compactor::log`, whose only caller is `tests/memory.rs:707`) |
| `PutNode` | coordinate, who, text | One tree's lines, unless the node is fresh (`src/memory/store.rs:493-505`) | `src/memory/compact.rs:276` |
| `CopyTree` | from | A new `trees/<n>.jsonl`, replaced whole; `state` (`src/memory/store.rs:517-535`) | `src/memory/store.rs:510`; `tests/memory.rs:1818` |
| `CompleteTree` | nothing | The free nodes the building tree lacks (`src/memory/store.rs:540-556`) | `src/memory/cli.rs:659, 788`; `src/memory/store.rs:511` |
| `MarkStale` | nodes | Stale lines (`src/memory/store.rs:560-575`) | `src/memory/cli.rs:837, 853` |
| `UseTree` | n | `state` (`src/memory/store.rs:579-589`) | `src/memory/cli.rs:864` |
| `DropTree` | n | `state`; a drop line (`src/memory/store.rs:592-608`) | `src/memory/cli.rs:888` |
| `Import` | a whole `Import` | `repo::ensure`; notes, trees and state replaced; drop lines; `format` last; under the write lock; no commit (`src/memory/store.rs:615-645`) | `tools/convert/memory.rs:124, 142` |

`start_building` (`src/memory/store.rs:509-513`, called at `src/memory/cli.rs:791`) is `CopyTree` then `CompleteTree`. It stays two operations, because a crash between them is a designed case. `set_origin` (`src/memory/store.rs:288-296`) has no production caller; only `tests/memory.rs:1330` calls it (question Q5).

### Notes: applied to `notes::store::Store` (if Q1 says yes)

All four go through `mutate` (`src/notes/store.rs:194-200`). It makes the repository on first use (`:207-218`), takes `ai-notes.lock`, loads the tree, runs the change, and makes a synchronous commit (the notes `ai-commit.lock`, then `config.lock`). Today the change is a closure written in `src/notes/cli.rs`.

| Op | Carries | Writes | Call site |
|---|---|---|---|
| `Add` | topic, title, body, front matter, links | A new note file, its id minted from the loaded tree (`put_leaf`, `src/notes/store.rs:235-242`) | `src/notes/cli.rs:445-458` |
| `Move` | from (id or topic), to | A rename, then pruning of empty topics (`src/notes/store.rs:252-276`) | `src/notes/cli.rs:466-490` |
| `Link` | from, to | The note rewritten (`put_leaf`) | `src/notes/cli.rs:497-511` |
| `PutSummary` | topic, input it was made from, scope and gist or none | `_summary.md` written or removed, only if the input is unchanged (`src/notes/store.rs:223-232, 245-248`) | `src/notes/cli.rs:601-621` |

Call sites in total: 12 thread operations at 19 sites, 1 project operation at 2, 10 memory operations at 13 sites plus every open, and 4 notes operations at 4.

## 2. Where the module lives, and its shape

### The constraint

The crate's top-level dependencies, from each module's `use crate::` items (tests excluded), are:

- `repo` uses `settings_file`, `git`, `log`, `file`, `error`.
- `project` uses `repo`.
- `settings` uses `project`.
- `store` (the `[store]` table) uses `settings` (`src/store.rs:13`).
- `memory` uses `project`, `repo`, `settings`, `summariser`, `jsonl`, `tree` and others.
- `thread` uses `backup`, `project`, `repo`, `settings`, `store`, `summariser`, `jsonl`.
- `notes` uses `memory`, `repo`, `summariser`.
- `view` uses `memory` and `thread`.

A single top-level module that applied every operation would have to call into `memory::store`, `thread::store` and `notes::store`, which own the record types and the logic that computes each write under its lock. It would also be called by `memory::cli`, `memory::compact`, `thread::cli`, `thread::summarise` and `notes::cli`. That makes sibling cycles at the crate root (memory with it, thread with it, notes with it), which deslop-please's `module-cycle` rule reports (`/hatimthayyil/code/deslop-please/src/lint/cycles.rs:1-5`). The name `store` is also taken by the settings table.

The operations cannot be byte-level ("append these lines to that file") either. Note numbers and item `seq` are line positions, computed under the lock from what the file holds (`src/memory/store.rs:349-366`; `src/thread/store.rs:1487-1531`), so the operation must carry the intent and the apply must compute the bytes.

### Shapes weighed

- **A. One crate-wide `enum Op` and one `apply`, in a new top-level module.** To avoid the cycles, either every store's model (`memory::record`, `thread::{model, record}`, `notes::{leaf, topic}`) would move beneath it, or every CLI would move above it. Either way thousands of lines move for no behaviour gain. Rejected.
- **B. One `enum Op` per store, with one `Store::apply(op) -> Result<Done>` per store.** This keeps a single entry point per store. The cost is an outcome enum that callers must take apart at about 25 sites (`let Done::Attached(a) = … else { unreachable!() }`). The callbacks that only rename and remove need (`waiting`, `refuse`) also become parameters of every apply.
- **C. One struct per operation, each with its own `apply`, all in one write module per store.** Results are typed, no match is unreachable, and callbacks are parameters only of the operations that need them. A later queue wraps the structs in an enum with one `match`. A crate-wide union can then sit above every feature, as `view` already does, and be used only by the queue or owner's entry point. That makes no cycle, because no feature uses it.

**Recommendation: C.** It is the least code that makes each write a value. It needs no trait and no outcome enum, and it leaves the union for when a queue exists. The structs derive `Debug` and `Clone`. They get no serde until something sends them.

### Placement and what moves

- **Thread: a new `src/thread/write.rs`.** Today thread writes are spread over `store.rs`, `sync.rs` and the `committing` wrapper in `cli.rs`. Into `write.rs` move:
  - from `src/thread/store.rs`: `create`, `rename`, `remove`, `restore`, `commit`, `commit_later`, `ask`, `commit_asked`, `pack`, `Removed`, `Restored`, `put_track`, `record`, `put_event`, `drop_lines`, `drop_keys`, `put_line`, `put_lines`, and the appends of `ingest` (lines 1417, 1455-1457, 1477-1478);
  - from `src/thread/sync.rs`: `sync`, `attach`, `attach_after`, `detach`, `carry`, `catch_up` and their `_with` test seams;
  - from `src/thread/cli.rs:428-464`: `When` and the commit half of `committing`.

  `store.rs` keeps paths, locks, `still`, `owners`, snapshots, and `ingest` as a pure computation that returns the rows to append. `sync.rs` keeps reading transcripts (`read`, `config_of`) and the read `attached`. Inside `thread`, `write` uses `store`, `sync`, `project`, `repo`, `settings` and the `[store]` table; `summarise` and `cli` use `write`; `store` uses neither. A side effect: `store.rs` stops calling `Store::settings`, which is written in `src/thread/summarise.rs:27` (`src/thread/store.rs:611` moves).
- **Memory: the operations go into `src/memory/store.rs`, beside `mutate` and `write(Changes)`.** These two already carry every write to the record (`src/memory/store.rs:404-442`). A separate file would need `Edit`, `Changes` and `Snapshot` internals made `pub(super)` for no gain.
- **Notes: the operations go into `src/notes/store.rs`.** The closure bodies in `src/notes/cli.rs:445-511, 601-621` move there. `mutate`, `write`, `put_leaf`, `remove`, `rename` and `prune` become private.
- **Project: `Claim` stays in `src/project.rs`.** `project` sits below `settings` and is called by `thread::write`.
- **Unchanged:**
  - `src/repo.rs` stays the commit backend, called by the write code.
  - `src/jsonl.rs` and `src/file.rs` stay as primitives. After the move, only the write modules call `jsonl::append`, `file::replace`, `file::persist` and `file::rename_new` on store paths. `src/summariser/claude.rs` (calls records) and `tools/convert` are the declared exceptions.
  - `src/store.rs` (the `[store]` table) is read by the thread `Commit` for the gc threshold, as today.

No new top-level module is added, so the layering settings_file < repo < project < settings < features is unchanged.

### Sketch

```rust
// src/thread/write.rs
//! Every write to a project's thread store: each kind of write is a value, applied to the store.

pub struct Attach { pub thread: String, pub harness: String, pub session: String, pub transcript: Option<PathBuf> }
impl Attach {
    pub fn apply(self, s: &Store) -> Result<Attached> { self.apply_after(s, None, sync::read) }
    fn apply_after(self, s: &Store, after: Option<&str>, read: impl FnOnce(&str, &str, Option<&Path>) -> Result<Transcript>) -> Result<Attached> { /* src/thread/sync.rs:222-279 */ }
}

pub struct PutLines { pub thread: String, pub lines: Vec<(Key, Line)> }
impl PutLines { pub fn apply(self, s: &Store) -> Result<Vec<Line>> { /* src/thread/store.rs:990-1011 */ } }

pub struct Remove { pub thread: String }
impl Remove {
    pub fn apply(self, s: &Store, waiting: impl Fn(&str), refuse: impl Fn(&[(String, String)]) -> Result<()>) -> Result<Removed>
}

pub enum When { Now, Later }
pub struct Commit { pub msg: String, pub when: When }
impl Commit { pub fn apply(self, s: &Store) -> Result<()> { /* store.rs:606-633, 1535-1568 */ } }

// caller, src/thread/cli.rs:1280
let a = write::Attach { thread: name.into(), harness: c.harness, session: c.session, transcript: c.transcript(cwd) }.apply(&store)?;
```

Operations carry everything below the store: thread names, sessions, paths, lines. The store passed to `apply` (project and homes) is the target. A later queue would put the project beside the operation in its envelope. `thread::summarise` today holds only a `&Thread` (`src/thread/summarise.rs:115-295`), so its four line operations need the `Store` passed in from `src/thread/cli.rs`, where every caller already has one.

## 3. Order of branches

Every branch keeps `cargo nextest run` green and leaves the trace snapshot from B0 byte-identical.

| # | Branch | What moves | Rough size | Depends on |
|---|---|---|---|---|
| B0 | `test/store-trace` | The store trace test of section 5 and the gap tests. No `src/` change. | 300-400 lines of tests | none |
| B1 | `refactor/thread-write-lines` | Creates `src/thread/write.rs` with `PutLines`, `DropLines`, `DropKeys` and `Commit` (with `When`, `commit_asked`, `pack`). The four `summarise.rs` sites and the `committing` wrapper and `ai commit` switch over, and `summarise` takes a `&Store`. | About 200 lines moved; 4 + 4 sites; about 15 test calls | B0 |
| B2 | `refactor/thread-write-sessions` | `Sync`, `Attach`, `Detach`, `Carry`; `ingest` split into compute and append; `put_track`, `record`, `put_event` become private to `write`. | About 350 lines moved; 7 sites; about 60 test calls (`src/thread/sync.rs` tests, `tests/thread.rs`) | B1 |
| B3 | `refactor/thread-write-lifecycle` | `Create`, `Rename`, `Remove`, `Restore`, `Removed`, `Restored`; `Claim` as an operation in `project.rs`. | About 300 lines moved; 6 sites; about 50 test calls (`src/thread/store.rs` tests, `tests/thread_cli.rs`, `tests/rollup.rs`) | B2 |
| B4 | `refactor/memory-write-ops` | The memory operations as structs in `memory/store.rs`; the public mutating methods go. | About 150 lines changed; 13 sites; about 55 test calls (`tests/memory.rs`, `src/memory/store.rs` tests, `tools/convert/tests.rs`) | B0 (parallel to B1-B3) |
| B5 | `refactor/notes-write-ops` (if Q1) | `Add`, `Move`, `Link`, `PutSummary` move from the CLI closures into `notes/store.rs`. | About 200 lines moved; 4 sites | B0 (parallel) |
| B6 | `refactor/store-write-visibility` | Every raw write helper becomes private to its write module, and the dead writers go (Q5). The compiler then guards the single path. | Small | B1-B5 |

Test call sites were counted by grep over `tests/`, `src/*/store.rs`, `src/thread/sync.rs` and `tools/convert/tests.rs`. Some of the counted lines are production lines, so the counts are approximate.

## 4. What cannot move without a change in behaviour

1. **Thread call records are a streaming write into `~/ai`.** `Record::start` creates `threads/<name>/calls/<id>.jsonl` and appends to it from the summariser's threads for the whole model call. That can be up to 300 s per call (`src/summariser/claude.rs:32-33, 150-179`; `src/summariser/api.rs:247`). The writes take no store lock and are not synced. An operation value would have to buffer the record and write it at the end, so a killed call would leave no record. **Proposal:** leave it in step 1 as a named exception. The thread store keeps handing out the folder (`src/thread/store.rs:948-950`). Decide later between a buffered write and moving calls to `~/.ai` (Q2).
2. **`Remove` runs caller code under its locks.** Its `refuse` callback runs `claude agents --json` (up to 60 s, `src/thread/claude.rs:30, 73-100`) while `still` holds every lock (`src/thread/store.rs:503-504`), and `waiting` prints to stderr. Neither can be part of a plain value. **Proposal:** keep them as arguments of `Remove::apply` and `Rename::apply`, not fields of the value. A later owner would run the check itself.
3. **`Remove` is two steps around printing.** It returns a `Removed` holding a temporary folder in `~/ai/.git`. The command prints the restore command and then deletes the folder (`src/thread/cli.rs:848-863`); dropping it deletes quietly. **Proposal:** keep `Removed::delete` in `thread::write`, unchanged. Folding the delete into `apply` would change only when the message prints relative to the delete. Leave that for the queue step.
4. **Reads interleaved with writes under one lock.** The memory, thread-line, notes and ingest writes are read, compute, write under one lock (`src/memory/store.rs:404-420`; `src/thread/store.rs:990-1011, 1413-1484`; `src/notes/store.rs:194-200`). Sync and attach read the harness transcript between the session lock and the writer lock (`src/thread/sync.rs:177, 245`). **Proposal:** the operations carry inputs, and `apply` keeps the whole read, compute, write sequence unchanged. This is why operations must be intent-level.
5. **Writes made by detached processes.** The background thread summariser, `ai memory build`, `ai notes build` and the committer write in their own processes (survey section 2, verified at `src/thread/summarise.rs:48-61`, `src/memory/cli.rs:323-333`, `src/notes/cli.rs:182-189`, `src/repo.rs:226-259`). **Proposal:** none needed. They call the same operations in their own processes, as they call the same methods today.
6. **Writes through the git CLI and gix.** Commits (`src/repo.rs:569-603`), `git gc` and its mark (`:450-473, 543-549`), the failure record (`:201-210`), the config through `config.lock` (`:343-362`) and the restore checkout (`:691-728`) stay in `repo.rs`. **Proposal:** the operations call `repo`; only `Commit` names the request. Nothing about git changes.
7. **`ai convert` writes the store wholesale.** It writes old and new layouts directly: `jsonl::append` of items, sessions and sources (`tools/convert/old.rs:184, 291-292`), files built in `~/ai/.git/ai-convert` and renamed in (`tools/convert/mod.rs:235-273, 306-313`), moves under `ai-commit.lock` (`tools/convert/layout.rs:97-98, 249-263, 318-326`), and synchronous `commit_paths` (`tools/convert/mod.rs:453`, `layout.rs:299`, `memory.rs:154`). It does use `Import` for the memory. **Proposal:** a declared exception in step 1 (Q6), because it is a one-shot migration. A later owner must not run beside it.
8. **Opening the memory writes.** `Store::find` makes `origin` on every open, reads included (`src/memory/store.rs:247, 256-270`). **Proposal:** the open applies `EnsureOrigin`. There is no change.
9. **Writers in tests and fixtures.** Tests write store files directly to simulate corruption, hand edits, format bumps and merges:
   - `tests/thread.rs:1152`
   - `tests/cli.rs:320, 1563`
   - `tests/memory.rs:1336, 2143, 2154`
   - `tests/thread_cli.rs:3881`
   - `tests/notes.rs:744, 764`
   - `src/thread/sync.rs:760`, which calls `put_event` with no session lock to fake a merged store

   **Proposal:** keep them. They stand for actors other than `ai`. `put_event` stays `pub(super)` inside `thread`, so `sync.rs`'s test can still reach it.

## 5. Tests that would show behaviour has not changed

**What exists.** There is wide coverage through the CLI and the library:

- `tests/thread_cli.rs` (4749 lines): new, rename, remove, restore, attach, detach, build, compact-session, carry-session, end-session, resume, with a fake `claude` that also answers as the compactor (`:125-186`);
- `tests/thread.rs` (1348): sync and ingest;
- `tests/memory.rs` (2160): store, compactor, trees;
- `tests/notes.rs` (798);
- `tests/cli.rs` (1717): commits, the guard hook, and the `committed` helper that waits for the committer (`:157-187`);
- `tests/interrupt.rs` (signals);
- unit tests in `src/thread/sync.rs` (concurrency of rename and remove against attach), `src/thread/store.rs` (about 680 lines), `src/repo.rs` (about 600) and `src/memory/store.rs`.

Integration tests run `common::ai(root)` with isolated homes (`tests/common/mod.rs:14-41`), and `common::redactions` already masks times, stamps, UUIDs, TypeIDs, hashes and temporary directories (`:84-116`).

**Gaps.**

1. No test asserts the complete set of files and bytes an operation leaves. Most assert what a later read or the output shows.
2. The memory's commit messages are not asserted. "memory: init", "memory: node …", "memory: tree: …" and "memory: import" appear in no test; only "memory: note" does (`tests/cli.rs`).
3. Which commands commit Now, Later or not at all is asserted for only some commands.
4. The local side effects of the lifecycle operations are hardly asserted: the `compact.log` moves and `compact.removed-<stamp>.log` names.

**What to add in B0, before any code moves: a store trace test.** Run one scripted sequence through `common::ai` in a fresh root:

- `ai init`;
- `ai memory init`, two notes, `import`, `build`, `tree rebuild`, `tree use`, `tree drop`;
- `ai thread new`, `attach` with a fixture transcript, `sync-session` after the transcript grows, foreground `build` with the fake compactor, `compact-session`, `carry-session`, `detach`, `rename`, `remove`, `restore`, `end-session` with backups off;
- if Q1 says yes, `ai notes add`, `mv`, `link`, `build`.

Then wait for the committer and dump into one insta snapshot:

- every file under `~/ai` except `.git`, and under `~/.ai` except lock files, with its path, its size class and its content passed through `redactions`;
- the names of the lock files that exist;
- `git log --format=%s --name-status` of `~/ai` and of `~/.ai/notes`;
- what each command printed.

Pin the variable parts: pre-write `~/.ai/memory/origin` and the checkout's `[project] id`, which open and mint both honour (`src/memory/store.rs:256-261`; `src/project.rs:137, 152-155`). Set `[summariser] jobs = 1` so line order does not depend on which call finishes first, and set the summarise-in-background keys to false. Add redactions for the host name in `sources.jsonl` and for the stripped Crockford origin if it is not pinned.

A true byte-for-byte comparison is not possible without injecting a clock, because times, UUIDs and ask names change per run. The redacted dump is the comparison: the snapshot recorded on B0 is "before", and any diff on a later branch is a change in behaviour. Commit hashes are left out, because commit contents hold times.

Also add three small tests: the memory commit messages, one each for `UseTree`, `DropTree` and `Import`; `Remove` with a `refuse` that fails, leaving no file moved; and the `compact.log` move on `Rename` and `Create`.

## 6. Reads

**Recommendation: leave reads where they are.**

- Every read of store files already goes through the store modules: `Thread::snapshot`, `memory::Store::snapshot` and `working`, `notes::Store::load`, `Project::held` and `folder`, and `thread::store::everywhere`. The only direct reads outside them are of instruction files, the import file and transcripts (`src/thread/cli.rs:976`, `src/memory/cli.rs:1069`, `src/thread/claude.rs:133-268`).
- Reads take no data lock. They rely on the order writes keep: records before items (`src/thread/store.rs:773-800`); state, then trees, then notes (`src/memory/store.rs:311-334`).
- Step 1 does not need them moved, and neither report's shapes need reads to go through a writer.

**Counts (grep, approximate).** Inside the store modules there are about 54 file-read calls: `src/thread/store.rs` 25, `src/memory/store.rs` 12, `src/notes/store.rs` 10, `src/project.rs` 7. Outside them, about 62 call sites open a snapshot or load: `src/thread/cli.rs` 20, `src/memory/cli.rs` 20, `src/notes/cli.rs` 7, `src/thread/summarise.rs` 5, `src/thread/sync.rs` 5, `src/memory/compact.rs` 3, `src/memory/grep.rs` 1, `src/thread/backup.rs` 1.

**What a later queue or owner would need from reads** (not designed here):

- Read-your-own-writes. Today it holds because `apply` runs in the caller. `compact-session` and `ai reply` read straight after their own sync (`src/thread/cli.rs:1389-1398, 1729`), so a queue would need the caller to wait for its operation first.
- Whoever applies operations must keep the write orders readers rely on.
- `Store::attached` reads under the session lock (`src/thread/sync.rs:112-124`), so it would need another way to be consistent with attach and detach if session locks go.
- Readers detect a rename by the directory vanishing (`src/thread/store.rs:802-812`), so renames must stay one atomic step.

The two reads that wait without limit, the session lock through `pick` and the compactor wait in `ready`, are left alone as the brief says.

## 7. Where the reports are wrong or incomplete

**Survey.**

1. **`ai memory build` writes no `state`.** Section 3 says it writes "sometimes `state`", and process #3 says the same. The build path runs `complete_building` (`src/memory/cli.rs:659`) and `put_node` (`src/memory/compact.rs:276`). Neither sets `Changes::state`, and `Edit::finish` returns only lines (`src/memory/store.rs:1123-1125`). Only `CopyTree`, `UseTree` and `DropTree` write `state`, through `tree rebuild`, `use` and `drop`.
2. **Call records left out of the writers.** Section 3 and section 7 list `src/summariser/claude.rs` as touching "calls" but do not say that thread call records are a store write inside `~/ai`. Those records are streamed for a call's whole life with no store lock and no sync (`src/summariser/claude.rs:150-179`).
3. **"Not determined" item 4 can be settled from the code.** Thread call records are committed: they sit inside the project folder (`src/thread/store.rs:948-950`); commits stage the folder with `git add --all` (`src/repo.rs:583`) under `core.excludesFile=/dev/null` and `GIT_CONFIG_GLOBAL=/dev/null` (`src/repo.rs:429-431`); and the only `.gitignore` `ai` writes is the checkout's (`src/project.rs:402-423`).
4. **`ai thread new` is incomplete in section 3.** It omits the claim's `projects/<f>/id`, the empty private `ai.toml` and the checkout's `ai.local.toml` link (`src/project.rs:253-280`), and the move of a former thread's `compact.log` (`src/thread/store.rs:395-397`).
5. **Writers with no production caller are not mentioned.** `memory::Store::set_origin` (`src/memory/store.rs:288`; only `tests/memory.rs:1330`) and `Compactor::log` (`src/memory/compact.rs:231`; only `tests/memory.rs:707`).
6. **Process #5 cites the wrong line.** For "no commit" it cites `src/thread/cli.rs:503`, which is the foreground build's Now arm; the background arm is `:517`.
7. **Section 7's "17 modules that open store files" mixes store and non-store modules.** It includes `log.rs`, `page.rs`, `backup/mod.rs`, `backup/db.rs` and `memory/usage.rs`, and the reading of logs by `progress.rs`. It also does not list the modules that decide store writes without opening files: `src/notes/cli.rs` (the closure bodies), `src/thread/summarise.rs`, `src/memory/compact.rs`.

**Shapes report.**

1. **Its step 1 overlooks the layering constraint.** Step 1 (sections 1, 8 and 13) proposes "one module (say `src/store/write.rs`)". `src/store.rs` is the `[store]` settings table (`src/store.rs:1-2, 13`), and a single module applying every store's operations would form sibling cycles with `memory`, `thread` and `notes` (section 2 above). The report does not take up this constraint, which decides step 1's shape.
2. **Section 2 groups lifecycle operations under the wrong locks.** It puts "Thread rename, remove, restore, attach, detach, new" under `still`. Only rename and remove call `still` (`src/thread/store.rs:465, 503`). Attach and detach take the session lock and the writer lock (`src/thread/sync.rs:234, 247, 298`; `src/thread/store.rs:904`). New takes `ai-commit.lock` inside the claim (`src/project.rs:255`). Restore takes session locks and `ai-commit.lock` (`src/thread/store.rs:585-588, 598`).
3. **Section 0, point 2 cites the wrong line.** It places `Saved as {i}.` at `src/memory/cli.rs:577`; it is at `:573`.
4. **Section 2 says notes edits print "the note's file".** `ai notes add` prints the id and topic (`src/notes/cli.rs:459`).
5. **Section 2 says a summariser's only store write is short and under the writer lock.** The thread summariser also streams call records into `~/ai` (item 2 of the survey list). For shapes B and C this means a summariser running outside the owner still writes `~/ai`.

## 8. Open questions for Hatim

- **Q1. Are the notes in `~/.ai/notes` part of "the store" for this step?** *Recommendation: yes, as the last branch (B5).*
  - Yes: every user-content write has one path, and a later owner covers notes too. This costs about 200 lines moved out of `src/notes/cli.rs`.
  - No: notes keep their closures in the CLI, and a later owner must treat them separately.
- **Q2. Thread call records streamed into `~/ai`.** *Recommendation: a declared exception in step 1.*
  - Exception: no behaviour change.
  - A buffered `PutCallRecord` written at the end: a killed call leaves no record.
  - Move calls to `~/.ai`: they leave `~/ai`'s history. This is a stored-data change, and earlier commits keep the old ones.
- **Q3. Shape.** *Recommendation: one struct per operation with its own `apply` (C).*
  - C: typed results, least code.
  - One enum per store with `apply -> Done` (B): one entry point per store, at the cost of an outcome enum taken apart at about 25 sites.
- **Q4. Where thread writes live.** *Recommendation: a new `src/thread/write.rs`.*
  - `write.rs`: `store.rs` becomes paths, locks and reads.
  - Inside `src/thread/store.rs` (2246 lines today): one file grows by about 350 lines, and `sync.rs` loses its write half anyway.
  - Uniformity would argue for a `write.rs` in `memory` and `notes` too. I recommend against it there, because their write paths already sit in `store.rs`.
- **Q5. Dead writers.** *Recommendation: delete `memory::Store::set_origin` and `Compactor::log`, and move their tests to the operations that remain.* Deleting changes no command's behaviour. Keeping them means two operations no command uses.
- **Q6. `ai convert`.** *Recommendation: leave it as a declared exception.* It writes old layouts and runs once per machine. The consequence is that a later owner or queue must refuse to run alongside it, or convert must refuse while one runs.
- **Q7. Is `Commit` an operation?** *Recommendation: yes, `Commit { msg, when }`, applied after the operation as `committing` does today.*
  - Yes: a later owner sees commit requests as values like the rest.
  - No: the commit stays a method beside the operations.
- **Q8. Do operations name their project now?** *Recommendation: no.* The `Store` passed to `apply` is the target, and a queue's envelope adds the project when one exists. Naming it now would add a project lookup to every apply with no user.
