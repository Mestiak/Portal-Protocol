# Performance & Idle Resource Audit — Portal Protocol v0.8.8

Date: 2026-12-11  
Branch: `performance-and-idle` (local, `3ae13cf`)  
Scope: evaluation and documentation. The original audit was read-only; an implementation addendum was added after the build blocker was fixed. No commit or GitHub push yet.

## 0. Bottom line

The app is **not idle** during the measurement. It is in a long-running startup self-heal that repeatedly asks dps.report for full Elite Insights JSON on logs that do not need to be re-checked.

The dominant problem is the CM/LCM repair in `src-tauri/src/uploader.rs:1415`:

- It loads the whole history and clones it (`load_history` at 1417, `working = snapshot.clone()` at 1431).
- It treats **any log with `is_quick_play = NULL` and a URL as needing a network check** (`quickplay_bad` at 1462).
- There are **4,223** such logs. Of those, **3,533 are outside the Quick Play allowlist** and should be `false`, while only **690** are actually Quick-Play-eligible.
- The repair fetches the full dps.report JSON (typically 16–35 MB per log) for a few boolean flags (`uploader.rs:1620-1625`).
- When a non-Quick-Play boss is checked and is not Quick Play, the code **never writes `is_quick_play = false`**; it only writes `true` when it sees a Quick Play buff (`1684-1697`). So those 3,533 logs stay `NULL` and are re-queried on the next launch.
- There is no rate limit or concurrency cap in this repair, despite dps.report’s known 25 requests/60 s limit. The repair can therefore hammer the service for hours.
- The same pattern affects LCM: `lcm_bad` includes `NULL`/`false` (`1604`, `1651-1668`), but the code only writes `Some(true)`; it never writes a verified `false`. Logs that are genuinely not LCM can be re-queried repeatedly.
- `cm_verified` is only set when dps.report returns a boolean (`1627-1634`). If the request fails or returns no `isCM`, the record stays unverified and is retried on the next launch.

The measured 5-minute sample is therefore a **busy/repair baseline**, not an idle baseline:

| Metric (median, late sample) | Startup (<200 s) | Late (≥200 s) |
|---|---:|---:|
| App working set | 484 MB | 485 MB |
| WebView2 working set (app-associated) | 488 MB | 339 MB |
| App CPU (% of one core) | 63.5% | 76.5% |
| WebView2 CPU (% of one core) | 36% | 26% |
| System CPU (total) | 69.5% | 67% |
| App disk read | 3.7 MB/s | 6.4 MB/s |
| App disk write | 1.1 MB/s | 0 MB/s |

The app process ranged from 370 MB to 568 MB working set; WebView2 from 336 MB to 488 MB. Direct sampling showed the app at **524.7 MB working set / 499.9 MB private bytes / 496 handles** while the repair was active. Twelve system-wide `msedgewebview2` processes summed to 574 MB, but that includes other apps; the app-associated WebView2 set was about 339 MB in the later samples.

The next step is not another database replacement. The history DB is already SQLite and healthy. The remaining JSON duplication is in `config.json` session data, and the real idle bug is the repair loop.

---

## 1. Environment and data measured

- Windows 11, 16,221 MB RAM total, about 5.5–6.6 GB free during the sample.
- App: `target\debug\gw2-log-uploader.exe` (PID 19888), debug build under `npm run tauri dev`, with Vite/HMR running. This is **not** a release build; dev tooling and HMR add overhead.
- UI title: `Portal Protocol - v0.8.8`.
- Active view: Uploads Feed, showing `0 of 0`. The history database still had 4,485 rows, so the empty feed view was not the source of the load.
- History DB: `%APPDATA%\com.usuario.gw2-log-uploader\history.db`
  - 4,485 rows
  - 20,369,408 bytes (about 19.4 MB)
  - `history.db-wal` 0 bytes, `history.db-shm` 32,768 bytes
  - SQLite tables: `history`, `external_logs`, `squad_plans`, `squad_subgroups`, `squad_slots`, `slot_roles`
- Config: `%APPDATA%\com.usuario.gw2-log-uploader\config.json`
  - 7,380,728 bytes (about 7.0 MiB)
  - 9 sessions
  - about 900 logs stored inside sessions/folders
- Legacy files in the same directory:
  - `history.json`: 7,250 bytes
  - `history.json.bak`: 15,243,264 bytes
  - `feed.json`: 2 bytes (file paths only — good)
  - leftover `config.tmp.*` up to 3,828,736 bytes and `history.tmp.*` up to 15,346,688 bytes

The history DB is the right architecture: 4,485 rows in about 19 MB, with no WAL growth during the sample. It should not be replaced with another database. The duplication is elsewhere.

`config.json` is the concern: 900 session logs in 7.0 MiB is roughly 8 KB per log. Those are full `UploadRecord` objects, duplicating data already in `history.db`. If sessions eventually hold all 4,485 logs, config.json could reach roughly 35–40 MB, and every settings save would rewrite that file. That is a scaling risk, not the current 5-minute CPU/IO problem.

---

## 2. Method and measurement caveats

