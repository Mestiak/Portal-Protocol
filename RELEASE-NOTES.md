# Portal Protocol 0.9.1 — Patch Notes

## 👥 Who this update is for

- **Already on 0.9.0:** the Missing Logs scanner, sequential batch uploads, and Min fight skips are already in your app. The new thing in 0.9.1 is the option to **delete** short logs instead of skipping them, plus the **Delete N now** button.
- **Updating from 0.8.9 to 0.9.1:** the Missing Logs scanner/batch, Min fight skips, and the delete option are all new in 0.9.1. You'll also get the one-time data organization, independent Upload Feed cards, clearer delete actions, broader export/import, and faster History/settings saves.
- **Either way:** the first launch migrates your existing folders, Upload Feed order, deleted-path list, and min-fight skips into the new storage once. Your existing logs, folders, and feed should be unchanged. Old JSON files are left in place as a rollback copy; if anything looks missing or duplicated, restore that backup or contact me before deleting anything.

Deleting is opt-in. Opening the app, scanning, or starting a missing-log batch with the delete option unchecked does not delete anything.

## ⚙️ Settings and config recovery

If `config.json` is missing, incomplete, or unreadable, the app now repairs it instead of silently falling back to defaults:

- It backs up the unreadable file before replacing it.
- It fills only settings that are missing, from the newest backup that has them. Values already in `config.json` always win.
- It does not copy folders or squad plans from old JSON files. Those live in the app database, and old copies can be stale.
- If there is no readable config and no usable backup, it uses defaults in memory and leaves the bad file in place rather than overwriting it.

This fixes the confusing case where the logs folder was set correctly in `config.json` but Settings showed the default/OneDrive path because the config had failed to load.

## 🎨 Manage Logs: Category browser and clearer feedback

The Manage Logs window now has two tabs:

- **Category** is a read-only browser of your History and saved folders, grouped by encounter. It starts collapsed, shows log counts, and does not change anything.
- **Missed Logs** keeps the scan, batch, pause/resume, and min-fight delete behavior.

Refresh and Rescan now say what they are doing and confirm when they finish. The buttons show a busy state, and a status line reads `Refreshing…` / `Scanning…`, then `Refreshed` / `Scanned` (or `Scan failed`). Opening and closing the window now slides the card into place; reduced-motion users get no movement.

## 🗄️ One-time data organization

After installing 0.9.1, open the app once and let it finish its first-launch setup. It may take a little longer than usual on this first open while it copies your existing folders, Upload Feed order, deleted-path list, and min-fight skips into the new storage. This happens once; later launches are normal.

Your existing logs, folders, and feed should be unchanged. The old JSON files are left in place as a rollback copy. If anything looks missing or duplicated after the first open, restore that backup or contact me before deleting anything.

## 📥 The Upload Feed now keeps its own cards

The Feed stores its own snapshot of each card, so it no longer depends on History to display a log. If a log is removed from History, the Feed card can still show what was there. If a Feed entry has no matching record, it now shows an explicit “Missing from History” row instead of disappearing.

Feed entries are also no longer filtered out just because a log is in a Folder or missing from History. “Remove from Feed” is now a Feed-only action.

## 🗑️ Clearer delete actions

- **Remove from Feed** removes the Feed entry and stops the watcher from re-adding it; History and Folders are untouched.
- **Delete from History** removes the History row; it does not delete the file or the Feed/Folder entries.
- **Delete log and file** removes the History row and the `.evtc`/`.zevtc` file; Feed/Folder entries remain.

This makes it clear which list you are removing from. If you want a log gone everywhere, remove/delete each place you want it gone.

## 🗑️ Delete short logs instead of skipping them (new in 0.9.1)

In the **Manage Logs** window's **Missed Logs** tab, when **Check min-fight on upload** is on, there is a new checkbox: **Delete short logs instead of skipping**.

When it is on:

- Press **Start missing**. Logs longer than your Min fight limit upload normally. Logs under the limit are deleted from the log folder and show as deleted in the batch.
- You can use **Delete N now** to delete the currently hidden short logs immediately, without starting an upload. This is the same action, just immediate.

How the check works:

- Short logs are measured with the full log parse, not a quick guess. A log is deleted only when its measured fight time is below your Min fight limit.
- If a file cannot be parsed, is not a regular `.evtc`/`.zevtc` file, is referenced by History, Feed, or a Folder/Session, or is outside the configured log folder, it is left in place.
- Deletion is permanent. There is no trash or undo. Skip-only mode is still available if you want to keep the file.

Important:

- Manual uploads (drag/drop, file picker, re-upload) are exempt. This option never deletes a log you explicitly upload.
- If **Min fight** is set to 0, the delete option is disabled. Set it in Settings to use it.
- If you downloaded 0.9.0, this is new in 0.9.1. If you are updating from 0.8.9 to 0.9.1, the Missing Logs scanner/batch, Min fight skips, and this delete option are all new. Updating does not turn deletion on by default; you must choose it.

## 📤 Export/import includes more than settings

Export now includes Folders/Subfolders, the Upload Feed (including missing entries), deleted-path suppression, and min-fight skip reasons with their durations/limits — not just app settings. Import replaces those stores with the exported snapshot and creates a backup first.

Use export/import when moving to a new PC or restoring a known state. It is a restore of that export, not a merge with current data.

## ⚡ Snappier History edits and settings saves

Favorite toggles, notes, status changes, ranks, and single-log updates now write only the affected row(s) instead of rewriting the entire History table. Settings saves no longer rewrite the folder list or embed large folder arrays. This is mainly behind the scenes: History edits and settings changes should feel faster and less likely to touch unrelated data.

VL rank sync still updates History and any Folder copies, so folder-only logs can still carry ranks.

## 🐞 Fixes

- Multi-phase duration (`e.max(e)` → `e.max(t)`): A bug in the full-scan duration calculation used the current end value instead of the latest one. A 91-second log could be measured as about 10 seconds, so valid long logs could be skipped by Min fight. The app now uses the final combat-end marker and seeks to the start of the file before the full scan. The regression test covers a 91-second first end marker followed by a 100-second later marker. New uploads and missed-log scans use the fixed calculation.
- Min-fight checks use the full log parse, so valid logs are less likely to be skipped as too short. Short logs are recorded with the measured duration and limit.
- **Delete Unparseable Failed Logs now includes unreadable files.** The History cleanup button also handles logs that failed with “Could not read file (locked or empty)” because they were locked, empty, or permission denied. If the file is still locked when you delete it, the app keeps the History entry and reports the cleanup error instead of claiming the file is gone.
- The Uploads Feed now shows a clear “Missing from History” panel for entries without a record.
- Filter changes now apply reliably after the shared filter object is updated.
- The upload queue shows the actual skip reason (for example, “Min fight: 7.0s (limit 10s)”) instead of only “Skipped.”

If a log was skipped because of the duration fix, it should still be in your log folder. Open the Uploads tab, press **Manage Logs → Missed Logs**, then **Start missing**, and upload it. If your Min fight check is on and the log is genuinely below the limit, it will be skipped or deleted according to the option you choose.

## 💬 Feedback & Requests

Something look wrong, or is there a mechanic you'd like added? DM me on Discord — **Mestiak**. Bug reports and requests are both welcome.