#!/usr/bin/env python3
# Writes voice/src/piper_voices.rs: the Piper voices Lite offers, pinned by
# revision, size and SHA-256 on the official source (rhasspy/piper-voices on
# Hugging Face). Run it with `python3 -I voice/native/piper-voices.py` when
# the list or the revision changes; it downloads voices.json and every
# voice's small .onnx.json (the .onnx SHA-256 is the Git LFS object id the
# Hugging Face API reports, so the models themselves are not downloaded).
#
# The choice: for each of Lite's languages a few voices covering the
# qualities (x_low 16 kHz ~20 MB, low 16 kHz, medium 22 kHz ~60 MB, high
# ~110 MB), single speaker where possible. Only voices phonemized by eSpeak NG
# (phoneme_type "espeak"): lite-voice phonemizes with its own eSpeak NG.

import hashlib
import json
import os
import sys
import urllib.parse
import urllib.request

REV = "97f2183611472245675bc257b5849a85ad0e853e"
BASE = "https://huggingface.co/rhasspy/piper-voices"
PICK = """
bg_BG-dimitar-medium
cs_CZ-jirka-low cs_CZ-jirka-medium cs_CZ-kasandra-medium
da_DK-talesyntese-medium
de_DE-eva_k-x_low de_DE-thorsten-low de_DE-thorsten-medium de_DE-kerstin-medium de_DE-thorsten-high
el_GR-rapunzelina-low el_GR-joy-medium
en_US-lessac-low en_US-lessac-medium en_US-amy-medium en_US-ryan-medium en_US-lessac-high
en_GB-alan-low en_GB-alba-medium en_GB-cori-medium
es_MX-ald-x_low es_ES-davefx-medium es_ES-carlfm-medium es_MX-ald-medium es_AR-daniela-high
et_EE-news-medium
fi_FI-harri-low fi_FI-harri-medium
fr_FR-siwis-low fr_FR-gilles-low fr_FR-siwis-medium fr_FR-tom-medium
hu_HU-anna-medium hu_HU-imre-medium
it_IT-riccardo-x_low it_IT-paola-medium it_IT-serena-medium it_IT-serena-high
lv_LV-aivars-medium
nl_BE-nathalie-x_low nl_NL-pim-medium nl_NL-ronnie-medium nl_BE-nathalie-medium
pl_PL-gosia-medium pl_PL-darkman-medium
pt_PT-tugão-medium pt_BR-faber-medium pt_BR-cadu-medium
ro_RO-mihai-medium
ru_RU-irina-medium ru_RU-denis-medium ru_RU-dmitri-medium
sk_SK-lili-medium
sl_SI-artur-medium
sv_SE-lisa-medium sv_SE-nst-medium
uk_UA-lada-x_low uk_UA-lada-medium uk_UA-tetiana-high
""".split()


QUALITY = {"x_low": "XLow", "low": "Low", "medium": "Medium", "high": "High"}


def get(url):
    with urllib.request.urlopen(url) as r:
        return r.read()


def main():
    voices = json.loads(get(f"{BASE}/resolve/{REV}/voices.json"))
    trees = {}
    rows = []
    for key in PICK:
        v = voices[key]
        onnx = next(p for p in v["files"] if p.endswith(".onnx"))
        folder = os.path.dirname(onnx)
        if folder not in trees:
            api = f"https://huggingface.co/api/models/rhasspy/piper-voices/tree/{REV}/{urllib.parse.quote(folder)}"
            trees[folder] = {e["path"]: e for e in json.loads(get(api))}
        lfs = trees[folder][onnx]["lfs"]
        raw = get(f"{BASE}/resolve/{REV}/{urllib.parse.quote(onnx + '.json')}")
        cfg = json.loads(raw)
        if cfg.get("phoneme_type", "espeak") != "espeak":
            sys.exit(f"{key}: phoneme_type {cfg['phoneme_type']} is not eSpeak NG")
        rows.append(
            f'    v("{v["language"]["family"]}", "{key}", "{onnx}", {QUALITY[v["quality"]]}, {cfg["audio"]["sample_rate"]}, '
            f'{v["num_speakers"]}, {lfs["size"]}, "{lfs["oid"]}", {len(raw)}, "{hashlib.sha256(raw).hexdigest()}"),'
        )
        print(key, file=sys.stderr)
    out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src", "piper_voices.rs")
    with open(out, "w", encoding="utf-8") as f:
        f.write("//! The Piper voices Lite offers: written by `voice/native/piper-voices.py`\n")
        f.write("//! (do not edit by hand), pinned to one revision of rhasspy/piper-voices.\n\n")
        f.write("use crate::piper::Quality::{High, Low, Medium, XLow};\n")
        f.write("use crate::piper::{v, PiperVoice};\n\n")
        f.write(f'/// The revision of https://huggingface.co/rhasspy/piper-voices the pins come from.\npub const REVISION: &str = "{REV}";\n\n')
        f.write(f"pub const VOICES: [PiperVoice; {len(rows)}] = [\n")
        f.write("\n".join(rows) + "\n];\n")


if __name__ == "__main__":
    main()