I sampled the app process and its `msedgewebview2.exe` children every 10 seconds for 300 seconds, including:

- working set, private bytes, threads, handles
- CPU percent delta
- disk read/write MB/s
- system CPU and free RAM

Two caveats:

1. **CPU percent is percent of one core**, not total system CPU; values above 100 are possible. System CPU is total.
2. The sampler’s private-bytes fields returned 0. A direct `Get-Process` check gave the app 499.9 MB private bytes and 524.7 MB working set. WebView2 private bytes were not measured per app; the app-associated WebView2 working set was about 339 MB late in the sample.

The app was still inside the startup repair for the entire sample. There were established connections from PID 19888 to `104.26.8.194:443` (dps.report/Cloudflare) during sampling, and `history.db` was being written. So the numbers below describe **repair/startup activity**, not a clean “open the app and do nothing” state.

A clean idle baseline requires either completing the repair once or disabling/fixing the repair before measuring. I did not change the app to force that, per the “no changes” instruction.

---

## 3. What the app is actually doing

### 3.1 Startup CM/LCM self-heal — the dominant load

`repair_history_cm_flags` (`src-tauri/src/uploader.rs:1415`) runs at startup from `lib.rs`. It:

1. Loads the entire history snapshot (`1417`).
2. Clones it into `working` (`1431`).
3. Counts `repair_total` by scanning every record (`1439-1465`).
4. Iterates every record (`1479`).
5. For any record with a URL and a missing/incorrect mode flag, calls:

   `https://dps.report/getJson?permalink=...`

   (`1620-1625`)
6. Parses the full JSON response, extracts a few booleans, and optionally writes the record back (`1698-1703`).

The repair candidate counts from `history.db`:

| Condition | Count |
|---|---:|
| Total history rows | 4,485 |
| Rows with a URL | 4,479 |
| `is_quick_play IS NULL` with URL | **4,223** |
| — of which inside the Quick Play allowlist | 690 |
| — of which outside the allowlist | **3,533** |
| `cm_verified IS NULL` with URL | 1,509 |
| `is_lcm IS NULL` with URL | 605 |
| `success = false`, HP left ≤ 1, with URL | 28 |
| `is_convergence = true` | 107 |

`repair_total` is at least 4,223 because of quickplay alone; the exact union is slightly higher/lower due to overlaps.

The critical code path:

```rust
let quickplay_bad = rec.is_quick_play.is_none() && rec.url.is_some();
...
if (!cm_bad && !cm_local_override && !lcm_bad && !success_bad && !quickplay_bad)
    || rec.url.is_none()
{
    continue;
}
...
let ok = match client.get(&url).send().await { ... };
...
if quickplay_bad {
    if let Some(buffs) = json.get("presentInstanceBuffs")... {
        if ... QUICK_PLAY_BUFF_IDS ... {
            rec.is_quick_play = Some(true);
            break;
        }
    }
}
```

There is no `else` that writes `Some(false)`, and no separate “quickplay verified” flag. For a non-Quick-Play boss, dps.report simply does not contain a Quick Play buff, so nothing is written. The next launch sees `NULL` again and repeats the full JSON fetch.

The same issue exists for LCM:

```rust
let lcm_bad = lcm_eligible && (rec.is_lcm.is_none() || rec.is_lcm == Some(false));
...
if lcm_bad {
    let from_dps = is_legendary_cm(&json);
    let from_local = rec.is_lcm == Some(true);
    ...
    if from_dps || from_local || local_says_lcm {
        rec.is_lcm = Some(true);
    }
}
```

It only writes `true`. A record that is genuinely not LCM and is stored as `false` or `NULL` stays unverified.

CM is slightly better because `cm_verified` is set when dps.report returns a boolean. But if the request fails, times out, or returns no `isCM`, `cm_verified` remains `NULL` and the record is retried on every launch.

The repair also does not use the existing local EVTC buff scan for Quick Play on non-convergence logs, even though `parse_is_quick_play` exists. It always goes to dps.report. For logs with a local file, the local buff scan could answer most Quick Play questions without a 16–35 MB download.

The repair also has no rate limit or concurrency control. It uses one `reqwest` client with a 10-second timeout (`1421-1424`). dps.report’s public limit is about 25 requests/60 s; 4,223 requests would take hours even at the maximum, and the app does not appear to honor that limit. This is both a resource problem and a service-etiquette/429 problem.

### 3.2 The 20-second status poll

`src/routes/+page.svelte:4571-4592` sets an interval every 20 seconds that:

- calls `checkDpsReportStatus()`, `checkBackupDpsStatus()`, and `checkWingmanStatus()`
- filters `allHistory` for `On Hold` logs not already in `dpsQueue` and enqueues retries (`4575-4576`)
- filters `allHistory` for Wingman `in_progress` logs not in `wingmanQueue` and triggers verification (`4579-4588`)
- filters `allHistory` again for `On Hold` failed logs and enqueues Wingman retries (`4590-4591`)

