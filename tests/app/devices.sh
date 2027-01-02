#!/bin/sh
# devices.sh <program> <first.js> <second.js>: two devices of the same user (two copies of the real app, each with its own
# data and screen) with a pretend model and a pretend Drive between them. Only with the debug program.
D=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); PORT=$((20000 + $$ % 20000)); OK=0
# the sounds of the app go to an output that is not there: who works at this computer hears nothing
MUTE=$(pactl load-module module-null-sink sink_name=daemon_test_$$ sink_properties=device.description=Test 2>/dev/null) && export PULSE_SINK=daemon_test_$$
trap '[ -n "$MUTE" ] && pactl unload-module "$MUTE"' EXIT
cat > "$T/bus.conf" <<'BUS'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
BUS
python3 "$D/server.py" $PORT 2 & SERVER=$!
python3 "$D/drive.py" $((PORT + 1)) 2> "$T/drive.txt" & DRIVE=$! # an app that closes in the middle of an answer is not an error
one() { # number, script
  mkdir "$T/$1"
  COLAB_AB_DRIVE="http://127.0.0.1:$((PORT + 1))" COLAB_AB_SELFTEST="$T/$1/report.txt" COLAB_AB_PAGE="$(readlink -f "$2")" COLAB_AB_LLM_URL="http://127.0.0.1:$PORT" COLAB_AB_WAIT="${SECONDS_MAX:-80}" \
    timeout "$((${SECONDS_MAX:-80} + 15))" dbus-run-session --config-file="$T/bus.conf" -- kwin_wayland --virtual --width 1300 --height 900 --no-lockscreen \
    --socket "daemon-device-$1-$$" --exit-with-session "env TMPDIR=$T/$1 $(readlink -f "$P")" > "$T/$1/output.txt" 2>&1
}
P="$1"; one 1 "$2" & A=$!; one 2 "$3" & B=$!
wait $A $B
kill $SERVER $DRIVE
for n in 1 2; do
  sed "s/^/[$n] /" "$T/$n/report.txt" 2>/dev/null || tail -20 "$T/$n/output.txt"; echo
  { grep -q '^ok' "$T/$n/report.txt" && ! grep -q '^NO' "$T/$n/report.txt" && ! grep -q panicked "$T/$n/colab-ai-selftest/logs/app.log"; } || OK=1
done
rm -r "$T"; exit $OK
