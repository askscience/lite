# Sourced by lite-session and lite-greeter: the language and the keyboard layout
# the system was set up with, wherever the distribution keeps them, so one
# session works everywhere:
#   Debian  /etc/default/locale, /etc/default/keyboard
#   Fedora  /etc/locale.conf, /etc/vconsole.conf
#   Alpine  /etc/conf.d/loadkmaps (keyboard only)
# Italian when the system names none (the reference netbook). sway reads the
# layout from XKB_DEFAULT_LAYOUT when its config sets none; a user sway config
# with its own `xkb_layout` still wins.

# The value of KEY=value (quotes removed) in the first of the files that has it.
lite_sysval() {
    _k=$1
    shift
    for _f in "$@"; do
        [ -r "$_f" ] || continue
        _v=$(sed -n "s/^[[:space:]]*$_k=[\"']\{0,1\}\([^\"']*\)[\"']\{0,1\}[[:space:]]*\$/\1/p" "$_f" | head -n 1)
        [ -n "$_v" ] && { echo "$_v"; return; }
    done
}

case "${LANG:-C}" in
    C | C.* | POSIX) LANG=$(lite_sysval LANG /etc/locale.conf /etc/default/locale) ;;
esac
case "${LANG:-C}" in C | C.* | POSIX) LANG=it_IT.UTF-8 ;; esac
export LANG

if [ -z "${XKB_DEFAULT_LAYOUT:-}" ]; then
    XKB_DEFAULT_LAYOUT=$(lite_sysval XKBLAYOUT /etc/default/keyboard /etc/vconsole.conf)
    XKB_DEFAULT_VARIANT=$(lite_sysval XKBVARIANT /etc/default/keyboard /etc/vconsole.conf)
    # A console keymap: "it", "de-latin1", "/etc/keymap/it.bmap.gz" -> it, de, it.
    [ -n "$XKB_DEFAULT_LAYOUT" ] ||
        XKB_DEFAULT_LAYOUT=$(lite_sysval KEYMAP /etc/vconsole.conf /etc/conf.d/loadkmaps | sed 's#.*/##; s#[.-].*##')
    export XKB_DEFAULT_LAYOUT="${XKB_DEFAULT_LAYOUT:-it}"
    if [ -n "$XKB_DEFAULT_VARIANT" ]; then export XKB_DEFAULT_VARIANT; else unset XKB_DEFAULT_VARIANT; fi
fi
unset _k _f _v