With 4,485 history rows, that is roughly three full-array scans every 20 seconds, plus service checks and possible retries. The scans themselves are probably small compared with the repair, but they are unnecessary when the app is idle and nothing has changed. The service checks can also block for seconds when dps.report/Wingman are slow or down.

This is a real recurring idle cost, but it is not the 75% app CPU / 6 MB/s disk read seen in the sample; the repair dominates.

### 3.3 Full history is loaded into RAM

`loadFullHistory` (`src/routes/+page.svelte:4162-4169`) gets the row count and then requests every row:

```ts
const count = await invoke("get_history_count");
const limit = count; // load all; DB reads are fast
allHistory = await invoke("get_history_page", { page: 0, limit });
```

The comment at 4152-4157 says the cap is 100,000 and that filtering/paging stay client-side because `FilterBar` needs the full filtered set and distinct bosses.

That means the UI holds every full `UploadRecord` — 4,485 of them — including fields not displayed on the current page. Each record includes boss HP/phase data, players, diagnostics, ranks, etc. This is a significant baseline memory cost and will grow with history size. It also makes the 20-second filter scans operate on a large in-memory array.

A better design is a slim in-memory index (file path, boss, timestamp, mode, outcome, rank, folder/session membership) plus paginated/full-record fetches for the selected page and details. Counts, distinct bosses, and search can move to SQLite. That would reduce the working set without changing the user-visible behavior. It is a larger change than the repair fix and should be done after the repair is stopped.

### 3.4 Startup repairs clone history and repeat on every launch

Several startup repairs load the full history:

- `repair_history_cm_flags` at `uploader.rs:1415` — full clone plus network sweep.
- `repair_history_vl_ranks` at `1905` — full load, iterates records with a `vl_rank`, recalculates auto ranks.
- `repair_history_story_classification` at `1968` — full load, re-classifies story records; fetches dps.report only for story records with missing success/duration/account/processing state.
- `repair_history_cerus_empowered_stacks` at `1744` — full load, processes Cerus/Febe records and reads local files.
- `repair_history_group_dps` at `1821` — Golem-only; currently 0 Golem rows with null `group_dps`, so it is effectively a no-op.

The full-history clones are not the main CPU/network cost, but they add startup memory/CPU and mean every launch re-reads and re-evaluates the entire history. The bigger issue is that there is no completion marker per repair. If a request fails, the work remains “unfinished” and the next launch repeats it. The code comment at 1699-1701 says the intent is to persist each corrected record so the next launch re-finds less work — but the quickplay/LCM paths do not persist a negative result, so that intent is not fully achieved.

### 3.5 `config.json` duplicates session logs

The history DB is SQLite and should stay that way. However, `config.json` is about 7.0 MiB and contains 9 sessions with about 900 full log records. `persistConfig` writes the whole config, including `sessions`, so a settings change rewrites a multi-megabyte file. The autosave debounce is in `src/routes/+page.svelte` around 5903; it is debounced, but the payload is large.

This is the next JSON duplication problem. The clean direction is to store session/folder membership as references (folder IDs, file paths, order, user notes/favorites that are not already in history) and join against `history.db`, or move session metadata into SQLite. That would remove the 7 MB duplication and prevent sessions from becoming the largest store. It is a migration with backward compatibility requirements, so it should be planned separately and not mixed with the repair fix.

### 3.6 Smaller findings

- **ApiTracker 1-second tick** (`src/routes/ApiTracker.svelte:905-907`): when that tab is mounted, it updates countdown strings every second. It is a small, bounded cost and only while the tab is visible. Not worth complexity unless measurements show it matters.
- **Watcher:** file-system watching is event-driven; it is not a periodic idle cost. It only matters when files arrive.
- **Temp/backups:** `history.json.bak` and `history.tmp.*` are migration/interrupted-write leftovers. They are disk-space issues, not idle CPU. Clean them only after a backup/verification; the user prefers backup-first and does not want automatic deletion.
- **Empty feed:** the active Uploads Feed showed `0 of 0`. That is a UI/data-state observation, not a performance finding; the history DB had 4,485 rows.

---

## 4. Measured numbers (busy/repair baseline, not idle)

300-second sample, 10-second intervals, 30 samples. “Late” is elapsed ≥200 s.

| Metric | Startup (<200 s, n=16) | Late (≥200 s, n=14) |
|---|---:|---:|
| App working set | median 484 MB (416–660) | median 485 MB (370–568) |
| App-associated WebView2 working set | median 488 MB (488–489) | median 339 MB (336–488) |
| App CPU (% of one core) | median 63.5% (0–87) | median 76.5% (16–98) |
| WebView2 CPU (% of one core) | median 36% (0–57) | median 26% (10–35) |
| System CPU (total) | median 69.5% (28–91) | median 67% (37–99) |
| App disk read | median 3.7 MB/s (0–104.1) | median 6.4 MB/s (0–23.3) |
| App disk write | median 1.1 MB/s (0–63.8) | median 0 MB/s (0–8.2) |

Direct sample while the repair was active:

