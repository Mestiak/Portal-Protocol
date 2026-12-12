# Portal Protocol 0.8.9 — Patch Notes

## ✨ New Encounter — Freezie

The Wintersday strike now has a personalized Freezie photo/icon, a Wintersday
category, the Secret Lair of the Snowmen header, and the boss name Freezie.

## 🧾 Log Formatter

- **Composer modal** — format selected logs for Discord in a composer instead
  of the old side panel. Remove or restore individual logs, set a custom
  header, and choose what to include: results, convergence time, boss time,
  dates, specs or the best pull. Preview the output in rendered or code view,
  and it reports omitted logs. Content over Discord's 2000-character limit can
  be split or downloaded as a .txt file.
- **History toolbar** — the History toolbar stays visible while scrolling and
  now includes a Log Formatter button, so you can format the logs in the tab
  without leaving it.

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

- **Old Lion's Court CM Logs** — CM logs for Old Lion's Court were being shown
  as Normal Mode. The parser now recognizes all three color variants in both
  modes, so those logs show the correct mode and CM badges.
- **Skipped logs say why** — when a log is skipped because it is already in
  your history, the queue row now says so under the file name, and the message
  explains it instead of looking like a generic queue update.
- **No stale content when switching tabs** — switching between Uploads,
  Analytics, History and the other tabs no longer leaves the previous view on
  screen for a moment, such as content appearing at the bottom before the new
  view settles. The views now transition in the same space.
- **Best Pull Line** — the Best Pull line now handles fights without HP and
  uses consistent wording, so it does not show a misleading number or
  disappear on supported logs.
- **Preview Position** — toggling Log Formatter options no longer displaces
  the preview to the bottom; it stays in place while the formatted output
  updates.
- **Accessibility & Copy Status** — screen-reader labels on the formatter
  controls are clearer, and the copy/split status announces when output is
  too long for one message or when a split is active.

## 💬 Feedback & Requests

Something look wrong, or is there a mechanic you'd like added? DM me on Discord —
**Mestiak**. Bug reports and requests are both welcome.