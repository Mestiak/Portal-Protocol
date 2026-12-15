# Portal Protocol 0.9.0 — Patch Notes

## 🧭 Boon Uptime — Provider Icons

The Boon Uptime tab (open any log card and press the **Stats** button) now shows a Quickness or Alacrity icon next to players who generate that boon. Icons are based on outgoing boon generation (20% or more), so players who only consume boons show nothing, and the icons follow the selected phase (Full Fight or any phase). Players who generate both boons show both icons. There is no healer distinction: every provider gets the regular Quickness or Alacrity icon.

## 📥 Missing Logs

If a log never made it into your History — the watcher missed it, the app was closed, or a file was still sitting in the log folder — open the Uploads tab and press **Scan Missing Logs**. It scans the configured log folder for `.evtc`/`.zevtc` files that are not in History and not already queued or uploading.

The scan skips empty or unreadable files and files that are still being written or have future timestamps. You can exclude convergences and choose whether to check **Min fight** on upload. Press **Start missing** to upload them in order as a sequential batch. The batch supports pause/resume and shows each log's status.

If dps.report is unavailable, missing-log uploads can be parked **On Hold** instead of being marked failed or lost. The logs stay in the batch so you can see what happened and recover them when the service is back.

## 💬 Feedback & Requests

Something look wrong, or is there a mechanic you'd like added? DM me on Discord — **Mestiak**. Bug reports and requests are both welcome.