- App: 524.7 MB working set, 499.9 MB private bytes, 496 handles.
- System-wide `msedgewebview2`: 12 processes, 574 MB summed working set (includes other apps).
- Network: established connections from PID 19888 to `104.26.8.194:443` (dps.report/Cloudflare).
- `history.db` mtime changed during the sample; WAL was 0 after writes.

These numbers should not be presented as “idle app uses X.” They show the app doing sustained repair work. The app process is not leaking obviously — working set fluctuates in the 370–568 MB range rather than climbing monotonically — but it is busy.

---

## 5. Why this is not a valid idle baseline

A clean idle baseline would require:

1. The app open on a stable screen (no upload, no retry storm, no repair banner/progress).
2. Startup repairs complete or disabled for the measurement.
3. The watcher idle and no files arriving.
4. A release build, with Vite/HMR stopped, because the current build is debug and has dev tooling overhead.
5. At least 10 minutes of samples, with the first 2 minutes discarded as startup/GC.

The current sample fails 1–3. The app is still fetching dps.report and writing history. The 75% app CPU and 6 MB/s disk read are repair symptoms. Fixing the repair is the prerequisite for a meaningful idle measurement.

---

## 6. Proposed fixes, ranked

### P0 — Fix Quick Play / LCM / CM verification (highest impact, lowest UI risk)

Target: `repair_history_cm_flags` in `src-tauri/src/uploader.rs`.

1. **Gate Quick Play on the allowlist.** Only treat `is_quick_play IS NULL` as repair-worthy when the boss is in `QUICK_PLAY_BOSS_NAMES` (and for convergences, when the local buff scan is applicable). For every other boss, set `is_quick_play = Some(false)` locally. This alone removes the 3,533 non-Quick-Play re-queries.
2. **Persist a negative Quick Play result.** When dps.report is checked for a Quick-Play-eligible boss and no Quick Play buff is present, write `is_quick_play = Some(false)`. Then the existing “not None” guard stops re-querying. A record that was checked and is not Quick Play is not “unknown.”
3. **Use the local EVTC buff scan first.** For logs with a local `.zevtc`/`.evtc` and a Quick-Play-eligible boss, run the existing local Quick Play parser and write the result. Fall back to dps.report only when the local file is missing or the parser is inconclusive. This avoids most full JSON downloads.
4. **Do the same for LCM.** When LCM is checked and is not LCM, write `Some(false)`; do not leave `NULL`/`false` unverified. Gate on `boss_lcm_eligible`, and use local HP/statechange parsing first where available.
5. **Do not fetch the full dps.report JSON just for booleans.** If a lightweight mode/status endpoint exists, use it. Otherwise fetch once per permalink and cache the parsed result (the app already has EI/dps.report cache concepts), or at least reuse the cached EI JSON instead of re-downloading. The history already stores `is_cm`, `is_lcm`, `success`, and `is_quick_play`; repair should only fetch when a specific field is genuinely missing/unverified.
6. **Add a “checked, no answer” state.** If dps.report fails/times out, do not leave the row permanently unverified with no backoff. Use a retry counter/next-attempt time, or mark it `check_failed` and retry later at a controlled rate. Otherwise a permanent network failure becomes a permanent every-launch loop.
7. **Rate-limit and cap concurrency.** The repair should honor dps.report’s roughly 25 requests/60 s limit. Use a small queue (1–2 concurrent), 429 backoff, and a budget per launch. Do not fire 4,223 requests at once.
8. **Add a completion/retry marker.** Store per-repair state (last run, next attempt, per-record verification) so a failed launch resumes at the failed item instead of starting the full history sweep again. The per-record `cm_verified`/`is_quick_play` values are the right place; the problem is that negative results are not written.

Expected effect: repair work drops from ~4,223+ network candidates to a small number of genuinely unknown Quick Play/LCM records, and the app stops re-querying the same logs on every launch.

### P1 — Fix the 20-second idle poll

Target: `src/routes/+page.svelte:4571-4592`.

- Make the interval configurable or increase it substantially (e.g., 60 s) when idle.
- Pause the poll when the window is hidden/minimized, and resume on focus/visibility.
- Consolidate the three service checks into one coordinator so they do not stack.
- Avoid rescanning all of `allHistory` on every tick: keep a dirty flag or a small set of `On Hold`/in-progress/failed records updated when status changes. Only rescan when something changed or on a longer interval.
- Do not enqueue retries for records that are already queued/in progress; the current guards are good, but the scan should be cheaper.
- Keep the retry backoff and the 429/On Hold behavior intact.

Expected effect: removes roughly three full-history scans plus service checks every 20 seconds while idle. Lower risk than the repair fix, but it still touches UI/retry logic; test with On Hold and Wingman in-progress logs.

### P2 — Make startup repairs incremental and non-cloning

