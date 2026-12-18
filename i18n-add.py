#!/usr/bin/env python3
"""Adds or updates interface translations in dist-ui/i18n-data.js.

Usage: python3 i18n-add.py new.json
new.json: {"Italian text (key, {0} for variable parts)": ["en", "es", "ru", "zh", "ja"], ...}
Keys containing HTML tags (<b>, <small>…) go to the whole-sentence table, the others to the text table.
The placeholders ({0}, {1}…) and the tags of every translation must match the key's.
"""
import json
import re
import sys
from pathlib import Path

DATA = Path(__file__).resolve().parent / "dist-ui" / "i18n-data.js"
LANGS = ["en", "es", "ru", "zh", "ja"]


def load():
    out = {}
    for line in DATA.read_text(encoding="utf-8").splitlines():
        m = re.match(r"window\.(\w+) = (.*);$", line)
        if m:
            out[m.group(1)] = json.loads(m.group(2))
    return out


def table(keys, data):
    return {k: [data[l][i] for l in LANGS] for i, k in enumerate(keys)}


def main():
    new = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    d = load()
    text = table(d["I18N_KEYS"], d["I18N_DATA"])
    html = table(d.get("I18N_HTML_KEYS", []), d.get("I18N_HTML_DATA", {l: [] for l in LANGS}))
    bad = []
    for k, v in new.items():
        k = re.sub(r"\s+", " ", k).strip()
        if len(v) != len(LANGS):
            bad.append((k, "needs 5 translations"))
            continue
        tags = sorted(re.findall(r"<[^>]+>", k))
        ph = sorted(set(re.findall(r"\{\d+\}", k)))
        for x in v:
            if sorted(set(re.findall(r"\{\d+\}", x))) != ph or sorted(re.findall(r"<[^>]+>", x)) != tags:
                bad.append((k, x))
        (html if tags else text)[k] = v
    if bad:
        for b in bad:
            print("MISMATCH:", b)
        sys.exit(1)
    tk, hk = sorted(text), sorted(html)
    lines = [
        "// Generated: Italian UI texts (keys) and their translations. Keys with {0}… are patterns.",
        "window.I18N_KEYS = " + json.dumps(tk, ensure_ascii=False) + ";",
        "window.I18N_DATA = " + json.dumps({l: [text[k][i] for k in tk] for i, l in enumerate(LANGS)}, ensure_ascii=False) + ";",
        "window.I18N_HTML_KEYS = " + json.dumps(hk, ensure_ascii=False) + ";",
        "window.I18N_HTML_DATA = " + json.dumps({l: [html[k][i] for k in hk] for i, l in enumerate(LANGS)}, ensure_ascii=False) + ";",
    ]
    DATA.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{len(tk)} texts, {len(hk)} sentences with tags")


if __name__ == "__main__":
    main()
