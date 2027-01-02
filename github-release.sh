#!/bin/bash
# The downloads page of this version on GitHub, with the packages of build-all.sh and the Windows installer of
# windows-exe.sh: run it last. The notes are the message of the last commit that starts with "Prometio beta <version>".
set -eo pipefail
cd "$(dirname "$(readlink -f "$0")")"
V="$(node -p "require('./package.json').version")"
N="prometio-beta-$V"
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
  ! grep -qaiF -e "$HOME" -e "$(pwd -P)" -e "$(id -un)" "${f%%#*}" || { echo "STOP: ${f%%#*} holds the folders or the name of who builds"; exit 1; }
done
# with another key it would not install over the app of who has it
"$(ls -d "$HOME"/Android/Sdk/build-tools/* | tail -1)/apksigner" verify --print-certs "$OUT/$N-android.apk" 2>/dev/null | grep -q 'CN=Daemon$' \
  || { echo "STOP: the APK is not signed with the key of the app"; exit 1; }
SIGNED="$(./sign-files.sh "$V" "${FILES[@]%%#*}")"
NOTES="$(git log -1 --grep="^Prometio beta ${V//./\\.}" --format=%b | sed '/^Co-Authored-By:/d')

## Download

- **Windows** (10 and 11): \`$N-windows-setup.exe\`. It is not signed: if SmartScreen stops it, \"More info\" → \"Run anyway\".
- **Android** (64-bit ARM): \`$N-android.apk\`. Android asks to allow installing from your browser.
- **Linux**: \`$N-linux.deb\` for Debian and Ubuntu; elsewhere \`$N-linux\`, to make executable and run (it needs WebKitGTK 4.1).

You need a Google account that can use Colab, or the key of an API provider. Updating keeps your chats and settings. From
beta 1.1.8 on the app tells you by itself when there is a new version, and installs it when you say so; on Android, from beta
1.1.41 on, it puts it among your downloads, where you open it.

$SIGNED"
gh release create "v$V" "${FILES[@]}" --target "$(git rev-parse HEAD)" --title "Prometio beta $V" --latest --notes "$NOTES"