- Replace `load_history` + full clone with paged/streaming reads for the repair, or at least process in chunks and merge updates incrementally.
- Add a per-repair completion flag/version (CM, LCM, Quick Play, story, Cerus, VL ranks). Run only repairs that are incomplete or whose input version changed.
- Skip records that are already verified; do not re-query them.
- Cap concurrent repairs and network requests; show progress accurately (`repair_total` should reflect the actual remaining work, not every history row).
- For `repair_history_story_classification`, skip records already classified with a known story map id and complete fields; currently it may write many updates on every launch.
- For `repair_history_cerus_empowered_stacks`, skip Cerus records that already have a non-null stack count and correct Petrified state; only re-parse when needed.
- `repair_history_group_dps` is already Golem-only and effectively no-op here; keep it that way unless the user asks for broader group-DPS backfill.

Expected effect: faster startup, lower memory/CPU, no repeated full-history sweeps, and no re-fetching of verified logs.

### P3 — Slim the in-memory history and move filters/counts to SQLite

This is the larger change. Do it after P0–P2 so the idle baseline is clean.

- Add a lightweight history index: `file_path`, `boss_name`, `timestamp`, `is_cm`, `is_lcm`, `is_quick_play`, `success`, `vl_rank`, `is_story`, `status`, `folder/session membership`.
- Keep full records behind a per-page/detail fetch. The History page already pages 25 at a time.
- Move `get_history_count`, distinct boss lists, filtered counts, and search to SQL queries. The current comment says filtering/paging stay client-side because `FilterBar` needs the full filtered set; that is the reason to change the filter layer, not just the loader.
- Keep `allHistory` only if there is no better route; otherwise replace it with `index` + `pageRecords`.
- Watch out for code that assumes every record has all fields; the slim index must cover every field used for filtering/rendering, or fetch the full record when a row is selected.

Expected effect: lower baseline memory and cheaper filter changes for large histories. At 4,485 rows the benefit is moderate; at tens of thousands it is substantial.

### P4 — Slim `config.json` session data

- Store sessions/folders as references and lightweight metadata (folder IDs, ordered file paths, user notes/favorites that are not in history), not full `UploadRecord` objects.
- Join against `history.db` when rendering sessions/folders.
- If some session-only data exists, move it to a SQLite table rather than keeping full records in config.
- Add a migration that rewrites existing config.json once, with a backup, and preserves feed order/session membership.
- This removes the 7 MB duplication and prevents config from growing with the number of logs.

Expected effect: much lower config load/save and write amplification; less startup memory. Medium risk because sessions are user-visible and migration must be exact.

### P5 — ApiTracker 1-second tick

Only if measurements show it matters:

- Update countdowns at 1 s only when visible; otherwise update on visibility change or at a coarser interval (e.g., 5–15 s) and let the display show the next whole second.
- Clear the timer when the tab is unmounted (it already does in `onDestroy`).

Expected effect: negligible today; low priority.

---

## 7. How to verify the fixes

After P0 is implemented and tested:

1. Build a release binary (`npm run build` / Tauri release) and stop the Vite dev server.
2. Use a backup of `config.json` and `history.db`; do not experiment on the only copy.
3. Start the app with the repair fixed. Measure for 10–15 minutes:
   - discard the first 2 minutes as startup/GC;
   - sample app + app-associated WebView2 separately;
   - record working set, private bytes, CPU (percent of one core and total), disk I/O, network connections, and history/config file sizes.
4. Repeat with a clean/partial history or after forcing a repair, to verify the repair completes and then goes quiet.
5. Compare before/after:
   - repair wall time and number of dps.report requests;
   - requests to 429/timeouts;
   - app CPU and disk I/O after 5 minutes idle;
   - memory per launch and after 30 minutes idle;
   - no growth on repeated launches;
   - no duplicate/missing mode badges after the repair.
6. Acceptance criteria to propose:
   - no sustained dps.report traffic after the initial repair;
   - repair completes in a bounded time (e.g., minutes, not hours) or resumes incrementally;
   - app CPU median near idle after startup (a small, stable baseline), with no multi-percent sustained use from a hidden poll;
   - app/WebView2 working set stable within a small band over 30 minutes;
   - history/config sizes do not grow merely from opening the app;
   - UI badges remain correct for CM/LCM/Quick Play, including non-Quick-Play bosses and logs with missing local files.

The exact target numbers should come from the release build on the same machine; do not compare debug/dev numbers directly to release numbers.

---

## 8. Repository state

- Branch: `performance-and-idle` exists locally at `3ae13cf`.
- Committed locally on `performance-and-idle`; not pushed to GitHub.
- The commit includes `src-tauri/src/config.rs`, `db.rs`, `lib.rs`, `uploader.rs`, and `PERF-IDLE-AUDIT.md`.
- Build blocker fixed: the `slot_roles` SQL string in `db.rs` was unclosed and had an extra closing `)`. It now closes correctly and `cargo check` is clean.
- Verification: `cargo check` clean; `npm run check` reports 0 errors and 0 warnings; `npm run build` succeeds.
- `src-tauri/Cargo.toml` was restored from HEAD (only a CRLF/LF line-ending marker showed in the diff). The temporary `src-tauri/t.pdb` build artifact was removed.
- The history DB is already SQLite. The remaining JSON duplication is `config.json` session records and migration leftovers (`history.json.bak`, temp files).

---

