#!/bin/sh
# run.sh <program> <test.js> [places]: the real app on a screen that does not exist (kwin_wayland), with data of its own
# and a pretend model server. Prints the report; the exit code says if everything is ok. On Windows: windows.yml.
D=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); PORT=$((20000 + $$ % 20000))
# the sounds of the app go to an output that is not there: who works at this computer hears nothing
MUTE=$(pactl load-module module-null-sink sink_name=daemon_test_$$ sink_properties=device.description=Test 2>/dev/null) && export PULSE_SINK=daemon_test_$$
trap '[ -n "$MUTE" ] && pactl unload-module "$MUTE"' EXIT
# a session bus that starts no service: nothing stays open afterwards
cat > "$T/bus.conf" <<'BUS'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
BUS
UPDATE_DIR="$T" python3 "$D/server.py" $PORT "${3:-2}" & SERVER=$!
# talk.js needs the voices, that the app downloads when asked: a folder with "tts" and "asr" in it, already there
[ -n "$VOICES" ] && mkdir -p "$T/colab-ai-selftest" && cp -r "$VOICES/tts" "$VOICES/asr" "$T/colab-ai-selftest/"
# DRIVE=meanwhile: with an account and a pretend Drive too (drive.py)
[ -n "$DRIVE" ] && { python3 "$D/drive.py" $((PORT + 1)) "$DRIVE" 2> /dev/null & DRIVING=$!; export COLAB_AB_DRIVE="http://127.0.0.1:$((PORT + 1))"; }
# kwin does not pass TMPDIR on
COLAB_AB_RELEASES="http://127.0.0.1:$PORT/releases" COLAB_AB_VOICES="http://127.0.0.1:$PORT/voices" COLAB_AB_UPDATE_KEY="$T/key.der" COLAB_AB_UPDATE_EXE="$T/program" \
COLAB_AB_SELFTEST="$T/report.txt" COLAB_AB_PAGE="$(readlink -f "$2")" COLAB_AB_LLM_URL="http://127.0.0.1:$PORT" COLAB_AB_WAIT="${SECONDS_MAX:-90}" \
  timeout "$((${SECONDS_MAX:-90} + 15))" dbus-run-session --config-file="$T/bus.conf" -- kwin_wayland --virtual --width 1300 --height 900 --no-lockscreen \
  --socket "daemon-test-$$" --exit-with-session "env TMPDIR=$T $(readlink -f "$1")" > "$T/output.txt" 2>&1
kill $SERVER $DRIVING
cat "$T/report.txt" 2>/dev/null || tail -20 "$T/output.txt"; echo
grep -q '^ok' "$T/report.txt" && ! grep -q '^NO' "$T/report.txt" && ! grep -q panicked "$T/colab-ai-selftest/logs/app.log"; OK=$?
rm -r "$T"; exit $OK
