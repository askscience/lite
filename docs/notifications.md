# Notifications (lite-notifications)

`lite-notifications` is the session's notification daemon. It shows banners
at the top right, keeps a history that the bell in the bar opens, and runs the
periodic checks that produce notifications: Store updates and Contacts
birthdays. It follows LiteAura's `notifications.js` and
`notificationCenter.js` for the look and the behavior.

| Part | Where |
|---|---|
| the daemon, banners, the center, the checks | `apps/notifications` (`lite-notifications`) |
| the banner card and the history row (drawing and layout) | lite-ui `notification` (`ui/src/notification.rs`) |
| the bell | `apps/bar` (`Button::Bell`) |
| the update check | `lite-store --check-updates` (`apps/store/src/check.rs`) |
| the birthday check | `lite-contacts --check-birthdays` (`apps/contacts/src/announce.rs`) |
| new mail | `apps/mail/src/notify.rs` (sends from the running Mail) |

It starts with the session (`lite-notifications` at the end of the shell start
command in `session/sway-config`, see [session.md](session.md)). It needs a
session bus (`DBUS_SESSION_BUS_ADDRESS`); without one, Lite's own apps can
still post through its socket.

## Banners

- A banner is a glass card 400 px wide: the app's icon and name, the time,
  the title, up to four lines of body, the action buttons and a close button.
  Critical ones have the accent edge.
- They go after 4 s (low urgency), 7 s (normal) or the time the sender asked;
  critical ones stay until closed. The pointer over the stack holds them, and
  they wait 2 s more after it leaves.
- At most three show at once, newest on top; the others wait their turn.
- A click on the card opens what it is about (below) and closes it; an action
  button runs that action.
- The banners live on one layer surface (overlay layer, anchored top right,
  no exclusive zone) that exists only while a banner shows. On SwayFX it is
  blurred (`layer_effects "lite-notifications"` in `session/sway-swayfx.conf`).

## The center

The bell in the bar (left of the power button) opens it under the bell, in the look of
the bar's other menus and in the tone of the window in use: how many are new (or how many
there are), Do not disturb and Clear all, and the history grouped as Today and Earlier
(dates as "Yesterday" or "Monday December 21", in the user's language and its order). The
bell shows a dot while something is unread, and the bell-off icon while Do not disturb is
on.

- Opening the center marks everything read (the rows that were new keep
  their dot while it stays open).
- A click on a row opens what it is about; the cross on hover removes it.
- The wheel scrolls a history longer than the screen; the count stays in place.
- It closes like the other panels: a click outside, Escape, or another panel
  opening (`lite_core::bus::PANELS`).

**Do not disturb** stops the banners; everything is still recorded and the
bell still counts. Critical notifications still show.

The history keeps the last 100 notifications, with the Do not disturb switch,
in `$XDG_DATA_HOME/lite/lite-notifications/history.json` (written when it
changes). Notifications from bus clients are kept but their actions are not
offered after a restart: the client that would answer is gone.

## Two ways in

### Any program: org.freedesktop.Notifications

The daemon owns `org.freedesktop.Notifications` on the session bus
(specification 1.2): `Notify`, `CloseNotification`, `GetCapabilities`
(`actions`, `body`, `persistence`) and `GetServerInformation` (`Lite`), with
the `NotificationClosed` and `ActionInvoked` signals. So `notify-send`,
Firefox, Thunderbird and every GTK or Qt app work as they are.

- `replaces_id` replaces a shown or recorded notification.
- Hints read: `urgency`, `desktop-entry` (the app, for its icon and name) and
  `transient` (shown, not recorded). `app_icon` may be a file path.
- Body markup (`<b>`, `<i>`, `<a>` and so on) is dropped and entities read:
  Lite draws plain text.
- The `default` action is what a click on the card does.

When another daemon already owns the name (mako, dunst, a desktop's own),
lite-notifications leaves it and serves only Lite's apps.

### From Lite apps

Lite's apps send one datagram on the daemon's socket
([messages.md](messages.md)), with `lite_core::bus::send`:

```
notify {"app":"lite-store","icon":"ui/download","title":"2 updates available",
        "body":"inkscape, gimp","open":"updates","key":"updates",
        "actions":[{"label":"Update","cmd":"updates"}]}
withdraw lite-store updates
update {json}     # new words for the notification with that app and key, not shown again
```

| Field | Meaning |
|---|---|
| `app` | the app's id (`lite-store`); its desktop entry gives the name and icon |
| `app_name` | the name shown, when it is not the app's |
| `icon` | a lite-ui icon name (`ui/gift`), else the app's icon |
| `title`, `body` | the text, already translated by the sender |
| `urgency` | `low`, `normal` (default) or `critical` |
| `timeout` | milliseconds, instead of the urgency's |
| `open` | the message sent to the app when the card or the row is clicked |
| `actions` | buttons: `label` and the `cmd` sent to the app |
| `key` | a notification with the same `app` and `key` replaces the older one; `withdraw` removes it |
| `history` | `false`: shown, not recorded |

Opening sends the message with `lite_core::bus::send_or_start`, so an app
that is not running starts as `<app> <cmd>`; only `lite-*` apps are started
this way.

From a shell: `lite-notifications post TITLE [BODY]`.

## Periodic checks

The daemon runs small checks as separate programs, so it holds no package or
contacts code itself:

| Check | Command | First run | Then | Skipped |
|---|---|---|---|---|
| `updates` | `lite-store --check-updates` | 3 minutes after login | every 6 hours | while the battery saver is on (tried again in an hour) |
| `birthdays` | `lite-contacts --check-birthdays` | 1 minute after login | every hour | |

A check whose program is not installed is skipped. `lite-notifications check
<name>` runs one now. The battery saver is `lite_sys::power::saving()`: low
battery, a low-power platform profile, or power-profiles-daemon's
`power-saver`.

- **Updates** ([store.md](store.md#update-notifications)): reads the update
  list the package service already has (nothing is downloaded), and posts
  "N updates available" with the first names and an Update action that opens
  Store's Updates tab, only when the list changed since the last one
  announced. When nothing is left to update it withdraws it. While that notification is up, the daemon looks
  every 30 seconds whether the package database changed (an installation from a
  terminal) and, once it has settled, runs the update check again.
- **Birthdays**: from 8:00, each birthday of the day once a year
  ("Birthday today: Ann turns 40"); a click opens the contact.
- **Mail** posts from the running Mail when new messages arrive.

| Variable | Effect |
|---|---|
| `LITE_NOTIFY_CHECKS=off` | no periodic checks (tests) |
| `LITE_NOTIFY_CHECK_DELAY` | seconds before the first run of every check |

## Performance

Idle the daemon sleeps in its poll loop with no timer and no surface: the
banners' surface exists only while one shows and the center's only once
opened. Timers run only while a banner shows. The bar's dot is one message
when the count changes. About 22 MB RSS in a debug build on the Mac.

## Tests

`cargo test -p lite-notifications` covers the JSON and bus mapping, markup,
ids, replacing by key and the history; lite-ui's `notification` module tests
the card layout. Visual checks run in a headless sway with a private session
bus (`dbus-daemon --session --print-address`), `LITE_NOTIFY_CHECKS=off`,
`notify-send` for bus clients, and the store mock
(`lite-store-mock packagekit`) for the update check.
