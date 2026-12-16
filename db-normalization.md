# Database Normalization Audit & Plan

Branch: `db-normalization`  
Status: Phase 1 implemented (schema + one-time shadow backfill). Phase 2 is partially switched: SQL is authoritative for Folders, Feed snapshots, deleted paths, and min-fight skips. Feed reads/writes persist ordered `UploadRecord` snapshots, and Feed reseeding no longer filters by History/Folder membership; missing snapshots render as explicit “Missing from History” rows. Deleting History + its file no longer removes the Feed snapshot. Min-fight skip rows keep their duration/limit metadata; the JSON mirror stays paths-only. Legacy JSON/config mirrors remain for rollback. History still uses full snapshot writes; Phase 3 cleanup is not started.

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
| Upload Feed order | `feed.json` | 2 paths; ~223 bytes | Make an explicit Feed table if Feed is to be independent |
| Deleted-path suppression | `deleted_paths.json` | 4,598 paths; ~343 KB | Move to a table; nearly history-sized and whole-file rewrites |
| Min-fight skips | `min_fight_skipped.json` | 386 paths; size grows | Move to a table; grows and whole-file rewrites |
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
  - are in the deleted set, or
  - no longer exist in History.
  Folder membership is intentionally not a filter: Feed and Folders are independent stores.
- Path matching is case-insensitive and slash-normalized via `canonicalPath()`; this is required because `feed_items` stores paths in one case while History uses another.
- Current Feed is therefore not independent: it is filtered by History, and it stores only paths, not a full record.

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
5. Verify counts on the target install (current: 9 roots, 18 subfolders, 916 folder entries, 2 Feed items, 4,598 deleted paths, 386 min-fight skips).
6. Keep old reads/writes working. Do not delete `config.sessions` yet.

### Phase 1 verification (implemented)

- Added `src-tauri/src/db_normalization.rs` with the `folders`, `folder_entries`, `feed_items`, `deleted_paths`, and `min_fight_skips` tables, plus a startup one-time backfill guarded by `history_meta.db_normalization_v1`.
- The backfill reads the current `config.json` folders/subfolders, `feed.json`, `deleted_paths.json`, and `min_fight_skipped.json`; it never rewrites or deletes the legacy JSON.
- Live verification on the current install: 9 roots, 18 subfolders, 916 folder entries, 2 Feed items, 4,598 deleted paths, 386 min-fight skips. Every folder's position/path list matches `config.json` exactly; the 3 orphan entries remain present as full snapshots.
- Restart is idempotent: the second run reports `migrated=false` and does not duplicate rows.
- `cargo test --lib`: 111 passed, 0 failed, 8 ignored. `npm run check`: 0 errors, 0 warnings.
- Feed snapshots round-trip order and full `UploadRecord` data; missing snapshots remain rows with `record: null` instead of being dropped. Folder save/load preserves roots, subfolders, entry order, and snapshots (new tests).
- Min-fight skip rows persist their duration and limit, and re-marking updates the metadata; the JSON mirror is paths-only. Tested.
- Shelf saves do not clobber other stores: folder replacement leaves the Feed and unrelated tables intact, and Feed saving leaves folders intact (new test).
- Phase 2 core is wired: Folders load/save from SQL, Feed snapshots load/save and backfill from History, deleted paths/min-fight skips use SQL with JSON fallback, and Feed reseeding uses snapshots only.
- Deleting History + its file now leaves the Feed snapshot and Folder entries intact; the Feed entry can be deleted separately. Rank updates still mirror to folder snapshots so folder-only logs can carry ranks; this is the one deliberate cross-store edit, not a delete/move.
- Remaining: automated UI independence-matrix tests for delete/move, remove the legacy JSON/config mirror (Phase 3), and the History single-row write-path fix. Legacy JSON stays untouched for rollback.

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

### Phase 2B — Feed snapshot (approved model)

Decision: the Upload Feed stores its own ordered snapshots. Path-only is no longer the source of truth, and Feed entries must never be filtered by History or Folder membership.

