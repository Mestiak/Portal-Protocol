# Database Normalization Audit & Plan

Branch: `db-normalization`  
Status: Phase 1 implemented on `db-normalization` (schema + one-time shadow backfill); legacy config remains the source of truth. Phase 2 is not switched yet. Partial Phase 2: Feed reseeding now resolves paths case-insensitively; the Feed table (`feed_items`) is the source of truth, while Feed reads/writes are still filtered against History/Folders for compatibility.

## 0. The rule this plan must respect

History, Upload Feed, and Folder/Subfolder are independent stores.

- Deleting a log from History must not delete it from Upload Feed or Folder/Subfolder.
- Deleting a log from Upload Feed must not delete it from History or Folder/Subfolder.
- Deleting a log from Folder/Subfolder must not delete it from History or Upload Feed.
- Deleting a folder removes that folder's entries, not the underlying logs in History.
- Re-uploading the same file path is an event for History; it must not silently rewrite or delete Feed/Folder entries unless the user explicitly syncs them.

The current implementation only partially honors this. Folders are full copies in `config.json`, but Upload Feed is a derived, filtered view. The plan should make the independence explicit in schema, code, and tests.

## 1. Current storage map

Measured from the local app data (aggregate counts/sizes only; no log contents or secrets printed):

| Data | Current store | Current size/count | Verdict |
|---|---|---:|---|
| Upload history | `history.db` → `history` | 4,636 rows; DB ~21.1 MB | Keep as core source of truth; fix write path |
| Folders/Subfolders | `config.json` with full `UploadRecord` objects embedded | 9 folders, 18 subfolders, 916 log entries; config ~7.77 MB | Move to own tables in `history.db` |
| External logs | `history.db` → `external_logs` | 4 rows | Keep; small and related |
| Squad Planner | `history.db` → `squad_plans`, `squad_subgroups`, `squad_slots`, `slot_roles` | 2 plans, 2 subgroups, 10 slots, 14 roles | Keep; already relational and small |
| Upload Feed order | `feed.json` | 3 paths; ~223 bytes | Make an explicit Feed table if Feed is to be independent |
| Deleted-path suppression | `deleted_paths.json` | 4,555 paths; ~343 KB | Move to a table; nearly history-sized and whole-file rewrites |
| Min-fight skips | `min_fight_skipped.json` | 187 paths; ~14 KB | Move to a table; grows and whole-file rewrites |
| EI raw/parsed caches | Files under cache dirs | variable | Not database data; disposable blobs |
| HTML reports | Files | ~4 MB each | Not database data |
| EVTC logs themselves | Files | — | Never in the database |
| Settings/UI/secrets | `config.json` | 34 keys | Keep JSON; remove embedded folders/legacy squad data later |
| Analytics | Computed from history + gz cache files | — | Derived; no separate source of truth |
| Upload queue | In-memory `UPLOAD_QUEUE`, capped ~500 | live UI/retry state | Optional `upload_jobs` table only if restart recovery is required |

History JSON blob totals across the current 4,636 rows:

- `diagnostics`: ~9.05 MB total
- `players`: ~6.48 MB total
- `bosses_phases`: ~168 KB
- `bosses_hp`: ~134 KB
- Other boss/phase blobs: small

That is not alarming at this scale, but it is why rewriting the whole history on every small edit is expensive.

## 2. What the current code actually does

### History

- `history` is the main archive table: one row per log path, plus status, URLs, parsed metadata, notes, ranks, provenance, etc.
- `history_meta` holds migration flags.
- `external_logs`, squad tables, and history share `history.db`.
- `load_history()` reads all rows when the full list is needed.
- `save_history()` currently does a full `DELETE FROM history` and reinserts every record.
- `with_history_mut()` loads the full history, mutates one record, and saves the full list back.

Consequence: a favorite toggle, note add/delete, rank change, or status update can rewrite the whole 21 MB database and its large JSON blobs. That is a bigger immediate performance/correctness risk than adding new databases.

### Upload Feed

- The Feed is in-memory (`uploads`) and is persisted as an ordered list of paths in `feed_items` (SQL, with `feed.json` as the pre-migration fallback).
- On startup, `reseedFeed()` resolves those paths against History and drops paths that:
  - are in the deleted set,
  - live in a Folder/Subfolder,
  - or no longer exist in History.
