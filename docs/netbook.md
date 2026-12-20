# The reference netbook

Lite is tuned on a Packard Bell dot s netbook:

- Intel Atom N2600, two cores at 1.6 GHz, 64-bit;
- 1 GB of RAM;
- Intel GMA 3600 graphics (PowerVR SGX545), 1024 x 600 panel;
- Alpine Linux 3.24, x86_64.

## Display: simpledrm, not gma500

The kernel driver for the GMA 3600, `gma500_gfx`, lights the panel but sends no
picture on this machine: the screen stays white or black while sway draws
normally (screenshots taken inside sway are right). The machine boots instead
with the picture mode set by the BIOS and the generic `simpledrm` driver:

```
APPEND root=UUID=... rootfstype=ext4 panic=10 vga=0x362 modprobe.blacklist=gma500_gfx
```

- `vga=0x362` asks the BIOS (VESA) for 1024 x 600 at 32 bits;
- the blacklist keeps gma500 from taking the display over.

Nothing is lost for Lite, which draws on the CPU anyway. What is lost is the
backlight control: with simpledrm there is no `/sys/class/backlight`, so
lite-quick hides its brightness slider. The Fn brightness keys still work
through the firmware.

The extlinux menu keeps the old entry with gma500 for tests.

## Packages

Besides the ones in [install.md](install.md): `wpa_supplicant` and `iw` for Wi-Fi,
`flatpak` (with its data on the larger partition) for apps such as the ArtCraft
launcher, `mesa-dri-gallium` and `mesa-vulkan-swrast` for apps that need OpenGL or
Vulkan, and `grim`, `wtype`, `wlrctl` for screenshots and scripted input in tests.

## Build for it

```sh
scripts/package.sh -c bonnell
```

or, for quick tests, the netbook build of [building.md](building.md) and a copy of
the binaries to `/usr/local/bin`, then a restart of the changed app inside the
running session.