## 9. What is safe to delete vs. what must stay (clarification)

The audit treats “repair code” as one thing. It is not. Deleting all of it would reintroduce wrong badges; deleting only the repeated network sweep is the safe move.

### Keep — targeted correctness fixes

1. **Convergences block** (`uploader.rs:1508-1560` and the surrounding convergence logic). dps.report does **not** run Elite Insights on convergences, so its `isCM` / `success` fields are blank. The local `.zevtc` parse is the only trustworthy source. There are **107 convergence records** in this history; all have `is_cm = true`, `is_lcm = false`, and Quick Play `null` (or a stale `true`). Deleting this would leave those badges wrong/unverified forever.
2. **`cm_local_override`** (`uploader.rs:1595-1600, 1636-1650`). This exists because dps.report’s `isCM` can be stale/wrong for newer CM-eligible bosses. The concrete case: **21 Vloxx records** are stored `is_cm = false` with `cm_verified = true`, even though Vloxx is CM-eligible. Without the local override, those stay Normal Mode. The Vloxx LCM one-time block also exists, and `vloxx_lcm_repair_done` is currently **false**, so that one-time repair has not completed.
3. **Targeted Ura LCM re-check.** Ura is LCM-eligible, and there are **311 Ura records stored `is_lcm = false`** (versus 102 `true`). The comment explains why: local EVTC cannot detect Ura LCM because arcdps does not emit the LCM statechange, so early uploads landed `false` and stayed wrong. Deleting this would leave those mislabeled. The repair should stay for this targeted case, but it should not blanket-re-query every LCM-eligible `false` forever.
4. **Cerus / VL-rank / story repairs** are separate one-time fixups. Do not delete them as part of this cleanup without checking their own data and completion flags; they were added for different wrong-value problems.

### Delete or replace — the broken broad sweep

1. **Blanket `quickplay_bad`** (`uploader.rs:1614`): `rec.is_quick_play.is_none() && rec.url.is_some()`. This is 4,223 records, of which 3,533 are outside the Quick Play allowlist. It should not be a blanket network rule. Set `Some(false)` locally for non-Quick-Play bosses; use the local buff scan for Quick-Play-eligible logs; only use dps.report for the small remainder, and write `false` when the check proves negative.
2. **Blanket `lcm_bad` for every LCM-eligible `false`** (`uploader.rs:1604`): this re-queries Ura’s 311 `false` records and any other eligible boss’s `false`. Keep the Ura/local-inconclusive case, but gate it on “local parse is inconclusive or known stale” and persist the verified result. Do not re-query the same logs every launch.
3. **The every-launch full sweep without negative writes/completion markers.** This is the performance bug. Replace it with:
   - a **local one-time pass** for convergences, Vloxx LCM, stale CM false, Cerus/VL/story fixups — local files only, with a completion flag;
   - a **bounded network verification pass** for genuinely missing/unverifiable records, rate-limited, with `Some(false)`/verified results written and a per-repair retry marker.

**Recommendation:** do not delete the repair code wholesale. Split `repair_history_cm_flags` into a local one-time repair and a rate-limited network verification, and fix the Quick Play/LCM blanket rules. The targeted fixes are the reason old CM/LCM badges are correct; the broad re-query is the performance problem.

**Counting note:** the 1,509 `cm_verified IS NULL` figure is a data-quality count, not the number of records the repair re-queries. `cm_bad` only fires when `is_cm` is null or is `Some(false)` on a CM-eligible boss. In this data, 957 of the nulls are `is_cm = true` and are skipped; 557 are `is_cm = false` and CM-eligible, so at most ~557 CM re-checks. The broad Quick Play rule is the one that actually produces the 4,223-record sweep.

---

## 10. Better replacement now that EI is available (proposal, now partially implemented — see §11)

The current repair is pre-EI in its broad shape. EI changes the best solution, but it does not make the existing history automatically correct. A better design is a one-time, provenance-based mode backfill, not a startup network sweep.

### What EI can already do (tested with the bundled EI 3.33.1.0)

- Ura LCM log: EI output `fightName: "Godscream Ura LCM"`, `isCM: true`, `isLegendaryCM: true`. EI handles Ura LCM even though the local EVTC parser cannot.
- Convergence: EI parsed the Nexus of Eternity log and output `fightName: "Convergence: Nexus of Eternity"`, `isCM: false`, `isLegendaryCM: false`. (That particular log may legitimately be Normal Mode; the point is EI gives a deterministic answer and version.)
- Quick Play: EI parsed the Sorrow convergence and reported `isCM: true`, but `presentInstanceBuffs` was empty. EI has no dedicated Quick Play boolean in this output, so the local Quick Play buff scan is still needed for QP. Keep it; do not rely on EI alone for QP.

### Data facts that make the replacement practical

