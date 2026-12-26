# The live image

Debian 13 reduced to what Lite needs, Lite from its own repository, and
[lite-installer](../apps/installer): try Lite from a USB stick, then put it on
the disk. UEFI computers only (no BIOS, no Secure Boot).

```sh
iso/build.sh                 # with the packages of the public repository
iso/build.sh -d FOLDER       # with the .deb files of a folder instead of the published ones
iso/build.sh -o OUT          # where the image goes (dist/iso)
```

It needs podman or docker and no root; nothing is installed on the computer
that builds it. `LEVEL` is the compression (15; 3 for a quick try).

| File | What it is |
|---|---|
| `build.sh`, `inside.sh` | the container, and what happens in it |
| `VERSION.toml` | the image's own version, raised for each one published |
| `*.list` | the packages, by purpose |
| `overlay/` | files of the live session |
| `grub.cfg` | the boot menu; its theme is `lite-boot`'s ([docs/boot.md](../docs/boot.md)) |

Two halves are kept in `LITE_ISO_CACHE` (`~/.cache/lite-iso`), each made again
when its lists change or every week: Debian, and Debian with the kernel for T2
Macs. Lite is installed afresh every time.
`LITE_ISO_WORK` is where the image is put together: a fast disk helps.

The image has the shell and the basic apps, the package `lite-core`; the others
are one click away in Lite Store.

The installed system is a copy of the image without what belongs to the live
session. Its updates come from Debian's repositories and Lite's.

## Macs with the T2 chip

Their kernel is in the image; the boot menu recognises the model and proposes
it. The installer removes it from any other computer, with its repository.

Apple's Wi-Fi and Bluetooth firmware may not be redistributed, so it is **not**
in the image. At boot `overlay/usr/local/lib/lite-t2/firmware` takes it from
the Mac itself:

1. from its macOS partition, opened read-only;
2. or, when macOS is gone or cannot be read, from `firmware-raw.tar.gz` on the
   EFI partition, which t2linux's script leaves there when run in macOS.

It is renamed for Linux, the drivers are loaded again, and the installer copies
it to the disk. An encrypted macOS (FileVault) cannot be read: use the second way.

The kernel is the long-term one (`linux-t2-lts`), which carries the APFS
driver. What else those Macs get is in [docs/t2.md](../docs/t2.md).
