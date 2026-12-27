#!/bin/bash
# sign-files.sh <version> <file…>: the list of the files of a version with their prints, signed with the key of the app, as
# github-release.sh puts it in the notes, out of sight. The app installs a new version only if this list is good (see
# src-tauri/src/update.rs). The key stays where it is: openssl reads it there. Without it, nothing is written: who has the app
# is told of the new version, and downloads it by hand.
set -eo pipefail
cd "$(dirname "$(readlink -f "$0")")"
KEYS="${DAEMON_KEYS:-$HOME/.local/share/daemon-firma}"
[ -s "$KEYS/daemon.p12" ] || { echo "no key in DAEMON_KEYS: the new version will not install by itself" >&2; exit 0; }
V="$1"; shift
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
python3 - "$V" "$@" > "$T/list" <<'PY'
import sys, os, json, hashlib
files = {}
for p in sys.argv[2:]:
    with open(p, "rb") as f:
        files[os.path.basename(p)] = {"sha256": hashlib.file_digest(f, "sha256").hexdigest(), "size": os.path.getsize(p)}
sys.stdout.write(json.dumps({"version": sys.argv[1], "files": files}, separators=(",", ":")))
PY
openssl dgst -sha256 -sign "$KEYS/daemon.p12" -passin "file:$KEYS/password.txt" -out "$T/sign" "$T/list"
# with the key that is inside the app: a list that it would refuse is found out here
openssl rsa -RSAPublicKey_in -inform DER -in src-tauri/assets/update-key.der -pubout -out "$T/public.pem" 2>/dev/null
openssl dgst -sha256 -verify "$T/public.pem" -signature "$T/sign" "$T/list" >/dev/null || { echo "STOP: this is not the key the app knows" >&2; exit 1; }
printf '<!-- daemon-update\n%s\n%s\n-->\n' "$(cat "$T/list")" "$(base64 -w0 "$T/sign")"
