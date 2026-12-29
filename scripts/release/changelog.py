#!/usr/bin/env python3
"""CHANGELOG.md and docs/changelog.json, from the notes of every package.

    scripts/release/changelog.py            writes both
    scripts/release/changelog.py --check    exits 1 when they are not current

The notes are in <folder>/store/changes.json (scripts/release/changes.py); nothing
is written here by hand. liteaura.eu reads the JSON from master every few minutes
and shows it as its changelog, in four languages. Packages with `hold = true` are left out.
"""
import json
import re
import sys
import tomllib
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LANGS = ("en", "it", "es", "fr")
# The parts of the desktop have no entry in the launcher, so no name there.
NAMES = {
    "ui": ("Lite UI",) * 4,
    "icons": ("Icons", "Icone", "Iconos", "Icônes"), "boot": ("Boot menu", "Menu di avvio", "Menú de arranque", "Menu de démarrage"), "touchbar": ("Touch Bar",) * 4, "t2": ("Macs with the T2 chip", "Mac con chip T2", "Mac con chip T2", "Mac avec puce T2"),
    "background": ("Wallpaper", "Sfondo", "Fondo de pantalla", "Fond d’écran"), "bar": ("Top bar", "Barra in alto", "Barra superior", "Barre du haut"),
    "clipboard": ("Clipboard", "Appunti", "Portapapeles", "Presse-papiers"), "dock": ("Dock",) * 4,
    "launcher": ("Launcher",) * 4, "lock": ("Lock screen", "Blocco schermo", "Pantalla de bloqueo", "Écran de verrouillage"),
    "login": ("Login screen", "Schermata di accesso", "Pantalla de inicio de sesión", "Écran de connexion"),
    "notifications": ("Notifications", "Notifiche", "Notificaciones", "Notifications"), "overview": ("Overview", "Panoramica", "Vista general", "Vue d’ensemble"),
    "polkit-agent": ("Password request", "Richiesta della password", "Petición de contraseña", "Demande de mot de passe"),
    "power": ("Power menu", "Menu di spegnimento", "Menú de apagado", "Menu d’arrêt"), "quick": ("Quick menus", "Menu rapidi", "Menús rápidos", "Menus rapides"),
    "voice": ("Voice", "Voce", "Voz", "Voix"), "session": ("Session", "Sessione", "Sesión", "Session"), "sync": ("Sync", "Sincronizzazione", "Sincronización", "Synchronisation"), "widgets": ("Widgets", "Widget", "Widgets", "Widgets"),
}


def rows():
    held = {n for n, p in tomllib.loads((ROOT / "packaging/packages.toml").read_text())["package"].items() if p.get("hold") or p.get("experimental")}
    out = []
    for f in sorted(ROOT.glob("*/store/changes.json")) + sorted(ROOT.glob("apps/*/store/changes.json")):
        folder = f.parent.parent
        package = "lite-" + folder.name
        if package in held:
            continue
        name = dict(zip(LANGS, NAMES.get(folder.name, ())))
        for desktop in [] if name else sorted(folder.rglob("*.desktop"))[:1]:
            text = desktop.read_text()
            for lang in LANGS:
                m = re.search(r"^Name%s=(.+)$" % ("" if lang == "en" else rf"\[{lang}\]"), text, re.M)
                if m:
                    name.setdefault(lang, m[1].strip())
        name.setdefault("en", package)
        for r in json.loads(f.read_text())["releases"]:
            out.append({"package": package, "name": name, "version": r["version"], "date": r["date"],
                        "changes": {k: v for k, v in r["changes"].items() if k in LANGS}})
    out.sort(key=lambda r: r["package"])
    out.sort(key=lambda r: r["date"], reverse=True)
    return out


def page(rows):
    text = ["# Changelog", "", "The versions of Lite's packages, newest first. Made by `scripts/release/changelog.py` from the notes",
            "of each package (`apps/<app>/store/changes.json`); the same list is on <https://liteaura.eu/changelog/>.", ""]
    for day in sorted({r["date"] for r in rows}, reverse=True):
        d = date.fromisoformat(day)
        text += [f"## {d.day} {d:%B} {d.year}", ""]
        same = {}
        for r in rows:
            if r["date"] == day:
                same.setdefault("\n".join(r["changes"]["en"]), []).append(r)
        for notes, those in sorted(same.items(), key=lambda s: len(s[1])):
            text += ["### " + ", ".join(f"{r['name']['en']} {r['version']}" for r in those), ""]
            text += [f"- {n}" for n in notes.split("\n")] + [""]
    return "\n".join(text)


def main():
    r = rows()
    files = {ROOT / "CHANGELOG.md": page(r), ROOT / "docs/changelog.json": json.dumps(r, ensure_ascii=False, indent=1) + "\n"}
    old = [str(f.relative_to(ROOT)) for f, text in files.items() if not f.exists() or f.read_text() != text]
    if "--check" in sys.argv[1:]:
        if old:
            sys.exit(f"not current: {' '.join(old)} (run scripts/release/changelog.py)")
        return
    for f, text in files.items():
        f.write_text(text)
    print(f"{len(r)} versions, {'written: ' + ' '.join(old) if old else 'nothing new'}")


if __name__ == "__main__":
    main()