- 2,240 records have `ei_done != 1` (EI never ran at upload). 2,228 of them have an existing local `.zevtc`; 12 have a non-empty path but the file is missing. All 2,240 have a non-empty `file_path`.
- 2,245 records have `ei_done = 1`. Of those, CM null is 0, but LCM null is 605 and Quick Play null is 2,101. EI only writes `true` when it detects LCM/Quick Play; it does not write `false` for non-LCM/non-Quick-Play bosses. That is why nulls accumulate even when EI ran.
- So the repair should not re-query all 4,485 records. It should:
  1. run a one-time EI/local backfill for the 2,240 non-EI records (or a capability-based subset);
  2. default `false` for non-LCM-eligible bosses and non-Quick-Play bosses, with provenance;
  3. use the local Quick Play buff scan for QP-eligible logs;
  4. use EI for LCM-eligible/convergence cases where the local parser is inconclusive;
  5. use a cached/one-time remote result only for the 12 missing files or records with no local/EI source.

### Proposed code shape

Add per-flag provenance instead of one `cm_verified` boolean:

```
cm_source: 'ei' | 'evtc' | 'dps.report' | 'allowlist' | 'unknown'
lcm_source: 'ei' | 'evtc' | 'dps.report' | 'allowlist' | 'unknown'
qp_source:  'ei-buffs' | 'evtc-buffs' | 'allowlist' | 'dps.report' | 'unknown'
mode_checked_at: unix ms
```

(Optional: persist `ei_version`/`ei_log_id` too; `ei_version` exists on `UploadRecord` but is not in the history query/DB, so it cannot currently be audited.)

Then one resolver, used by both upload and backfill:

```
resolve_modes(record, local_evtc, ei_json):
  CM/LCM:
    if EI JSON available and encounter supported:
       use EI isCM/isLegendaryCM (EI authoritative)
    else if local EVTC available:
       use local parse
    else if cached dps.report EI JSON exists:
       use it, source dps.report/cached
    else:
       mark unknown; remote once only if user explicitly allows
  QP:
    if local buff scan says true -> true, source evtc-buffs
    else if EI presentInstanceBuffs has 77676/79492 -> true, source ei-buffs
    else if boss not in QP allowlist -> false, source allowlist
    else if QP-eligible and no buff evidence -> false only after local/EI check; otherwise unknown
  Never let dps.report overwrite EI or a valid local result.
```

Important: `false` is a valid answer for a non-LCM or non-Quick-Play boss. The current blanket `lcm_bad` on `Some(false)` treats a correct negative as “broken.” Source/eligibility, not null/false alone, should decide whether to re-check.

### Backfill workflow

1. **Dry run / manual action**, not silent startup. Show counts: EI backfill candidates, default-false counts, remote-only count.
2. **Local/EI pass first.** For `ei_done != 1` records with a local file, run EI in batched/parallel workers (the app already has `run_ei`/`enrich_record_from_ei`). Update per record, set source/timestamp, write in batches. Resume and cancel. Do not run all 2,228 blindly: observed runtimes were ~7 s for a 3 MB Ura log, ~38 s for a 29 MB Sorrow log, and ~55 s for a 44 MB Vloxx log; 2,228 logs could be many hours. Use the existing candidate logic (LCM-eligible/convergence/uncertain, QP-eligible with inconclusive local scan) so EI only runs where it adds information. The local parser handles most normal CM/Normal cases.
3. **Default false by eligibility.** For non-LCM-eligible bosses, set `is_lcm=false, source='allowlist'`; for non-QP-allowlisted bosses, set `is_quick_play=false, source='allowlist'`. This clears the bulk of the 605 LCM null and 4,229 QP null without any network.
4. **Remote only for exceptions.** The 12 missing local files (and any record with no local/EI/cached source) can use one cached dps.report/EI fetch, rate-limited, with source/timestamp. Never re-query them on every launch.
5. **Completion marker.** Store a backfill version/completion flag. Run once per EI/parser version; bump when EI or the resolver changes. Normal startup should do no network and no full-history scan.
6. **Keep separate repairs.** Cerus stacks, VL ranks, story classification, and group DPS are separate one-time fixups. Do not mix them into the mode backfill.

### What to delete/replace

- Delete the every-launch `repair_history_cm_flags` network sweep, or replace its body with the backfill above.
- Delete the blanket `quickplay_bad` and blanket `lcm_bad` rules; use eligibility/source.
- Replace `cm_local_override` with the resolver precedence (EI/local/dps.report), or keep it only as a local fallback rule inside the resolver.
- Keep the local EVTC parsers and the EI integration as the primary path; they are the fix.
- Keep targeted Vloxx/convergence/Ura logic only as capability/fallback tests until the resolver proves equivalent; then remove the special cases.

### Acceptance tests

- New upload with EI: EI flags win; dps.report cannot downgrade them.
- Old non-EI log with local file: EI backfill sets CM/LCM and source; no dps.report call.
- Old Ura LCM with local file: EI says LCM true; backfill fixes it.
- Non-LCM boss: default false, source allowlist; no EI/network.
- Non-Quick-Play boss: default false, source allowlist; no EI/network.
- Quick Play log: local buff scan or EI buffs sets true; Sorrow-style log with empty EI buffs still uses local scan.
- 12 missing files: one cached/remote attempt, source set, no repeat.
- After backfill: zero `unknown` candidates; second run makes zero network calls; repeated launches are quiet.
- Interrupt/resume: completed records stay completed; no duplicate updates; progress matches remaining count.

