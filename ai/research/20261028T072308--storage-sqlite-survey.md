# Storage: SQLite survey

Author: Claude Code (Claude Haiku 5.5)

Survey of the storage refactor to SQLite: what `ai` stores today, what SQLite would delete or simplify, a sketch of the schema, costs, and options. Nothing here is implemented. Facts about code are from the working copy of `ai-tools` on 2026-10-28, except where marked. `src/memory/*` was being edited by another fork during the survey, so its line numbers may move. Line counts are `wc -l`.

Motivations stated by the user: fast search, possible vector search, transactional edits, correctness. Size of the refactor is not a constraint.

## Decided so far

- **Storage research, 2026-10-12** (`20261012T180851--storage-landscape.md`, note 337): SQLite (rusqlite, bundled, WAL, FTS5) is the local query store; shared data stays in git. SurrealDB rejected (BSL licence, single process, 7–100× slower on queries, 0.68 s open). LadybugDB rejected (bus factor, corruption issues, notes 341–342). DoltLite is a watch item.
- **Chat store, 2026-10-19** (note 498): a JSONL store with no importer, approved. Memory moves to JSONL after it (note 498).
- **`~/.ai` as one git store of JSONL** (note 615): notes keep history so a corrupted store can be reverted. Nothing `ai` stores goes in a repo's `.git` (note 615; `20261021T224734--storage.md`, rule 1).
- **Private store** `.ai/local/` is its own git repo, committed per event (`storage.md`, rule 3).
- **Existing SQLite constraint:** never link SQLite below 3.51.3, because of a WAL-reset corruption bug in 3.7.0–3.51.2 (`20261012T180851--storage-landscape.md`).

## 1. Inventory

| Store | Location | Written | Read | Locked by | Upgraded by | Code (lines) |
|---|---|---|---|---|---|---|
| Memory messages | `~/.ai/memory` bare git repo, `refs/ai/memory`, `log/<hi>/<lo>` blobs | One blob per message, one commit per mutation. 959 messages, 2,227 commits | Snapshot per command (`store.rs` `snapshot`, 217) | Git ref compare-and-swap (`git.rs` `cas`, 189); `compact.lock` (`memory/store.rs:32`, `file.rs` `lock`) | Git-level: `memory/upgrade/v1.rs` (92), `v2.rs` (38), `mod.rs` (32). Committed `format` is 2; working copy declares 3 | `memory/store.rs` 750, `memory/record.rs` 390, `git.rs` 304, `memory/view.rs` 271, `memory/grep.rs` 392 |
| Memory nodes (summaries) | Same repo, `trees/<tree>/<l>/` segments of 256 with a column row (working copy; main has `tree/<l>`) | One blob per segment per change, committed with the messages. Tree switch is a rewrite of `state` | Same snapshot | Same as messages | Same | `memory/tree.rs` 179, `memory/store.rs` |
| Memory side files | Same repo: `calls/` (326 files, 7.7 MB), `usage.jsonl`, `nap.log`, `origin` | Loose files in the git directory | Direct reads | None or file locks | None | `memory/usage.rs` 142, `memory/log.rs` 84, `memory/claude.rs` 869 |
| Memory git objects | `~/.ai/memory/objects` | 15,628 loose objects, 110 MB; one 363 KB pack. `git gc` never ran | n/a | n/a | n/a | n/a |
| Chat/agent threads | `<repo>/.ai/local/agents/threads/<name>/` | Segmented directories `items.jsonl`, `lines.jsonl`, `sessions.jsonl`, `agents.jsonl`, each a directory of 1 MiB segments. Format 4 (`agent/store.rs:20`) | `Snapshot` reads all items (`agent/store.rs` 341, 514), `check_head` and `decode_seq` validate sequence numbers (480, 492) | Per-thread `<name>.write.lock`, `<name>.lock` (`agent/store.rs` 358–392); `sessions.lock` (212) | `agent/upgrade.rs` (198) converts format 3→4 with segment copies | `agent/store.rs` 988, `agent/record.rs` 343, `agent/model.rs` 441, `agent/sync.rs` 456, `segments.rs` 281, `jsonl.rs` 127 |
| Thread raw sources | `threads/<name>/sources/claude/`, byte-exact copies of harness transcripts | Whole copies, appended as segments | Read for re-ingest and `ai agent zoom` | Under the thread lock | As above | `agent/source.rs` 93, `agent/sync.rs` |
| Thread model calls | `threads/<name>/calls/` (27 MB for `ai-chat`) | One file per model call | Read by `ai agent build` logs | None | None | `agent/claude.rs` 946 |
| Project git repo commits | `<repo>/.ai/local/` `.git`, commit per event | Whole worktree commit; gix walk with stat cache | `git log`/`git show` by humans | `ai-commit.lock` (`repo.rs` 19, 31) | None | `repo.rs` 181, `project.rs` 127 |
| Notes | `~/.ai/notes` (absent on this machine) | Markdown leaves and `_summary.md` files, a git repo with one commit per change | Full load per command (`notes/store.rs` 100) | `ai-notes.lock`, `ai-notes-summarise.lock` (`notes/store.rs` 22–23) | None | `notes/store.rs` 216, `notes/leaf.rs` 396, `notes/summary.rs` 283, `notes/topic.rs` 96, `notes/cli.rs` 556 |
| Config | `~/.ai/ai.toml`, project `ai.toml`, `ai.local.toml` | TOML, human-edited | TOML | None | None | `config.rs` 283 |
| Eval data | `.ai/local/evals/` (116 MB), `ai/evals/` | JSON and text | Scripts | None | None | n/a |

