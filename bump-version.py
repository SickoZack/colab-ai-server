#!/usr/bin/env python3
"""Before every build: raises the last number of the version people see ("release" in package.json, "beta 1.0.0" -> "beta 1.0.1")
and of the one for the systems that install it (package.json, tauri.conf.json, Cargo.toml). They are two because the second may
only go up: the alphas got to 1.0.104, and Android, Windows and Linux take a lower number for an older version.
`--keep`: the numbers stay as they are."""
import json, pathlib, re, sys
root = pathlib.Path(__file__).parent
pkg = json.loads((root / "package.json").read_text())
up = lambda v: re.sub(r"\d+$", lambda n: str(int(n[0]) + 1), v)
new, release = (pkg["version"], pkg["release"]) if "--keep" in sys.argv else (up(pkg["version"]), up(pkg["release"]))
for f in ["package.json", "src-tauri/tauri.conf.json"]:
    p = root / f
    p.write_text(re.sub(r'"version":\s*"[\d.]+"', f'"version": "{new}"', p.read_text(), count=1))
p = root / "package.json"
p.write_text(re.sub(r'"release":\s*"[^"]+"', f'"release": "{release}"', p.read_text(), count=1))
cargo = root / "src-tauri/Cargo.toml"
cargo.write_text(re.sub(r'(?m)^version = "[\d.]+"', f'version = "{new}"', cargo.read_text(), count=1))
print(f"{release} ({new})")
