# Boot menu and splash

`lite-boot` holds a theme for GRUB and one for Plymouth, both with Lite's logo and
no words. It is in the live image and in what the installer puts on the disk.
`lite-desktop` does not bring it: on a computer that already had a system, how it
starts is not Lite's to change.

| Path | What |
|---|---|
| `/usr/share/lite/boot/grub/` | the menu's theme: background, logo, icons, fonts |
| `/usr/share/plymouth/themes/lite/` | the splash |
| `/usr/sbin/lite-boot-setup` | puts both to use; the package runs it at every install and update |
| `/etc/grub.d/31_lite` | hides the menu while Lite is the only system |
| `/usr/share/initramfs-tools/hooks/zz-lite-graphics` | leaves the screen drivers this computer does not use out of the kernel's first files |
| `/usr/share/initramfs-tools/scripts/init-top/lite-graphics` | in the live image: `amdgpu` waits on cards that `radeon` draws |

## The menu

`lite-boot-setup` copies the theme to `/boot/grub/themes/lite`, where GRUB reads it
before any other disk is open. The installer turns it on in
`/etc/default/grub.d/lite.cfg` (`GRUB_THEME`, `GRUB_GFXMODE`, and `quiet splash` on
the kernel's line). Delete the `GRUB_THEME` line and run `update-grub` for the plain
menu; without the theme's files GRUB shows the same entries as text.

When `os-prober` finds no other system, `31_lite` hides the menu: Esc during the
first second shows it. With another system it shows for 5 seconds.

An entry's icon is the first of its `--class` names that has a file in `icons/`.

The live image has its own `iso/grub.cfg`, which loads the same theme.

## The splash

Black, with a line that runs around the logo in 2.4 seconds. The loop has no beginning,
so a quick start and a slow one both look finished. It also asks the password of an
encrypted disk and shows the messages of a disk check.

The package chooses it once (`/var/lib/lite-boot/splash-chosen`): a theme set later with
`plymouth-set-default-theme` stays through updates. It needs `splash` on the kernel's line.

Plymouth's script plugin draws on the CPU, so only the small frame around the logo
changes, 25 times a second.

### Only the drivers in use

Plymouth's hook puts every screen driver and its firmware in the kernel's first files: about
80 MB more to read at each start. `zz-lite-graphics` takes out `amdgpu`, `radeon`, `nouveau`,
`i915` and `xe` when no screen of this computer uses them; they stay on the disk and load from
there, so a new card works at once and is in the first files after the next kernel update. With
no driver at work (an image being made, the "safe graphics" start) nothing is taken out.

It matters most on older AMD cards, which both `radeon` and `amdgpu` know: `amdgpu` looks at the
card and gives way, and on an AMD E1-2500 that takes 16 seconds with the disk waiting behind it.
The live image keeps every driver, so there `init-top/lite-graphics` makes the same choice while
it starts.

## Drawing them again

```sh
boot/src/render.sh           # every image of boot/grub and boot/plymouth
```

It needs podman; the results are in the repository, so building the package needs nothing.
The background is the desktop's own, made with
`lite-background png boot/src/wallpaper.png 1920 1080 0`.