- Path matching is case-insensitive and slash-normalized via `canonicalPath()`; this is required because `feed_items` stores paths in one case while History uses another.
- Current Feed is therefore not independent: it is filtered by History and Folders, and it stores only paths, not a full record.

If Feed is meant to be its own store, it needs its own entry table and its own lifecycle. It should not be silently filtered away because a log moved to a Folder or disappeared from History.

### Folders/Subfolders

- `SavedSession` / `SavedSubFolder` store full `UploadRecord` objects in `config.json`.
- Adding/moving a log copies the full record into the folder.
- Rank updates explicitly patch both History and every folder copy (`set_vl_ranks`).
- Deleting from History leaves Folder entries untouched; the code explicitly accepts stale folder entries as rare.
- Current data: 916 folder log paths, 913 found in History, 3 not found in History.
- The 3 orphan entries are exactly why a bare path-reference design needs a deliberate policy. A folder entry that only stores a path would lose its ability to render the log after History deletion.

### Queue and scans

- `UPLOAD_QUEUE` is in-memory; final outcomes also live in History.
- Missing-log batches are in-memory; logs remain on disk and can be rescanned.
- `min_fight_skipped.json` remembers paths skipped by min-fight so they do not keep getting queued and skipped.
- `deleted_paths.json` suppresses watcher re-queue after deletes; manual upload can clear a path.

## 3. Audit findings

1. **Folders are the biggest normalization problem.** They duplicate 916 log records in `config.json`, cause large config rewrites, and require dual-writes/patches. The config is ~7.77 MB, almost entirely those copies.
2. **Feed is not truly independent.** It is an ordered path list resolved/filtered against History and Folders. It has no entries of its own and no snapshot.
3. **History writes are still snapshot-style.** Full delete/reinsert on many edits is wasteful and will worsen with history size.
4. **`deleted_paths.json` and `min_fight_skipped.json` are whole-file JSON state.** They are small-to-medium but grow, and each add/remove rewrites the file.
5. **The three orphan folder entries prove path-only folders are insufficient without a policy.** They must be preserved or explicitly handled.
6. **Caches and logs must not go in the database.** They are large, disposable, and benefit from file-level eviction/backup.
7. **External logs and Squad Planner are fine in the core DB.** They are small, related, and already relational.
8. **The queue is optional to persist.** History has final outcomes; a crash can lose live queue state but not the archive. Add `upload_jobs` only if you need reliable restart/retry recovery.
9. **Secrets are plaintext in config.** This is not solved by SQLite; use OS keychain/encrypted storage if required.

## 4. Recommended ownership model

| Store | Owns | Must not own |
|---|---|---|
| History | Full log record/archive, parsed metadata, notes/ranks for the archive | Folder membership or Feed order |
| Upload Feed | Ordered entries/UI recency; optionally a lightweight snapshot | Being filtered away by History/Folder changes |
| Folders/Subfolders | Collection membership, order, names/colors, and an independent entry snapshot | Deleting History rows or Feed entries |
| Deleted paths | Suppression for watcher/re-queue behavior | Treating a deleted log as deleted everywhere |
| Min-fight skips | Skip list and reasons | Deleting history/folder/feed entries |
| Queue | Live/retry state | Final archive truth (History owns that) |
| Caches | Derived blobs | Source-of-truth data |

Recommended rule: **no foreign-key cascade from History to Feed/Folders.** Use path indexes and application-level operations. Folder-to-subfolder cascades are fine because that is deleting the collection itself.

## 5. Proposed schema

All of this can live in the existing `history.db`; a separate `.db` file is not justified by the current sizes.

