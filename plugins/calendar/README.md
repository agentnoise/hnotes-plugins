# Calendar plugin for hnotes

Shows a day's events from calendar subscription links (iCal/ICS addresses) inside your notes, especially daily notes. It works with Google Calendar, iCloud, Nextcloud, Outlook and any other calendar that publishes an `.ics` link. It is read-only: nothing is ever sent back to your calendars.

## Using it

**Code block.** Add a `calendar` code block:

````
```calendar
```
````

- Empty block: shows the events for the date in the note's file name (`2026-12-19.md`, `Journal/2026/12/2026-12-19.md`, `Daily 2026-12-19.md`). If the file name has no date, it shows today's events.
- `2026-12-24`: that day.
- `today`, `tomorrow`, `yesterday`: counted from today, not from the note's date.

All-day events come first, then timed events in order, each with its start–end time, title, location and calendar name, coloured by calendar. An event that crosses midnight shows on both days, and an end on another day shows its date (`21:00–Dec 20 02:00`). If a calendar can't be loaded, the block says which one and why, and still shows the others.

**Slash command.** Type `/` and choose **Insert today's events**. It inserts the same day's events (using the note's date the same way) as a Markdown list:

```
- All day Holiday (Home)
- 09:00–10:00 Standup (Work)
- 13:00–14:00 Lunch with Sam, Cafe Rio (Personal)
```

The command palette has the same command: **Calendar: Insert today's events**.

## Getting your calendar's link

The link is a secret: anyone who has it can read that calendar. hnotes keeps it encrypted on the server, out of the workspace and git.

- **Google Calendar.** On the web, go to Settings → *Settings for my calendars* → pick the calendar → *Integrate calendar* → copy **Secret address in iCal format** (ends in `basic.ics`). The *public address* works only if the calendar is public.
- **iCloud.** In the Calendar app (or icloud.com/calendar), click the share icon beside the calendar, tick **Public Calendar** and copy the link. It starts with `webcal://`; paste it as it is.
- **Nextcloud.** In Calendar, open the calendar's menu (⋯) → *Share* → **Share link** → copy the subscription link (*Copy subscription link*). Or use the private address `https://your.cloud/remote.php/dav/calendars/USER/CALENDAR?export` (that one needs a login, which this plugin doesn't send).
- **Outlook / Microsoft 365.** On outlook.com or Outlook on the web: Settings → Calendar → *Shared calendars* → **Publish a calendar**, choose the calendar and *Can view all details*, then copy the **ICS** link.
- **Others.** Anything that offers "subscribe", "iCal", "ICS" or "webcal" works.

## Settings

| Setting | Meaning |
|---|---|
| **Calendars** | A list. Each has a **Name** (shown beside its events), a **Subscription link** (secret) and an optional **Colour** (`#3b82f6`, `tomato`, `rgb(…)`; anything else falls back to a built-in colour). |
| **Time zone** | An IANA name like `America/Chicago` or `Europe/Berlin` (default `UTC`). Times are shown in it, the day runs midnight to midnight in it, and events without a time zone are read in it. An unknown name falls back to UTC with a warning. |
| **Time format** | `24h` (`14:30`) or `12h` (`2:30 PM`). |
| **Reuse a download for (minutes)** | `refresh_minutes`, default 15. The block is redrawn often, so each calendar is downloaded at most this often; `0` downloads every time. If a refresh fails, the last copy is shown with a note that it may be out of date. |

## Permissions

- `http_fetch`: to download your calendars from the internet (public addresses only; it cannot reach your local network).
- `plugin_storage`: to keep the last download of each calendar in the plugin's own data folder (`.hnotes/plugins/calendar/`, not in git), named by a hash of the link.

It does not read or write your notes: the open note's name comes with each request.

## What it understands

- Folded lines, escaped text (`\,` `\;` `\n`), junk lines; VTODO, VJOURNAL and alarms are ignored.
- Times in UTC, with `TZID` (IANA names, prefixed names like `/mozilla.org/…/Europe/Paris`, the zone definitions Outlook embeds in the file, and common Windows names), floating times (read in your time zone) and all-day dates (end date exclusive; multi-day events show on every day they cover). A missing end uses `DURATION`, else zero length (one day for all-day events). Times that fall in a daylight-saving gap move forward; repeated times take the first.
- Recurring events: `FREQ=DAILY/WEEKLY/MONTHLY/YEARLY` with `INTERVAL`, `COUNT`, `UNTIL`, `BYDAY` (including `2MO`, `-1FR`), `BYMONTHDAY` (including negative), `BYMONTH`, `BYSETPOS` and `WKST`, plus `RDATE` and `EXDATE`. A repeating event keeps its local time across daylight-saving changes.
- Changed or cancelled occurrences (`RECURRENCE-ID`) replace the generated one; `STATUS:CANCELLED` events are hidden.
- Not supported: `FREQ=HOURLY/MINUTELY/SECONDLY` (only the first occurrence is shown), `BYYEARDAY`, `BYWEEKNO`, `BYHOUR` and similar, and `RANGE=THISANDFUTURE`.

## Building

Run these from the repository's top folder. You need Python 3.11+ and Rust (rustup installs the pinned toolchain on first use).

```sh
(cd plugins/calendar/server && cargo test)   # unit tests
python3 tools/registry.py build plugins/calendar --out dist
```

Install the zip from `dist/` in Settings → Plugins → Install plugin, click **Enable**, and add your calendars.

## How it gets the time

A WASM plugin has no clock of its own: hnotes 0.56 and later send the time with every call, and the plugin uses that. On an older hnotes it reads the time from the `Date` header of its calendar downloads instead (sending one small `HEAD` request when every calendar has a fresh copy), and if no calendar can be reached, "today" falls back to the date of the last download, with a note saying so. A block with a date in it, or in a daily note, doesn't need today's date at all.
