# Portal Protocol 0.9.1 — Patch Notes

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

## 📤 Export/import includes more than settings

Export now includes Folders/Subfolders, the Upload Feed (including missing entries), deleted-path suppression, and min-fight skip reasons with their durations/limits — not just app settings. Import replaces those stores with the exported snapshot and creates a backup first.

Use export/import when moving to a new PC or restoring a known state. It is a restore of that export, not a merge with current data.

## ⚡ Snappier History edits and settings saves

Favorite toggles, notes, status changes, ranks, and single-log updates now write only the affected row(s) instead of rewriting the entire History table. Settings saves no longer rewrite the folder list or embed large folder arrays. This is mainly behind the scenes: History edits and settings changes should feel faster and less likely to touch unrelated data.

VL rank sync still updates History and any Folder copies, so folder-only logs can still carry ranks.

## 🐞 Fixes

- Multi-phase logs now use the final combat-end time instead of an earlier phase end, so a long log is no longer reported as a short one.
- Min-fight checks use the full log parse, so valid logs are less likely to be skipped as too short. Short logs are recorded with the measured duration and limit.
- The Uploads Feed now shows a clear “Missing from History” panel for entries without a record.
- Filter changes now apply reliably after the shared filter object is updated.
- The upload queue shows the actual skip reason (for example, “Min fight: 7.0s (limit 10s)”) instead of only “Skipped.”

## 💬 Feedback & Requests

Something look wrong, or is there a mechanic you'd like added? DM me on Discord — **Mestiak**. Bug reports and requests are both welcome.