```sql
-- Collections: root folders and one-level subfolders share this table.
CREATE TABLE IF NOT EXISTS folders (
  id               TEXT PRIMARY KEY,
  name             TEXT NOT NULL,
  color            TEXT NOT NULL,
  parent_folder_id TEXT REFERENCES folders(id) ON DELETE CASCADE,
  position         INTEGER NOT NULL DEFAULT 0,
  created_at       INTEGER NOT NULL DEFAULT 0,
  updated_at       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_folders_parent ON folders(parent_folder_id, position);

-- Independent folder entries. A log may be in more than one folder.
-- entry_json is the independent copy/snapshot used when History is unavailable.
CREATE TABLE IF NOT EXISTS folder_entries (
  id          TEXT PRIMARY KEY,
  folder_id   TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  log_path    TEXT NOT NULL,
  position    INTEGER NOT NULL DEFAULT 0,
  added_at    INTEGER NOT NULL DEFAULT 0,
  entry_json  TEXT NOT NULL,
  UNIQUE(folder_id, log_path)
);
CREATE INDEX IF NOT EXISTS idx_folder_entries_path ON folder_entries(log_path);

-- Upload Feed: ordered entries. Feed is not filtered by Folder/History on read.
CREATE TABLE IF NOT EXISTS feed_items (
  log_path  TEXT PRIMARY KEY,
  position  INTEGER NOT NULL DEFAULT 0,
  added_at  INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_feed_position ON feed_items(position, log_path);

-- Suppression lists, not history.
CREATE TABLE IF NOT EXISTS deleted_paths (
  log_path   TEXT PRIMARY KEY,
  created_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS min_fight_skips (
  log_path     TEXT PRIMARY KEY,
  duration_sec REAL,
  limit_sec    REAL,
  created_at   INTEGER NOT NULL DEFAULT 0
);
```

Notes:

- `entry_json` can be the full `UploadRecord` for behavior parity, or a compact snapshot if you decide folders do not need full diagnostics/players after History deletion. Start with full copies only if exact folder cards after History deletion are required; otherwise use a compact snapshot and define the fallback.
- If a log can only belong to one folder, add `UNIQUE(log_path)` to `folder_entries`; current behavior appears to allow multiple folders, so many-to-many is safer.
- Enforce “folders cannot nest deeper than one level” in application code or a trigger; SQLite constraints for depth are awkward.
- Add `upload_jobs` later if needed:

```sql
CREATE TABLE IF NOT EXISTS upload_jobs (
  log_path    TEXT PRIMARY KEY,
  state       TEXT NOT NULL, -- queued/active/onhold/processing/failed/done
  attempts    INTEGER NOT NULL DEFAULT 0,
  batch_id    TEXT,
  error_msg   TEXT,
  queued_at   INTEGER,
  started_at  INTEGER,
  finished_at INTEGER
);
```

Do not put caches, EVTC files, or HTML reports in these tables.

## 6. Best plan

### Phase 0 — decisions and safety

- Decide the folder snapshot policy:
  - full `UploadRecord` copy in `folder_entries.entry_json` (current behavior, more duplication), or
  - compact snapshot + History enrichment (smaller, but limited display if History is gone).
- Decide Feed snapshot policy:
  - Feed as ordered references only, showing “missing log” if History is gone, or
  - Feed entries with a compact snapshot if Feed must render after History deletion.
- Decide re-upload behavior: History updates; Feed/Folder entries do not auto-sync unless the user chooses “sync copies.”
- Back up `config.json`, `history.db` (+ `-wal`), and the relevant cache directories.
- Add a schema/migration version in `history_meta`.

### Phase 1 — schema and shadow migration

1. Add the tables above; keep the old `config.json` folder/feed structures intact.
2. Backfill folders/subfolders from `config.json` into `folders`/`folder_entries`, preserving all 916 entries and the 3 orphans via `entry_json`.
3. Backfill Feed order from `feed.json` into `feed_items`; do not filter by History/Folders.
4. Backfill `deleted_paths` and `min_fight_skips`.
5. Verify counts: 9 roots, 18 subfolders, 916 folder entries, 3 orphans preserved, Feed 3 paths, 4,555 deleted paths, 187 min-fight skips.
6. Keep old reads/writes working. Do not delete `config.sessions` yet.

### Phase 1 verification (implemented)

- Added `src-tauri/src/db_normalization.rs` with the `folders`, `folder_entries`, `feed_items`, `deleted_paths`, and `min_fight_skips` tables, plus a startup one-time backfill guarded by `history_meta.db_normalization_v1`.
- The backfill reads the current `config.json` folders/subfolders, `feed.json`, `deleted_paths.json`, and `min_fight_skipped.json`; it never rewrites or deletes the legacy JSON.
- Live verification on the current install: 9 roots, 18 subfolders, 916 folder entries, 1 feed item, 4,597 deleted paths, 386 min-fight skips. Every folder's position/path list matches `config.json` exactly; the 3 orphan entries remain present as full snapshots.
- Restart is idempotent: the second run reports `migrated=false` and does not duplicate rows.
- `cargo test --lib`: 106 passed, 0 failed, 8 ignored. `npm run check`: 0 errors, 0 warnings.
- Remaining Phase 2 work: switch folder/Feed reads and writes to SQL, remove the History/Folder filters from Feed reseeding, update rank/delete/move operations, and test the full independence matrix. Legacy JSON stays untouched for rollback.

