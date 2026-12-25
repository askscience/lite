# lite-installer

Puts Lite on a disk from the live USB stick: language and keyboard, disk,
account, on a T2 Mac the system version, review, progress. LiteAura's installer
plugin and its root helper, ported.

**State:** on hold in `packaging/packages.toml`. The window, the plan's rules
and the order of commands are tested; the engine has never written to a real
disk, and the Lite live image does not exist yet.

**Debian only.** It copies a Debian live system (live-boot) and sets it up with
Debian's tools (dpkg, mkinitramfs, grub-install). There is no Fedora or Alpine
live image, so the package is a deb.

## Parts

- `core/` (`lite-installer-core`): `plan` (the plan and its rules), `probe`
  (lsblk, parted, DMI), `layout` (free spaces, sizes, the bar before and
  after), `wizard` (what the window holds), `engine` (the commands that
  install), `rpc` (the helper's protocol), `sim` (made-up computers).
- `src/main.rs`, `src/view.rs`: the window.
- `src/helper.rs`: `lite-installer-helper`, the root half.
- `data/`: desktop entry, icon, the polkit action.

## How it works

The window runs as the user. It starts the helper with `pkexec` and writes one
JSON request a line to its input. The helper takes a plan, never commands:

- it refuses to apply unless `/run/live/medium` exists;
- the disk's serial must be sent back as confirmed;
- the plan is checked again against a fresh probe: the live drive, mounted,
  removable or held disks, Apple partitions (never erased), MBR tables;
- cancelling is honoured between stages; a window that goes away does not stop
  a running install.

## Trying it without a disk

```sh
lite-installer simulate          # a PC with Windows, free space and Linux
lite-installer simulate blank    # an empty disk
lite-installer simulate mac      # a T2 Mac
lite-installer simulate none     # no disk to install on
```

The window says "Test mode"; nothing is probed or written. Outside the live
session and without `simulate`, the window only says to start from the USB
stick. `lite-installer-helper --dry-run` walks the stages without writing.

## What the live image must hold

- Lite, this package and lite-polkit-agent, booted with live-boot
  (`/run/live/medium/live/filesystem.squashfs`).
- A UEFI machine. Kernels in the squashfs (`/lib/modules`): the generic one,
  and the `t2` one (name containing `t2`) with its packages for T2 Macs; the
  kernel images also as `live/vmlinuz` and `live/vmlinuz-t2` on the medium.
- The packages of the role `installer-tools`, installed in the squashfs: the
  installed system is a copy of it and cannot download anything.
- `/etc/polkit-1/rules.d/49-lite-live.rules`, letting the live user run
  `org.lite.installer.install` without a password. The engine removes it from
  the installed system.
- On a T2 Mac, the Wi-Fi firmware read from macOS in `/lib/firmware/brcm`.

The installed system gets the account (with `sudo`), locale, keyboard, time
zone, host name, Lite's login screen through greetd, new machine id and SSH
host keys, and GRUB; live-boot, live-config, this package and the other
kernel flavour are removed.
