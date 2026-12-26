#!/bin/sh
# The build itself, as root of the container (iso/build.sh starts it).
set -eu
export DEBIAN_FRONTEND=noninteractive LC_ALL=C
MIRROR=http://deb.debian.org/debian
R=/work/rootfs
# On the cache's disk (some 6 GB), left empty.
rm -rf --one-file-system /work/*
trap 'rm -rf --one-file-system /work/* 2>/dev/null' EXIT
say() { printf '\n== %s ==\n' "$*"; }

say "tools"
mkdir -p /cache/apt
printf 'Dir::Cache::archives "/cache/apt";\nAPT::Keep-Downloaded-Packages "true";\nAPT::Sandbox::User "root";\n' > /etc/apt/apt.conf.d/90cache
apt-get update -qq
apt-get install -y -qq --no-install-recommends mmdebstrap squashfs-tools xorriso mtools grub-efi-amd64-bin grub-common zstd xz-utils >/dev/null

in_root() { chroot "$R" /usr/bin/env PATH=/usr/sbin:/usr/bin:/sbin:/bin DEBIAN_FRONTEND=noninteractive LC_ALL=C "$@"; }
in_apt() { in_root apt-get -o APT::Sandbox::User=root "$@"; }
unpack() { mkdir -p "$R" && tar --zstd -xf "$1" -C "$R" --numeric-owner --exclude='./dev/*'; mkdir -p "$R/dev" "$R/proc" "$R/sys" "$R/run" "$R/tmp"; rm -f "$R/etc/resolv.conf"; }
# What the image needs while programs are installed in it: the network's names, and
# nothing started. The image keeps no resolv.conf: this computer's names the network of
# whoever builds it, and NetworkManager writes its own at every start.
open_root() {
    mount --bind /dev "$R/dev"
    mount -t proc proc "$R/proc"
    cat /etc/resolv.conf > "$R/etc/resolv.conf"
    printf '#!/bin/sh\nexit 101\n' > "$R/usr/sbin/policy-rc.d"
    chmod 755 "$R/usr/sbin/policy-rc.d"
}
close_root() {
    rm -f "$R/usr/sbin/policy-rc.d" "$R/etc/resolv.conf"
    # A program an installed package started may end a moment later.
    for d in "$R/proc" "$R/dev"; do
        for _ in 1 2 3 4 5 6 7 8 9 10; do umount "$d" 2>/dev/null && continue 2; sleep 1; done
        echo "$d is still in use: $(fuser -m "$d" 2>&1)"; umount -l "$d"
    done
}

# ---- Debian and what Macs with the T2 chip need, kept between builds ----
list=$(grep -v '^#' /src/iso/packages.list | tr -s ' \n' ' ')
mac=$(grep -v '^#' /src/iso/t2.list | tr -s ' \n' ' ')
base=/cache/base-$(printf '%s%s%s' "$list" "$mac" "$(date +%G%V)" | sha256sum | cut -c1-12).tar.zst
debian=/cache/debian-$(printf '%s%s' "$list" "$(date +%G%V)" | sha256sum | cut -c1-12).tar.zst
if [ ! -s "$debian" ]; then
    say "Debian: $(echo "$list" | wc -w) packages and what they need"
    rm -f /cache/debian-*.tar.zst /cache/*.part.tar.zst
    # shellcheck disable=SC2086 # a word list
    mmdebstrap --mode=root --variant=minbase --skip=cleanup/apt --aptopt='Acquire::Retries "3"' \
        --include="$(echo $list | tr ' ' ',')" \
        --dpkgopt='path-exclude=/usr/share/man/*' --dpkgopt='path-exclude=/usr/share/info/*' \
        --dpkgopt='path-exclude=/usr/share/doc/*' --dpkgopt='path-include=/usr/share/doc/*/copyright' \
        trixie /cache/debian.part.tar.zst \
        "deb $MIRROR trixie main contrib non-free-firmware" \
        "deb $MIRROR trixie-updates main contrib non-free-firmware" \
        "deb http://security.debian.org/debian-security trixie-security main contrib non-free-firmware"
    mv /cache/debian.part.tar.zst "$debian"
