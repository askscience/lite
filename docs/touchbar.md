# The Touch Bar

On a MacBook Pro with a Touch Bar [lite-touchbar](../apps/touchbar) makes the strip over
the keys a part of Lite, drawn with lite-ui in the user's theme and accent.

| From the left | What it does |
|---|---|
| the assistant's dots | as in the dock: tap opens the chat, double tap listens once, a long press listens |
| the dock's apps | a tap opens one, comes back to it or goes to its next window |
| the controls of the app in use | what plays first (play and record in Studio), then its views, then its actions |
| what plays | a tap opens its buttons and its time, the one at its end pauses |
| light and sound | a tap opens a slider; pressing and sliding in one go sets it at once |
| battery and clock | a tap opens the calendar |

A row that is too long is pushed with the finger. While Fn is held the bar shows F1 to F12.
There is no Esc: these keyboards from late 2019 on have the key.

## Where it comes from

Nothing is written for the bar in any app: the controls are the app's own menus, which
lite-ui already sends to the top bar (`app-menu watch`, [messages.md](messages.md#window-menus)).
`controls.rs` chooses at most twelve with an icon: Playback, up to six views, then actions
that are one level deep; what cannot be done now is left out, but Undo and Redo keep their place.

Nothing is polled but the clock, once a minute.

## Light and lock

The panel is an OLED: its ground is black, pixels that are off. It dims after one minute with nobody at
the computer and goes off after four; a touch on a dark bar only lights it. Over a locked session it shows
sound, light and clock, never the names of apps or songs.

## The panel and the keys

The bar belongs to the user and draws straight on the panel (`lite_ui::panel`: DRM, one buffer, only
the changed area is sent). It needs the `video` group for the panel, its touches and its light.

The keyboard is another matter: who can read it can read every password. So `lite-touchbar --keys`, a
small service of the system, reads the Fn key alone and says only whether it is held, and presses only F1 to
F12, over `/run/lite-touchbar/keys`.

It also passes the panel on: [tiny-dfr](https://github.com/AsahiLinux/tiny-dfr) shows its F keys on the
login screen and whenever no bar of Lite's is there; when one comes, tiny-dfr is stopped.

## The package

`lite-touchbar` is not part of `lite-desktop`: `lite-t2` brings it, and on a system without that package it
is in Lite Store. Its udev rule gives the bar's touches to `video` and starts `lite-touchbar-keys.service`
when the panel appears, so on any other computer nothing runs. The service has no network, no files and no
privileges: the keyboards, one keyboard of its own and its socket. Without systemd the bar works, but Fn
does not reach it.

## Trying it without a Mac

`lite-touchbar --window` is a strip at the bottom of the screen with the pointer as the finger;
`lite-touchbar shots FOLDER` draws its rows with made-up content. Neither needs the panel, and
neither tries it: the panel, its touches and the service need the real machine.
