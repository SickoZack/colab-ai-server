#!/bin/bash
# The downloads page of this version on GitHub, with the packages of build-all.sh and the Windows installer of
# windows-exe.sh: run it last. The notes are the message of the last commit that starts with "Daemon <release>".
set -eo pipefail
cd "$(dirname "$(readlink -f "$0")")"
R="$(node -p "require('./package.json').release")" # beta 1.0.0
N="daemon-${R/ /-}"
OUT="${OUT_DIR:-$(xdg-user-dir DOCUMENTS 2>/dev/null || echo "$HOME/Documents")/Colab AI Server}"
git fetch -q origin main
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || { echo "push the version first"; exit 1; }
FILES=(
  "$OUT/$N-windows-setup.exe#Windows: installer"
  "$OUT/$N-android.apk#Android: APK"
  "$OUT/$N-linux.deb#Linux: package for Debian and Ubuntu"
  "$OUT/$N-linux#Linux: program for the other distributions"
)
for f in "${FILES[@]}"; do
  [ -s "${f%%#*}" ] || { echo "missing: ${f%%#*}"; exit 1; }
  ! grep -qaiF -e "$HOME" -e "$(id -un)" "${f%%#*}" || { echo "STOP: ${f%%#*} holds the folders or the name of who builds"; exit 1; }
done
NOTES="$(git log -1 --grep="^Daemon ${R//./\\.}" --format=%b | sed '/^Co-Authored-By:/d')

## Download

- **Windows** (10 and 11): \`$N-windows-setup.exe\`. It is not signed: if SmartScreen stops it, \"More info\" → \"Run anyway\".
- **Android** (64-bit ARM): \`$N-android.apk\`. Android asks to allow installing from your browser.
- **Linux**: \`$N-linux.deb\` for Debian and Ubuntu; elsewhere \`$N-linux\`, to make executable and run (it needs WebKitGTK 4.1).

You need a Google account that can use Colab, or the key of an API provider. Updating keeps your chats and settings."
gh release create "v${R#* }-${R%% *}" "${FILES[@]}" --target "$(git rev-parse HEAD)" --title "Daemon $R" --latest --notes "$NOTES"