Status: implemented. `feed_items.entry_json` stores each snapshot; startup backfills missing snapshots from History; `get_feed_entries`/`save_feed_entries` read/write snapshots; the frontend reconstructs missing snapshots as explicit “Missing from History” rows and no longer filters by History/Folder. `feed.json` still receives the path list for old-app rollback.

1. Schema
   - Add `entry_json TEXT NULL` to `feed_items` (existing table, additive migration).
   - Add a `feed_snapshot_version` meta value for future format changes.
   - Backfill every existing `feed_items.log_path` from the History rows (using the existing History row mapper) into `entry_json`; leave `entry_json NULL` only when no History row exists, and render that as an explicit missing entry (not a silent drop).

2. Rust
   - Add `FeedEntryPayload { file_path: String, record: Option<UploadRecord> }` and `FeedEntry { file_path: String, record: Option<UploadRecord> }` in `db_normalization.rs`.
   - Add `save_feed_entries(app, entries) -> Result<(), String>`: one transaction, delete+insert all rows, ordered by input order, cap to 500, serialize each `record` with `serde_json::to_string`, store `NULL` when absent.
   - Add `load_feed_entries(app) -> Result<Vec<FeedEntry>, String>`: select `log_path, entry_json, position`, parse `entry_json`, return in order. A parse failure yields `record: None`, not a dropped row.
   - Keep the old `get_feed`/`save_feed` commands and `feed.json` path list for rollback. The old path-only `save_feed` writes `entry_json NULL`; the new app uses the new commands.
   - Backfill is idempotent and reports how many snapshots were written and how many path-only/missing rows remain.

3. Frontend
   - `persistFeed()` maps `uploads` to `{ file_path, record }`, debounces 600 ms, calls `save_feed_entries`, and still writes the `feed.json` path list for old-app rollback.
   - `reseedFeed()` calls `get_feed_entries` and maps snapshots directly. Remove the History lookup and the deleted-path drop from Feed reconstruction. Keep `deletedPaths` only for watcher suppression; deleting a Feed entry removes its row instead of hiding it.
   - Add an explicit missing-entry render for `record: None`: show the file path, “Missing from History,” and the available actions. Do not invent a boss/duration.
   - `groupedFeed`, filtering, copy-links, and feed-only delete must handle snapshots and missing rows. Folder membership is not read.

4. Migration/rollback
   - Back up `history.db` and `config.json` before the migration.
   - Run the feed snapshot backfill in one transaction; verify counts before switching.
   - Keep the old commands and `feed.json` for one release. Verify an old app can still read the path list from `feed.json`.
   - Remove the path-only fallback only after the snapshot version has been stable.

5. Tests
   - Snapshot round-trip preserves order, ranks, notes, status, and duration.
   - Delete from History → Feed snapshot still renders fully.
   - Delete from Feed → History and Folder entries still exist.
   - Move to a Folder → Feed snapshot remains and renders fully.
   - Re-upload → History updates; Feed snapshot updates only on explicit Feed refresh/sync, not silently.
   - Migration runs twice without duplicates; path-only rows render as missing, not disappear.
   - Feed order/pagination works without consulting History/Folders.

6. Risks
   - Feed snapshots duplicate record data; the 500 cap bounds it.
   - A corrupt `entry_json` must stay visible as missing, not vanish.
   - Old-app rollback depends on `feed.json` remaining written.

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

## 10. Current status (2026-12-15)

Min-fight skips persist duration/limit metadata; the JSON mirror is paths-only. Deletion is store-scoped: Delete Log & File removes History + file only, leaving Feed/Folder entries for separate deletion.

Phase 3A core is implemented: settings-only saves use a new scoped path that does not write SQL folders and strips the embedded `sessions`/`squad_plans` mirrors; folder operations pass an explicit folder scope. `save_config` remains the full legacy writer for rank sync/import/migration. Guard tests prove the settings path leaves SQL folders/JSON mirror untouched and the folder path writes both. Phase 3B/3C are not implemented.

