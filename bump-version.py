#!/usr/bin/env python3
"""Raises the patch number (1.0.0 -> 1.0.1) in package.json, tauri.conf.json and Cargo.toml before every build."""
import json, re, pathlib
root = pathlib.Path(__file__).parent
pkg = json.loads((root / "package.json").read_text())
a, b, c = map(int, pkg["version"].split("."))
new = f"{a}.{b}.{c + 1}"
for f in ["package.json", "src-tauri/tauri.conf.json"]:
    p = root / f
    p.write_text(re.sub(r'"version":\s*"[\d.]+"', f'"version": "{new}"', p.read_text(), count=1))
cargo = root / "src-tauri/Cargo.toml"
cargo.write_text(re.sub(r'(?m)^version = "[\d.]+"', f'version = "{new}"', cargo.read_text(), count=1))
print(new)
