# Installing the session

On Debian 13, Fedora and Alpine 3.24 the simplest way is the package
repository: `lite-desktop` brings the whole session, see
[packaging.md](packaging.md#installing).

The steps below install by hand, from the archives of `scripts/package.sh`
(how the reference netbook is set up). They are written for Alpine Linux; on a
distribution with systemd-logind (Debian, Fedora) skip seatd, the groups and the
doas rule: logind gives the session its seat and allows the power actions.

## 1. System packages

```sh
apk add sway seatd eudev dbus foot font-roboto font-dejavu font-noto-emoji \
        alsa-utils linux-pam curl doas greetd greetd-gtkgreet
rc-update add seatd default && rc-service seatd start
rc-update add dbus default
adduser $USER seat
adduser $USER video        # brightness
adduser $USER audio        # volume
adduser $USER input
```

sway runs on the CPU renderer (`WLR_RENDERER=pixman`), so no Mesa driver is
needed for the shell itself. Apps that use OpenGL or Vulkan need
`mesa-dri-gallium` and `mesa-vulkan-swrast` (software rendering).

## 2. Lite packages

Build them (on any x86-64 machine) and copy them over:

```sh
scripts/package.sh -c bonnell          # see packaging.md
scp dist/*.tar.gz machine:/tmp/
```

On the machine, as root:

```sh
for p in /tmp/lite-*.tar.gz; do tar -C / -xzf "$p" --no-same-owner; done
```

Leave out the archives of the parts you do not want: the shell runs with what is
there.

## 3. Rules that need root

The lite-session package ships these as files to copy, because they change who may
do what:

```sh
# Restart, shut down and suspend without a password, for one user
# (only without systemd-logind: with it the power menu uses systemctl):
sed "s/eev/$USER/" /usr/local/share/lite/doas/lite.conf > /etc/doas.d/lite.conf
chmod 400 /etc/doas.d/lite.conf
doas -C /etc/doas.d/lite.conf          # check the syntax

# The udev rule for brightness is already in /usr/lib/udev/rules.d/; apply it now:
udevadm trigger -s backlight
```

## 4. Login screen

```sh
cp /usr/local/share/lite/greetd/config.toml /etc/greetd/config.toml
cp /usr/local/share/lite/greetd/environments /etc/greetd/environments
adduser greetd seat
adduser greetd input
adduser greetd video
rc-update add greetd default
```

At the next boot greetd starts `lite-greeter`: a small sway that shows gtkgreet
on the Lite background. After the password it starts `lite-session`.

Without greetd, log in on a text console and run `lite-session`.

## 5. Check

After logging in, eight processes run:

```sh
pgrep -l '^lite-'
ls $XDG_RUNTIME_DIR/lite/          # one socket each
```

If one is missing, start it by hand and read its error:

```sh
swaymsg exec lite-dock             # inside the session, or run it in foot
```

## Updating one part

Unpack the new archive and restart that process only:

```sh
tar -C / -xzf lite-dock-0.1.1-x86_64.tar.gz
pkill -x lite-dock; swaymsg exec lite-dock
```

The other parts keep running. A changed sway config takes effect with
`swaymsg reload` (it does not start the apps again).

## Removing

```sh
xargs rm -f < lite-dock-0.1.0-x86_64.MANIFEST
```