Disk use at survey time: `~/.ai` is 366 MB, of which `memory` is 122 MB for 959 messages, and `backup-0.14.0` is 221 MB. The `.ai/local` store is 455 MB, of which the `ai-chat` thread's `sources/` is 181 MB and its `calls/` 27 MB. Most of the bulk is raw transcript copies and model call records, not indexable text.

Correctness observations from the code:

- **Memory writes are atomic.** Each mutation is one commit, and the ref moves by compare-and-swap (`git.rs` 189). A crash leaves the old ref.
- **Thread writes are not atomic across files.** `Thread::append` writes one file per call (`agent/store.rs` 363), and one logical event (for example a new item and its session binding) can touch several files. A crash between appends leaves them out of step. The reader detects this with `check_head` (480) and refuses the thread. It does not repair it.
- **Torn final lines are dropped.** `jsonl::read` drops an incomplete last line, and the segment append path does the same (test `appending_drops_an_incomplete_last_line_first`, `segments.rs`).
- **Git gives history and diff for free**, and the memory and `.ai/local` stores use it for that. Nothing else in the stores reads git history.

## 2. What SQLite would delete or simplify

Estimates from line counts. They are not measured, and I have not written the code.

| File | Lines | Under (b) SQLite sole store | Under (c) SQLite index over logs |
|---|---|---|---|
| `src/git.rs` | 304 | Deleted. The memory store has no git layer | Deleted for memory. Kept for `repo.rs` users only if still needed |
| `src/memory/store.rs` | 750 | Rewritten as a repository over SQL, about 300 lines | Log append plus index reads, about 300 lines |
| `src/memory/record.rs` | 390 | Row types, about 150 lines. Header-line blob encoding goes | Serde row types for the log, about 150 lines |
| `src/memory/upgrade/*` | 162 | Deleted. Schema is set by `PRAGMA user_version` | Deleted. An index with a stale version is rebuilt from the logs |
| `src/memory/view.rs` | 271 | `due`, `ready` and stale checks become SQL. The fold algorithm stays | Same, reading from the index |
| `src/memory/grep.rs` | 392 | FTS5 replaces the scan for word and substring search. Regex still scans a prefilter | Same |
| `src/segments.rs` | 281 | Deleted for item, line and session files. Still needed for raw sources if they stay segmented | Kept. Logs in git need bounded object sizes |
| `src/agent/upgrade.rs` | 198 | Deleted once existing stores are converted | Same |
| `src/agent/store.rs` | 988 | Largest saving. `check_head`, `decode_seq`, `tips`, `opens`, `count_turns` and the file locks become primary keys, foreign keys and transactions. About 400–550 lines removed | Index queries replace these. About 150–250 lines removed |
| `src/agent/record.rs` | 343 | Kept as row types | Kept as log event types |
| `src/jsonl.rs` | 127 | Kept for exports and imports | Kept as the log format |
| `src/file.rs` | 117 | Thread locks removed (`BEGIN IMMEDIATE`). The compactor's lock stays | Unchanged |
| `src/repo.rs` | 181 | Dropped for the database. History of `.ai/local` either goes or keeps only text exports | Kept for committing the logs |

