set -eo pipefail
cd "$(dirname "$(readlink -f "$0")")"
export RUSTC_WRAPPER="$PWD/rustc-no-home.sh"
[ -n "$KEEP" ] || python3 bump-version.py > /dev/null # KEEP=1: the number stays as it is
echo "versione: beta $(node -p "require('./package.json').version")"
curl -fsSL -o src-tauri/assets/modern-web-guidance.zip.new https://codeload.github.com/GoogleChrome/modern-web-guidance/zip/refs/heads/main && mv src-tauri/assets/modern-web-guidance.zip.new src-tauri/assets/modern-web-guidance.zip || echo "guide Chrome: uso la copia già presente"
npx tauri build --bundles deb 2>&1 | tail -4
G=src-tauri/gen/android/gradle.properties
cleanup_gradle(){ sed -i '/^systemProp\./d' "$G"; }
trap cleanup_gradle EXIT
sed -i '/^systemProp\./d' "$G"
if [ -n "${https_proxy:-}" ] && [ -f "${PROXY_CACERTS:-}" ]; then
  H=$(echo "$https_proxy" | sed 's#http://##;s#:.*##')
  P=$(echo "$https_proxy" | sed 's#.*:##')
  cat >> "$G" <<EOT
systemProp.http.proxyHost=$H
systemProp.http.proxyPort=$P
systemProp.https.proxyHost=$H
systemProp.https.proxyPort=$P
systemProp.javax.net.ssl.trustStore=$PROXY_CACERTS
systemProp.javax.net.ssl.trustStorePassword=changeit
EOT
fi
JAVA_HOME=/usr/lib/jvm/java-17-openjdk ANDROID_HOME=$HOME/Android/Sdk ANDROID_NDK_HOME=$HOME/Android/Sdk/ndk/27.2.12479018 NDK_HOME=$HOME/Android/Sdk/ndk/27.2.12479018 npx tauri android build --apk --target aarch64 2>&1 | tail -4
grep -q "Falls.page" src-tauri/gen/android/app/src/main/java/com/colabaiserver/rust/generated/RustWebViewClient.kt || { echo "STOP: the page of the app has nobody to lift it when it falls"; exit 1; }
cleanup_gradle
UNS=$(find src-tauri/gen/android -name "*unsigned.apk" -path "*release*" | head -1)
echo "unsigned: $UNS"
BT=$(ls -d $HOME/Android/Sdk/build-tools/* | tail -1)
mkdir -p dist
# in a folder of its own: in /tmp another user could put a file with the same name in the way
P="$(mktemp -d)"
$BT/zipalign -f -p 4 "$UNS" "$P/aligned.apk"
# the key of the app is kept out of the project, in the folder of DAEMON_KEYS. Phones with Android 12 or older still want the
# first one; the lineage is the proof that the new one takes its place, so nobody has to uninstall. Who does not have them
# signs with the debug key of their own computer.
KEYS="${DAEMON_KEYS:-$HOME/.local/share/daemon-firma}"
if [ -s "$KEYS/daemon.p12" ]; then
  $BT/apksigner sign --lineage "$KEYS/passaggio.lineage" --ks "$KEYS/vecchia-debug.keystore" --ks-pass pass:android \
    --next-signer --ks "$KEYS/daemon.p12" --ks-pass "file:$KEYS/password.txt" --out "$P/signed.apk" "$P/aligned.apk"
else
  echo "APK: signed with the debug key of this computer"
  $BT/apksigner sign --ks ~/.android/debug.keystore --ks-pass pass:android --out "$P/signed.apk" "$P/aligned.apk"
fi
rm -f dist/*.idsig
N="prometio-beta-$(node -p "require('./package.json').version")"
rm -f dist/colab-ai-server-* dist/daemon-* dist/prometio-*
cp src-tauri/target/release/colab-ai-server "dist/$N-linux"
cp "$(ls -t src-tauri/target/release/bundle/deb/*.deb | head -1)" "dist/$N-linux.deb"
mv "$P/signed.apk" "dist/$N-android.apk"
# anyone can download the packages: no folder of this computer and no name of who builds may be in them
unzip -q "dist/$N-android.apk" -d "$P/apk"
mkdir "$P/deb" && (cd "$P/deb" && ar x "$OLDPWD/dist/$N-linux.deb" && for a in *.tar.*; do tar xf "$a"; done)
if grep -rlaiF -e "$HOME" -e "$(pwd -P)" -e "$(id -un)" "dist/$N-linux" "$P/apk" "$P/deb"; then
  echo "STOP: these files hold the folders or the name of who builds"; exit 1
fi
rm -r "$P"
# copy of the packages: OUT_DIR, or "Colab AI Server" in the Documents folder (xdg)
OUT="${OUT_DIR:-$(xdg-user-dir DOCUMENTS 2>/dev/null || echo "$HOME/Documents")/Colab AI Server}"
mkdir -p "$OUT"
cp "dist/$N-"* "$OUT/"
for n in colab-ai-server-rust colab-ai-server; do cp "dist/$N-linux" ~/.local/bin/$n.new && mv ~/.local/bin/$n.new ~/.local/bin/$n; done
ls -la dist