fi
if [ ! -s "$base" ]; then
    rm -f /cache/base-*.tar.zst
    unpack "$debian"
    open_root
    say "Macs with the T2 chip"
    # Their repository stays on such a Mac, so its kernel is updated too.
    install -Dm644 /src/iso/t2-ubuntu-repo.gpg "$R/usr/share/keyrings/t2-ubuntu-repo.gpg"
    for url in https://adityagarg8.github.io/t2-ubuntu-repo https://github.com/AdityaGarg8/t2-ubuntu-repo/releases/download/trixie; do
        echo "deb [signed-by=/usr/share/keyrings/t2-ubuntu-repo.gpg] $url ./"
    done > "$R/etc/apt/sources.list.d/t2.list"
    in_apt update -qq
    # t2-ncm asks NetworkManager for a connection, and none runs here: lite-t2 does it at the start.
    printf '#!/bin/sh\nexit 0\n' > "$R/usr/local/sbin/nmcli"
    # And t2-touchid starts its service at once: here it is only switched on.
    cp /src/apps/installer/core/src/systemctl-in-chroot "$R/usr/local/sbin/systemctl"
    chmod 755 "$R/usr/local/sbin/nmcli" "$R/usr/local/sbin/systemctl"
    # shellcheck disable=SC2086 # a word list
    in_apt -o DPkg::Path=/usr/local/sbin:/usr/sbin:/usr/bin:/sbin:/bin install -y -qq --no-install-recommends $mac
    rm "$R/usr/local/sbin/nmcli" "$R/usr/local/sbin/systemctl"
    # The driver for the disk of macOS comes with the kernel.
    K2=$(ls "$R/lib/modules" | grep -- -t2 | sort -V | tail -1)
    find "$R/lib/modules/$K2" -name 'apfs.ko*' | grep -q . || { echo "no APFS driver in $K2"; exit 1; }
    rm -f "$R"/var/cache/apt/archives/*.deb
    close_root
    tar --zstd -cf /cache/base.done.tar.zst -C "$R" --numeric-owner --exclude='./dev/*' .
    mv /cache/base.done.tar.zst "$base"
else
    unpack "$base"
fi
open_root

# ---- Lite, from its repository: updates come from the same place ----
say "Lite, from $URL"
install -Dm644 /src/packaging/lite-archive.gpg "$R/usr/share/keyrings/lite-archive.gpg"
echo "deb [signed-by=/usr/share/keyrings/lite-archive.gpg] $URL/apt lite main" > "$R/etc/apt/sources.list.d/lite.list"
in_apt update -qq
mkdir -p "$R/tmp/debs"
cp /debs/*.deb "$R/tmp/debs/" 2>/dev/null || true
local_debs=$(cd "$R" && ls tmp/debs/*.deb 2>/dev/null | sed 's#^#/#' | tr '\n' ' ')
# lite-core: the shell and the basic apps, the rest is in Lite Store. Named here, unless their file is among the local ones.
extra=
for p in lite-core lite-installer lite-boot lite-t2; do
    case $local_debs in *"/${p}_"*) ;; *) extra="$extra $p" ;; esac
done
# The first files of the kernels are made below, once: with none there lite-boot has nothing
# to make again. Its theme goes where GRUB will be.
rm -f "$R/boot"/initrd.img-*
mkdir -p "$R/boot/grub"
# shellcheck disable=SC2086 # word lists
in_apt install -y -qq --no-install-recommends \
    lite-swayfx $extra $local_debs
rm -rf "$R/tmp/debs"

# ---- the live session ----
say "live session"
cp -r /src/iso/overlay/. "$R/"
chmod 755 "$R/usr/local/lib/lite-live/session" "$R/usr/local/lib/lite-t2/firmware"
install -m644 "$R/usr/share/lite/greetd/environments" "$R/etc/greetd/environments"
echo lite > "$R/etc/hostname"
printf '127.0.0.1 localhost\n127.0.1.1 lite\n::1 localhost ip6-localhost ip6-loopback\n' > "$R/etc/hosts"
# Installed systems keep Debian's updates and security fixes.
rm -f "$R/etc/apt/sources.list" "$R"/etc/apt/sources.list.d/0*.list
for suite in "$MIRROR trixie" "$MIRROR trixie-updates" "http://security.debian.org/debian-security trixie-security"; do
    echo "deb $suite main contrib non-free-firmware"
done > "$R/etc/apt/sources.list.d/debian.list"
[ "$URL" = https://askscience.github.io/lite-packages ] ||
    echo "deb [signed-by=/usr/share/keyrings/lite-archive.gpg] https://askscience.github.io/lite-packages/apt lite main" > "$R/etc/apt/sources.list.d/lite.list"
in_root systemctl enable greetd.service >/dev/null 2>&1
in_root systemctl set-default graphical.target >/dev/null 2>&1

# ---- the kernel's first files, with live-boot in them ----
S=/work/stage
mkdir -p "$S/live" "$S/boot/grub" "$S/.disk"
for end in "" -t2; do
    K=$(ls "$R/lib/modules" | grep $([ -n "$end" ] || echo -v) -- -t2 | sort -V | tail -1)
    say "first files for the kernel $K"
    in_root mkinitramfs -o /tmp/initrd "$K"
    mv "$R/tmp/initrd" "$S/live/initrd$end.img"
    cp "$R/boot/vmlinuz-$K" "$S/live/vmlinuz$end"
done

# ---- leave nothing of this build behind ----
rm -f "$R/boot"/initrd.img-* "$R/var/lib/dbus/machine-id" "$R"/etc/ssh/ssh_host_*
in_root dpkg-query -W -f '${Package} ${Version}\n' > "/out/packages.txt"
rm -rf "$R"/var/lib/apt/lists/* "$R"/var/cache/apt/*.bin "$R"/var/cache/apt/archives/*.deb "$R"/var/log/*.log "$R"/var/log/apt/*
: > "$R/etc/machine-id"
close_root
# Nothing of the network this was built in.
[ ! -e "$R/etc/resolv.conf" ] || { echo "the image has a resolv.conf"; exit 1; }
for word in $(sed -n 's/^\(search\|domain\|nameserver\) //p' /etc/resolv.conf); do
    # Private addresses are everybody's: Debian's own files have them as examples.
    case $word in 127.*|10.*|192.168.*|fe80:*|.) continue ;; esac
    if grep -rIlwF -- "$word" "$R/etc" "$R/var" "$R/boot"; then echo "the image names the network it was built in"; exit 1; fi
done

say "image"
NAME=lite-$VERSION-live-amd64.iso
cp /src/iso/grub.cfg "$S/boot/grub/grub.cfg"
if [ -d "$R/usr/share/lite/boot/grub" ]; then
    mkdir -p "$S/boot/grub/themes"
    cp -r "$R/usr/share/lite/boot/grub" "$S/boot/grub/themes/lite"
fi
echo "Lite $VERSION live amd64 ($(date -u +%Y%m%d))" > "$S/.disk/info"
mksquashfs "$R" "$S/live/filesystem.squashfs" -comp zstd -Xcompression-level "$LEVEL" -noappend -no-xattrs -no-progress -quiet
rm -f /out/*.iso /out/*.iso.sha256
grub-mkrescue --directory=/usr/lib/grub/x86_64-efi -o "/out/$NAME" "$S" --compress=xz -- -volid LITE_LIVE 2>/work/grub.log || { tail -20 /work/grub.log; exit 1; }
(cd /out && sha256sum "$NAME" > "$NAME.sha256")
echo "installed size: $(du -sm "$R" | cut -f1) MB, $(wc -l < /out/packages.txt) packages"
ls -lh /out
