#!/usr/bin/env python3
"""Fills an app's translation catalogs from LiteAura's.

    scripts/i18n-fill.py CATALOG_DIR... [--liteaura DIR] [--check]

CATALOG_DIR holds an app's catalogs (en.json is the reference, as in LiteAura:
flat JSON, dotted keys). For every language LiteAura ships, each key missing from
<code>.json is looked up by its English text: when LiteAura has a message with
exactly that English text (its own web/i18n or any plugin's), its translation in
that language is used. Keys ending in `.weekdays` and `.months` (comma lists of
short names, Monday first) come from the system's locale sources
(/usr/share/i18n/locales), and so do `.longDays` (whole names, Sunday first) and
`.longMonths` (as they stand after a day). Messages already in a catalog are never changed.

--check only reports, per language, how many keys are still missing.
"""

import argparse
import json
import re
import sys
from pathlib import Path

# LiteAura's languages and the glibc locale with their date names.
LOCALES = {
    "bg": "bg_BG", "cs": "cs_CZ", "da": "da_DK", "de": "de_DE", "el": "el_GR", "en": "en_US", "es": "es_ES",
    "et": "et_EE", "fi": "fi_FI", "fr": "fr_FR", "ga": "ga_IE", "hr": "hr_HR", "hu": "hu_HU", "it": "it_IT",
    "lt": "lt_LT", "lv": "lv_LV", "mt": "mt_MT", "nl": "nl_NL", "pl": "pl_PL", "pt": "pt_PT", "ro": "ro_RO",
    "ru": "ru_RU", "sk": "sk_SK", "sl": "sl_SI", "sv": "sv_SE", "uk": "uk_UA",
}
# Short date order where it differs from "{weekday} {day} {month}".
DATE = {"en": "{weekday} {month} {day}", "hu": "{month} {day}., {weekday}"}
# The long one, where it differs from the same, and the months that take another form
# after a day than glibc has.
LONG = {
    "en": "{weekday}, {month} {day}", "hu": "{month} {day}., {weekday}", "lt": "{weekday}, {month} {day} d.",
    "mt": "{weekday}, {day} ta' {month}",
    **dict.fromkeys(["cs", "da", "fi", "sk"], "{weekday} {day}. {month}"),
    **dict.fromkeys(["de", "et", "hr", "lv", "sl"], "{weekday}, {day}. {month}"),
    **dict.fromkeys(["es", "pt"], "{weekday}, {day} de {month}"),
    **dict.fromkeys(["bg", "pl", "ro", "ru", "uk"], "{weekday}, {day} {month}"),
}
LONG_MONTHS = {
    "fi": lambda m: m + "ta",
    "lt": str.lower,
    "sk": lambda m: {"marec": "marca", "september": "septembra", "október": "októbra", "november": "novembra", "december": "decembra"}.get(m, m + "a"),
    "sl": lambda m: {"marec": "marca", "september": "septembra", "oktober": "oktobra", "november": "novembra", "december": "decembra"}.get(m, m + ("ja" if m.endswith("ar") else "a")),
}


def load(p: Path) -> dict:
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return {}


def liteaura_index(root: Path):
    """English text -> (catalog dir, key), LiteAura's main catalog first."""
    dirs = [root / "web" / "i18n"] + sorted(root.glob("plugins/*/web/i18n"))
    index = {}
    for d in dirs:
        for k, v in load(d / "en.json").items():
            if isinstance(v, str):
                index.setdefault(v.strip(), (d, k))
    return dirs, index


def locale_list(code: str, field: str):
    """abday or abmon of a glibc locale source, as a list (follows `copy`)."""
    name = LOCALES.get(code)
    seen = set()
    while name and name not in seen:
        seen.add(name)
        p = Path("/usr/share/i18n/locales") / name
        if not p.exists():
            return None
        text = p.read_text(encoding="utf-8", errors="replace")
        lc = text[text.find("\nLC_TIME"):]
        m = re.search(rf"^{field}\s+((?:.*/\n)*.*)$", lc, re.M)
        if m:
            items = re.findall(r'"([^"]*)"', m.group(1))
            items = [re.sub(r"<U([0-9A-Fa-f]{4,6})>", lambda u: chr(int(u.group(1), 16)), s) for s in items]
            return items
        c = re.search(r'^copy\s+"([^"]+)"', lc, re.M)
        name = c.group(1) if c else None
    return None


def date_value(key: str, code: str):
    if key.endswith(".weekdays"):
        days = locale_list(code, "abday")
        # glibc starts on Sunday.
        return ",".join(days[1:] + days[:1]) if days and len(days) == 7 else None
    if key.endswith(".months"):
        months = locale_list(code, "abmon")
        return ",".join(m.rstrip(".") if code == "en" else m for m in months) if months and len(months) == 12 else None
    if key.endswith(".longDays"):
        days = locale_list(code, "day")
        return ",".join(d.lower() if code in ("lt", "sk") else d for d in days) if days and len(days) == 7 else None
    if key.endswith(".longMonths"):
        months = locale_list(code, "mon")
        return ",".join(map(LONG_MONTHS.get(code, str), months)) if months and len(months) == 12 else None
    if key.endswith(".longDate"):
        return LONG.get(code, "{weekday} {day} {month}")
    if key.endswith(".date"):
        return DATE.get(code, "{weekday} {day} {month}")
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("dirs", nargs="+", type=Path)
    ap.add_argument("--liteaura", type=Path, default=Path.home() / "shiny")
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    dirs, index = liteaura_index(a.liteaura)
    cache = {}

    def liteaura(d: Path, code: str) -> dict:
        if (d, code) not in cache:
            cache[(d, code)] = load(d / f"{code}.json")
        return cache[(d, code)]

    for cdir in a.dirs:
        en = load(cdir / "en.json")
        if not en:
            print(f"{cdir}: no en.json", file=sys.stderr)
            continue
        report = []
        for code in sorted(LOCALES):
            if code == "en":
                continue
            path = cdir / f"{code}.json"
            have = load(path)
            out = {}
            for k, text in en.items():
                if k in have:
                    out[k] = have[k]
                    continue
                v = date_value(k, code)
                if v is None and isinstance(text, str):
                    hit = index.get(text.strip())
                    if hit:
                        v = liteaura(hit[0], code).get(hit[1])
                if v:
                    out[k] = v
            # Keys the language has and English does not: plural forms English
            # never needs (".zero", ".two", ".few", ".many") and the like.
            for k, v in have.items():
                if k not in out:
                    out[k] = v
            missing = len(en) - len(out)
            report.append(f"{code} {len(out)}/{len(en)}")
            if not a.check and out and out != have:
                path.write_text(json.dumps(out, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
            del missing
        print(f"{cdir}: " + ", ".join(report))


if __name__ == "__main__":
    main()