Estimated totals. Under (b): about 2,000–2,600 lines removed, 1,000–1,400 added (schema, repository, FTS and vector queries, importer). Under (c): about 600–800 removed, 700–1,000 added, so the line count stays about the same. The main gains are correctness and query power, not a smaller codebase.

## 3. SQLite design sketch

Common to both options:

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = FULL;        -- fsync per commit; the benchmark used this setting
PRAGMA busy_timeout = 10000;
PRAGMA foreign_keys = ON;
```

- **messages**: `id INTEGER PRIMARY KEY` (the message id, permanent), `ts`, `kind`, `origin`, `repo`, `root`, `head`, `branch`, `agent`, `model`, `session`, `text`.
- **messages_fts**: FTS5 external-content table on `text`. Two indexes: `unicode61` for words, `trigram` for substrings, which accelerates literal parts of `ai memory grep` patterns. Regex still runs on the candidates.
- **trees**: `number INTEGER PRIMARY KEY`, `state` (`current`, `building`, `built`, `dropped`), `based_on`, `created`. Exactly one row is `current`.
- **nodes**: `(tree, level, idx)` primary key, `text`, `ts`, `origin`, `agent`, `model`, `session`, `prompt_hash`, `stale INTEGER`. Node `(l, i)` covers messages `[i·2^l, (i+1)·2^l)`.
- **Tree operations**:
  - Start tree N+1: `INSERT INTO nodes SELECT N+1, level, idx, … FROM nodes WHERE tree = N`.
  - Mark leaves stale: one `UPDATE`, then an update of each ancestor on the path to the root.
  - Build a node: `BEGIN IMMEDIATE`, check its children are built and not stale, write its text, clear `stale`, commit. One transaction per node, so a rerun resumes.
  - Switch: one transaction that checks no node in N+1 is stale or missing, and sets `state`.
  - Diff: `SELECT … FROM nodes a JOIN nodes b … WHERE a.text <> b.text`.
  - Restore: switch to an old tree.
- **Thread store (option b)**: `items(thread, seq, parent, kind, ts, body JSON, PRIMARY KEY(thread, seq))`; `lines(thread, level, last, kind, text, PRIMARY KEY(thread, level, last))`; `sessions(thread, harness, session, transcript_path, graft, tip, attached, detached)`; `agents(thread, …)`; `sources(thread, harness, session, path, sha256, bytes)`. Raw source files stay on disk, referenced by hash, so the byte-exact promise holds.
- **Vectors**: `vec0(embedding float[D], distance_metric=cosine)` keyed by message or node id. `sqlite-vec` 0.1.9 is exact brute force; the ANN variant is in an alpha that does not build (`20261012T185452--db-benchmark.md`). Exact search took 31 ms in the benchmark, against 2.7 ms for HNSW in SurrealDB. At ai's scale brute force is adequate.

## 4. Costs and risks

- **Loss of content-addressed history and git diff.** A saved tree is a set of rows (option b) or a fold of events (option c). `diff` becomes SQL, and history becomes the event log. Git's `log` and `show` over `.ai/local` stop working for the database.
- **A binary file in git is expensive.** Under (b), committing the database per event stores a whole new database object each time. A 6 MB thread database committed on 100 events adds about 600 MB before compression. This rules out putting the database in `.ai/local`'s git repo. Its history must then come from text exports or be dropped.
- **Concurrent writers.** WAL allows many readers and one writer; writers wait on `busy_timeout`. The benchmark showed two writers finishing with `busy_timeout` 10 s, and readers were never blocked. The risks are different from git's lock. A long transaction blocks every writer, so model calls must happen outside transactions, with a stale check at write time. Several agents writing at once is supported. WAL requires the database to be on a local filesystem, not NFS or a sync folder.
- **The WAL-reset bug.** Use bundled SQLite 3.53.2 from rusqlite 0.40.2, and never link an older system SQLite.
- **Sync and backup.** A database file syncs badly, because WAL and shared memory files change together. Backups should use the online backup API or `VACUUM INTO`, not a file copy. In option (c) the log is itself the backup.
- **Nix packaging.** `rusqlite` with `bundled` compiles SQLite with a C compiler and adds about 2 MB; the benchmark measured a 45 s build. `sqlite-vec` compiles its C source in `build.rs`. I did not check whether nixpkgs has `sqlite-vec`; it may need a local package under `pkgs/`.
- **File size and vacuum.** The index is small: messages, nodes and thread rows total a few MB. `sources/` (181 MB) and `calls/` (27 MB) stay as files in either option, so the database does not hold the bulk. Free pages need `VACUUM` or `auto_vacuum = INCREMENTAL` after drops.
- **Readability and grep.** A database file cannot be `grep`ped. `sqlite3` is needed for raw inspection. Text logs remain greppable under (c). `ai memory grep` and `ai agent grep` keep working either way, through FTS5.
- **Migration.** Option (b) needs an importer for memory messages (959), thread items, lines and sessions, and the `sources/` paths. Option (c) needs no migration: the index is built from the existing logs, and a schema change means rebuilding the index.
- **Recovery after a crash.** SQLite commits are atomic, and `synchronous = FULL` makes them durable. Under (c), a torn final line in a log is dropped on read, as it is today, and the index is rebuilt if its recorded log position is ahead of the log.
- **Model outputs are not reproducible.** Summaries cost money and cannot be rebuilt for free. Whatever holds them must be the record, not an index. This holds for (b) and for (c), where the event log holds the summaries.

## 5. Options

Criteria: correctness (atomic and recoverable state), search speed (word, substring, regex), vector search, transactions across tables, simplicity, recoverability and history.

| | (a) Git stays the store | (b) SQLite sole store | (c) Text event logs in git, SQLite as derived index | (d) Hybrid: git only for saved trees or history, SQLite for the rest |
|---|---|---|---|---|
| Correctness | Good for memory, where each mutation is one atomic commit. Thread stores are not atomic across files | Good: one transaction across all tables, checked by constraints | Good: each event is one appended line; the index is rebuilt from the log, so it cannot disagree for long | Weak: two stores with different atomicity. A tree switch in a git ref and in SQLite can diverge |
| Search speed | Scans. Fine at today's size, and `ai memory grep` already works | FTS5, trigram for substrings | FTS5 in the index | As (b) for the database part |
| Vector search | None without a second store | `sqlite-vec` in the same file | `sqlite-vec` in the index | As (b) |
| Transactions | Per memory mutation; none across thread files | Full | Per event; the index is updated in the same process | Split between the two stores |
| Simplicity | Current | Largest reduction in code, about 2,000 lines | Modest reduction, about 600–800 lines, plus an indexer | Adds a third mechanism to keep consistent |
| Recoverability | Git history, revert by commit | Backup API or `VACUUM INTO`, plus an export if history matters | Logs are the backup and the history. Index rebuilds cost no model calls | Two sources to reconcile after a crash |
| Human and git history | Full | Lost, unless a text export is committed | Full, for the logs | Partial |

## 6. Recommendation (mine)

I recommend (c): keep the append-only text logs as the record, committed in `~/.ai` and `.ai/local` as now, with SQLite as a derived index for search, vectors and queries, rebuilt from the logs when its schema or log position changes. Each event becomes one appended line in one file, which fixes the multi-file gap in the thread store without a database as the source of truth. Model outputs stay in the logs, so an index rebuild never calls a model. It also keeps the greppable, git-reviewable history that note 615 asks for. If the user decides a binary record is acceptable, (b) is the next option. It removes the most code and gives the strongest multi-table transactions, but it needs a backup path and gives up git history. I would not choose (d), because two stores with different atomicity can disagree after a crash.

## 7. Open questions for the user

1. Is a greppable, git-committed text log the record you want (option c), or is a binary database acceptable as the record (option b)?
2. Should raw transcript copies stay as byte-exact files, as the storage note promises, or move into the database? I recommend files.
3. Do you want vectors now? That needs an embedding model, either local or through an API, and that choice carries cost and privacy consequences. I have not evaluated the models.
