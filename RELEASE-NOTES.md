# Portal Protocol 0.8.9 — Patch Notes

## 🧭 History Filtering

The History tab can now filter your logs without reading all of them, and the
results update as you change the filters.

- **Result** — all logs, only successful ones, or only failed ones.
- **Encounter type** — raids, strikes, fractals and convergences, separately.
- **Mode** — Normal, CM, LCM and Quick Play, each on its own.
- **Boss**, **rank** and **profession** — narrow the list to one boss, one Void
  Lounge rank or one profession/elite spec.
- **Date** — any date, today, the last 7 or 30 days, this month, or a custom
  range, including a time of day.
- **Has notes** and **Favorites** — show only annotated or starred logs.
- **Search** — a boss name, a player name or an account, matched anywhere in
  the log.

The **Filters** button shows how many filters are active, and **Clear All
Filters** puts everything back. The counter now tells you how much of your
history a filter covers, for example "Showing 2280 of 4493", instead of just
the number of rows on the current page.

The History tab now asks the database for the 25 logs on the current page and
runs the filter there, so opening History or changing a filter no longer waits
for your whole history to be read first. The first time you open History after
updating, the app may spend a few seconds preparing the new columns it needs
to filter by boss and encounter type; after that it is instant.

## 🐞 Bug Fixes

- **Skipped logs say why** — when a log is skipped because it is already in
  your history, the queue row now says so under the file name, and the message
  explains it instead of looking like a generic queue update.
- **No stale content when switching tabs** — switching between Uploads,
  Analytics, History and the other tabs no longer leaves the previous view on
  screen for a moment, such as content appearing at the bottom before the new
  view settles. The views now transition in the same space.

## 💬 Feedback & Requests

Something look wrong, or is there a mechanic you'd like added? DM me on Discord —
**Mestiak**. Bug reports and requests are both welcome.