---

## 11. Implementation status (addendum, 2026-12-11)

The proposal in §10 is partially implemented on `performance-and-idle`. It is a backend step, not a finished UI feature.

### What is implemented

- **Safe local pass** (`src-tauri/src/uploader.rs`):
  - `ModeBackfillArgs`, `ModeBackfillResult`, `ModeBackfillProgress`, `backfill_mode_history`, `cancel_mode_backfill`, `get_mode_backfill_status`.
  - `apply_mode_defaults` re-reads each EVTC and fills missing CM/LCM/Quick Play values.
  - It writes `false` with `allowlist` provenance for bosses outside the CM/LCM/QP eligibility tables. Convergences are never LCM.
  - It corrects a stale CM `false` only when the local parser says CM and the boss is CM-eligible; it does not downgrade a valid `true` without evidence.
  - It does **not** call dps.report. The old broad network sweep is not invoked.

- **Opt-in EI pass**:
  - Uses cached local EI when available; otherwise runs EI on a blocking thread and marks the record `ei_done`.
  - Writes EI values with `ei`/`ei-buffs` provenance, local values with `evtc`, and eligibility defaults with `allowlist`.
  - Runs only for LCM-eligible/convergence records that are not already LCM, or records with missing CM on an eligible boss.
  - Accepts a bounded `limit`; supports cancel and dry-run. The command is registered in `lib.rs`.
  - Does not use the old `repair_history_cm_flags_legacy_network` path; that function is dead code and uncalled.

- **Startup wiring**:
  - `repair_history_cm_flags` now delegates to the safe local-only pass. The startup comment in `lib.rs` no longer claims dps.report is the source of truth.

- **Build fix**:
  - `db.rs` had an unclosed `slot_roles` SQL string and an extra closing `)`. The string now closes correctly and `execute_batch` handles its error. `cargo check` passes.

- **Read mapping fix**:
  - `config.rs` now flattens the nullable `cm_source`/`lcm_source`/`qp_source` rows correctly instead of producing `Option<Option<String>>`.

### Verification

- `cargo check` — clean, no warnings.
- `npm run check` — 0 errors, 0 warnings.
- `npm run build` — succeeds.
- `cargo check` was the real build gate for the Rust changes; the app was not launched against the real history database for this step.

### What is not done

- No UI yet for the safe backfill or the opt-in EI pass: no button, dry-run count, progress, or cancel in the interface.
- No real-history dry run/apply test. The safe pass should be run against a copy first, then the real DB.
- No batch/resume worker for a large EI run; the command supports a limit and cancel, but the UI would need to drive repeated batches.
- The dead old network implementation is still present for reference; it should be deleted in a follow-up cleanup after the resolver is proven.
- Committed locally on `performance-and-idle`; not pushed to GitHub.
- Line references in §1–§10 are from the original `3ae13cf` file. The new backfill was inserted before the old repair, so those line numbers shifted.

### Recommended next step

1. Add a UI panel with: dry-run safe pass, apply safe pass, opt-in EI batch (e.g. 25 records per click), progress, cancel, and a completion/remaining count.
2. Run the safe pass on a copy of `history.db` and inspect counts by boss/flag/source before touching the real database.
3. Back up the real DB and config; apply the safe pass; verify CM/LCM/QP badges and that a second launch is quiet.
4. Then run bounded EI batches only for Ura/convergence records that remain unresolved.
5. Add a regression test that a non-Quick-Play boss gets `is_quick_play=false` without a network call, and that a second safe run makes no changes.

## Appendix — useful queries / commands

History counts:

```sql
SELECT COUNT(*) FROM history;

SELECT COUNT(*) FROM history
WHERE is_quick_play IS NULL AND url IS NOT NULL AND trim(url) <> '';

SELECT COUNT(*) FROM history
WHERE cm_verified IS NULL AND url IS NOT NULL AND trim(url) <> '';

SELECT COUNT(*) FROM history
WHERE is_lcm IS NULL AND url IS NOT NULL AND trim(url) <> '';

SELECT COUNT(*) FROM history
WHERE success = 0 AND boss_hp_left IS NOT NULL AND boss_hp_left <= 1
  AND url IS NOT NULL AND trim(url) <> '';
```

Quick Play allowlist split:

- 4,223 null Quick Play with URL
- 690 inside `QUICK_PLAY_BOSS_NAMES`
- 3,533 outside the allowlist

Process sample:

```powershell
Get-Process -Id 19888 |
  Select-Object Id,ProcessName,WorkingSet64,PrivateMemorySize64,HandleCount,CPU |
  Format-List

Get-NetTCPConnection -OwningProcess 19888 |
  Select-Object State,LocalPort,RemoteAddress,RemotePort |
  Format-Table -AutoSize
```

The sampler script was moved to `$TMPDIR/perf-idle-samples.ps1`; the CSV/log files are in the same scratch directory. They are not part of the app and were not committed.
