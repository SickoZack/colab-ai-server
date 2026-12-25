#!/bin/bash
# Puts the Windows installer of this version next to the packages of build-all.sh. GitHub builds it (workflow "Windows")
# when the windows branch is pushed: run this after the push, it waits for the build (about 12 minutes).
set -eo pipefail
cd "$(dirname "$(readlink -f "$0")")"
N="daemon-$(node -p "require('./package.json').release.replace(' ', '-')")"
OUT="${OUT_DIR:-$(xdg-user-dir DOCUMENTS 2>/dev/null || echo "$HOME/Documents")/Colab AI Server}"
EXE="$N-windows-setup.exe"
RUN="$(gh run list --workflow windows.yml --commit "$(git rev-parse HEAD)" --limit 1 --json databaseId --jq '.[0].databaseId // empty')"
[ -n "$RUN" ] || { echo "no Windows build on GitHub for this commit: push it to the windows branch first"; exit 1; }
gh run watch "$RUN" --exit-status --interval 30 > /dev/null || { echo "the Windows build $RUN failed"; exit 1; }
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
gh run download "$RUN" -n windows -D "$TMP"
[ "$(head -c 2 "$TMP/$EXE")" = MZ ] || { echo "$EXE is not in the build $RUN"; exit 1; }
mkdir -p "$OUT"
cp "$TMP/$EXE" "$OUT/"
echo "$OUT/$EXE"