### Phase 2 — switch the app to the new stores

1. Implement repository/service functions for folders, Feed, deleted paths, and min-fight skips.
2. Move folder create/rename/delete/add/move/remove operations to SQL with transactions.
3. Move Feed order/add/remove operations to SQL; Feed order is already SQL-backed. Full independence still requires removing the History/Folder filters from Feed reseeding.
4. Update History edits to stop patching folder copies. If explicit sync is added, make it a user action.
5. Update deletion commands:
   - delete History → only History;
   - delete Feed entry → only Feed;
   - remove folder entry → only that entry;
   - delete folder → cascade that folder's entries/subfolders only.
6. Keep `config.json` legacy fields untouched as rollback for one release. Optionally mirror writes during validation, but avoid dual-write divergence if possible; backup-based rollback is simpler.

### Phase 3 — cleanup and verification

1. Remove `config.sessions` and legacy `config.squad_plans` after the migration has been stable.
2. Update export/import: decide whether folders/Feed are included; do not export full log records by default.
3. Remove old JSON write paths for folders/feed/deleted/min-fight.
4. Measure: config size, DB size, WAL growth, folder/Feed operation latency, and history write latency.
5. Add regression tests for the independence matrix and migration counts.

### Phase 4 — History write-path fix

This is related but can be a separate workstream:

- Replace full load/delete/insert with targeted operations:
  - upsert one record,
  - delete specific paths,
  - update specific columns,
  - transaction for multi-record changes.
- Keep a lock/transaction for read-modify-write operations, but do not rewrite unrelated rows.
- Add indexes only after query profiling; current indexes are timestamp, boss, status, CM, favorite.
- Consider moving `diagnostics` to a separate `log_diagnostics` table/file if history size or write cost becomes a problem; do not normalize everything at once.

### Phase 5 — optional extras

- `upload_jobs` if crash-safe queue recovery is required.
- Child tables for notes/ranks if they grow or need independent editing/audit.
- Analytics materialized tables/views if SQL analytics outgrow JSON parsing.

## 7. Tests that must pass

- Delete from History → Feed entry and Folder entry still exist; folder/feed display either uses their snapshot or shows “missing from History” as designed.
- Delete from Feed → History and Folder entries still exist.
- Remove one Folder entry → History and Feed still exist.
- Delete Folder → its entries/subfolders disappear; History/Feed unaffected.
- Rename/move folder → History/Feed unaffected.
- Re-upload same path → History updates; Feed/Folder do not silently change unless explicit sync.
- Migration is idempotent; running twice does not duplicate entries.
- The 3 orphan folder entries survive migration and remain renderable via their snapshot.
- Folder deletion does not delete History rows.
- Feed order/pagination works without consulting History/Folders.
- History single-record edit no longer rewrites the full table (test row counts/WAL or query counts).

## 8. What not to do

- Do not put EVTC logs, EI JSON, HTML reports, or parsed stat blobs in SQLite.
- Do not create many small `.db` files for related data; SQLite cross-file transactions/backup are more complex than one DB with tables.
- Do not add foreign-key cascades from History to Feed/Folders; that would recreate the behavior you want to eliminate.
- Do not delete `config.sessions` in the same release that first switches reads without a backup and rollback plan.
- Do not “normalize” every JSON blob immediately; fix the ownership and write-path problems first.

## 9. Recommended immediate next step

Implement Phase 1/2 as a separate, reviewable change on `db-normalization`:

1. Add tables + migration/backfill.
2. Keep legacy config as rollback.
3. Switch folder/Feed reads/writes to SQL.
4. Enforce and test independence.
5. Only then remove legacy config and optimize History writes.

The first measurable win should be a much smaller `config.json` and no full-config rewrites when folders change. The larger correctness win is making History, Feed, and Folders explicitly independent instead of relying on copies and filters.