Phase 4A is implemented in `src-tauri/src/history_repo.rs`: one-row upserts, targeted favorite/status/rank/notes updates, and one-transaction batch replacement that skips missing paths. `add_to_history` upserts a single row, and `merge_history_updates` replaces only matched rows without loading the full history; both fall back to the old full write only when the History DB is absent. `set_vl_ranks` skips the History write entirely for folder-only logs and only falls back to the full write on pre-SQL installs. `load_history` orders by timestamp desc so the new single-row upsert does not change UI ordering. Remaining full writes are clear-all, migration/rebuild, recovery/status updates, and the pre-SQL fallback.

All primary History-mutating commands now take `HISTORY_LOCK` for their whole targeted transaction via `config::with_history_db`, so they cannot interleave with a full rebuild. Note writes also work when the History row is absent from SQL: with a DB present they are a clean no-op instead of falling back to the JSON mirror and silently writing a stale copy. A seeded 3-row test verifies that replacing one row leaves the other rows' status, favorite, rank, and notes unchanged.

Rank sync decision: keep `set_vl_ranks` syncing Folder/Subfolder copies. Export/import decision: keep export portable (it loads folders from SQL), but everyday saves omit the mirrors.

Earlier baseline (before 4B/4C): full `cargo test` was 120 passed / 8 ignored; the slow Cerus fixture is filtered from timed runs, and `cargo check` / `npm run check` are clean.

## 11. 4B/4C implemented (2026-12-16)

### 4B — targeted History writes locked in

- `config.rs` has a test-only `FULL_HISTORY_WRITES` counter incremented by `save_history`.
- `add_to_history` now uses a targeted `add_history_record_conn` helper (`history_repo::upsert_history_record`) when the History DB exists; the old full rewrite remains only as the pre-SQL fallback.
- Test `targeted_add_does_not_increment_full_history_write_counter` passes: a targeted add leaves the full-write counter unchanged.
- Remaining full writes are intentional: clear-all, `clear_history_cache`, migration/rebuild, and pre-SQL fallback.

### 4C — portable settings export/import

- New `src-tauri/src/config_export.rs` implements a `portal-protocol-settings` v1 envelope:
  - `settings` (mirrors `sessions`/`squad_plans` stripped),
  - `folders` from the SQL Folders store,
  - `feed` from the SQL Feed store with `record: null` preserved for missing snapshots,
  - `deleted_paths`,
  - `min_fight_skips` with duration/limit metadata.
- `apply_settings_export` creates a timestamped backup first, writes all four SQL stores in one transaction via `replace_all_shelf_conn`, then writes settings with `save_config_scoped(..., false)`. Legacy full-config exports still import through the old `save_config` path.
- `export_config` / `import_config` now use this module. `import_config` also re-syncs autostart and the watcher from the imported settings.
- `db_normalization` has transaction helpers (`write_sessions_tx`, `write_feed_entries_tx`, `write_deleted_paths_tx`, `write_min_fight_skips_tx`) plus `replace_all_shelf_conn`; `MinFightSkipRecord` derives `Serialize`/`Deserialize` so skips survive export.
- Tests: `config_export::tests` (4 passing), `replace_all_shelf_conn_writes_all_stores`, `targeted_add_does_not_increment_full_history_write_counter`.

### Verification

- `cargo test --lib`: 136 passed, 0 failed, 8 ignored (the slow Cerus fixture is ignored in normal runs).
- `npm run check`: 0 errors, 0 warnings.
- `npm run build`: production SvelteKit build succeeded.
- Full suite: 136 passed / 0 failed / 8 ignored with the final logic; the last change was indentation-only cleanup in `import_config`, followed by the targeted 4B/4C tests passing.

### Remaining manual check

Unit tests cover the envelope and the SQL transaction, but not a full Tauri `AppHandle` export → import round-trip. The manual check is: export, delete/rename a folder and a Feed entry (or move one), import the export, then verify Folders, Feed snapshots/missing entries, deleted paths, min-fight skips, and that `config.json` does not contain the full folder/squad arrays. Backup path is printed in the import log and returned in `ImportReport`.

No commit or push has been made. The working tree is on `db-normalization` with the 3A/4A changes plus 4B/4C.