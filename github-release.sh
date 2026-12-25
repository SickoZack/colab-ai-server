#!/bin/bash
# The downloads page of this version on GitHub, with the packages of build-all.sh and the Windows installer of
# windows-exe.sh: run it last. The notes are the message of the last commit that starts with "Daemon <version>".
set -eo pipefail
cd "$(dirname "$(readlink -f "$0")")"
V="$(node -p "require('./package.json').version")"
OUT="${OUT_DIR:-$(xdg-user-dir DOCUMENTS 2>/dev/null || echo "$HOME/Documents")/Colab AI Server}"
git fetch -q origin main
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || { echo "push the version first"; exit 1; }
FILES=(
  "$OUT/daemon-alpha-$V-windows-setup.exe#Windows: installer"
  "$OUT/colab-ai-server-alpha-$V-android.apk#Android: APK"
  "$OUT/colab-ai-server-alpha-$V-linux.deb#Linux: package for Debian and Ubuntu"
  "$OUT/colab-ai-server-alpha-$V-linux#Linux: program for the other distributions"
)
for f in "${FILES[@]}"; do
  [ -s "${f%%#*}" ] || { echo "missing: ${f%%#*}"; exit 1; }
  ! grep -qaiF -e "$HOME" -e "$(id -un)" "${f%%#*}" || { echo "STOP: ${f%%#*} holds the folders or the name of who builds"; exit 1; }
done
NOTES="$(git log -1 --grep="^Daemon ${V//./\\.}" --format=%b | sed '/^Co-Authored-By:/d')

## Download

- **Windows** (10 and 11): \`daemon-alpha-$V-windows-setup.exe\`. It is not signed: if SmartScreen stops it, \"More info\" → \"Run anyway\".
- **Android** (64-bit ARM): \`colab-ai-server-alpha-$V-android.apk\`. Android asks to allow installing from your browser.
- **Linux**: \`colab-ai-server-alpha-$V-linux.deb\` for Debian and Ubuntu; elsewhere \`colab-ai-server-alpha-$V-linux\`, to make executable and run (it needs WebKitGTK 4.1).

You need a Google account that can use Colab, or the key of an API provider. Updating keeps your chats and settings."
gh release create "v$V" "${FILES[@]}" --target "$(git rev-parse HEAD)" --title "Daemon $V (alpha)" --latest --notes "$NOTES"
