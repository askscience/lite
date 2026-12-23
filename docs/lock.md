# The lock screen

`lite-lock` locks the session behind the user's password: the time and date over
the blurred wallpaper, the password field, the keyboard layout when there are
several, Caps Lock and the battery, on every screen. It also watches for idleness
and sleep, and turns the screens off.

## When it locks

| | |
|---|---|
| `Super+L`, Lock in the power menu, `lite-lock` in a terminal | at once |
| nobody at the keyboard or mouse | after 5 minutes (Settings, Display, Lock screen) |
| before sleep | always, unless switched off there; the machine waits for the lock |
| `loginctl lock-session` | at once |

The screens turn off after 10 minutes without input (a setting too), and one
minute after a lock; a key or the mouse brings them back. A film or a
presentation holds both off: Lite's apps through `idle-inhibit`
([lite-ui.md](lite-ui.md#the-app-runtime), `App::keeps_awake`), other programs
through the same protocol or `org.freedesktop.ScreenSaver` on the session bus,
which lite-lock answers when nobody else does.

## How it stays locked

- The compositor does the locking (`ext-session-lock-v1`). From the moment it says
  `locked` it shows and gives input to lite-lock only, and keeps doing so when
  lite-lock dies: sway then paints a plain red screen. Nothing that goes wrong in
  lite-lock opens the session.
- `lite-lock` runs a keeper (`--supervise`) and that the screen (`--screen`). A
  screen that dies is replaced within a second and takes the abandoned lock over.
  From the third crash the new one leaves out the theme, the wallpaper, the music
  and the notifications (`--plain`); from the sixth swaylock is tried where it is
  installed.
- One call ends the lock (`Cx::unlock_session`), after the password check said yes.
  A message to lite-lock's socket, a D-Bus call and `loginctl unlock-session`
  cannot: any program of the user may send those.
- Outputs plugged in, turned on or resized while locked get their own lock surface
  before the compositor shows anything on them.
- After the third wrong password there is a wait: 2, 4, 8, 16, then 30 seconds. A
  password typed during the wait is not looked at.
- Before it locks lite-lock makes sure that a password can be checked, and refuses with
  a notification and the reason when not: a lock nobody can open is no protection. It
  asks `unix_chkpwd` for the account's expiry, which takes the same shadow entry as a
  password; where that does not work it looks whether `su` could do it (BusyBox's, or for
  an account of a directory PAM's, whose files and modules have to be there); there has
  to be a font to draw with; and `passwd -S` says when the account has
  no password that could open it (BusyBox has no such thing). None of this is a login
  attempt: nothing is counted and nothing waits.
- What shows of the session is what the user allows: the music's title and buttons,
  and how many notifications wait. Never their text.

## How the password is checked

PAM's modules are shared libraries of one C library. Lite's programs are static, one
build for every distribution, and a static program cannot load them. Three ways were
weighed:

| | |
|---|---|
| link lite-lock with PAM, per distribution | three builds of the one program that must never break, against each distribution's PAM |
| polkit's helper, as lite-polkit-agent | it only answers for a request polkit itself opened, and polkit need not be there |
| the system's own set-id programs, **chosen** | every distribution has them, they are what PAM itself or `su` use, and one static build asks them |

So lite-lock runs a child with the password on its standard input:

1. **`unix_chkpwd`**, the helper of PAM's `pam_unix` (Debian: `libpam-modules-bin`,
   Fedora: `pam`, Alpine: `linux-pam`). It may read the shadow file, and tells a user
   whether that user's own password is right and nothing more. swaylock's own check
   ends in the same program.
2. **`su <user> -c true`** when the account is not in the local files (LDAP, SSSD,
   systemd-homed): it goes through the distribution's whole PAM stack. BusyBox's `su`
   also stands in where `unix_chkpwd` is missing; PAM's cannot, for its `pam_unix`
   runs that same helper, so without it lite-lock does not lock a local account.

Only a program installed with its set-id bit is used. The password is never on a
command line, in the environment, in a log or on disk; its memory is overwritten
after the check, and the lock screen's process cannot be traced or dumped
(`PR_SET_DUMPABLE`). `lite-lock --check` reads a password on its standard input and
says whether this machine can check it (0 right, 1 wrong, 2 no way to tell).

A build with debug assertions or the `test-password` feature takes the password of
`LITE_LOCK_TEST_PASSWORD` instead (`scripts/lock-test.py`). Neither is ever
packaged.

## The way back in

The keeper restarts the lock screen by itself. If the screen stays red, or shows but
takes no password:

1. Switch to another console: `Ctrl+Alt+F3` (on some keyboards with `Fn`), and log in
   as the same user.
2. Run `lite-lock`. It finds the locked session, takes the lock over with a new
   screen and returns. Go back to the session's console (`Ctrl+Alt+F1` or `F2`) and
   type the password.
3. If that does not help, end the session: `loginctl list-sessions`, then
   `loginctl terminate-session <number>`; on a system without logind
   `kill` the `sway` process. Unsaved work in it is lost.

Logging in on the other console takes the same password, so this opens nothing to
anyone else. Whoever has an unlocked console next to a locked session can get at the
user's files whatever the lock screen does: log out there too.

## Idle, sleep and the screens

`lite-lock --daemon` starts with the session and sleeps in `poll`:

- idleness comes from the compositor (`ext-idle-notify-v1`), one event when the time
  is up and one when the user is back;
- sleep comes from logind, systemd's or elogind's: a delay inhibitor makes it wait
  for the lock. Without logind, Suspend in the power menu locks first;
- the screens are turned off with `output * power off`, and on again before anything
  else should this process die.

## Settings

In `settings.conf` ([configuration.md](configuration.md#settingsconf)); Settings,
Display writes them: `lock_after` and `screen_off_after` (minutes, 0 never),
`lock_on_suspend`, `lock_music`, `lock_notifications`. The colors are the theme's
`lock.*` keys ([theming.md](theming.md)).

## Testing

`scripts/lock-test.py` runs it all in a private headless sway with a made-up password
and stand-ins for logind and the buses: wrong and right passwords, crashes of the
screen and of the keeper, outputs that come, go and change scale, sleep, idleness, the
screens off and on. Real passwords, of accounts made up in throwaway containers, are
tried by `scripts/lock-password-test.py` on Debian, Fedora and Alpine: a job of the
check workflow, which installs the packages there and types into the lock screen; it
does not run anywhere else.
