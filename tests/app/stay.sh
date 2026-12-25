#!/bin/sh
# stay.sh <program>: the window is closed and the bot goes on, then the app is opened again (one program, the same window), and a
# newer version takes the place of the one that was left behind; then it starts by itself with the computer. A home, a bus and a screen of their own: nothing of the user.
D=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); B=$(readlink -f "$1"); ID=com.colabaiserver.rust
DATA="$T/home/.local/share/$ID"; mkdir -p "$DATA" "$T/home/Documents"
cat > "$T/bus.conf" <<'BUS'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
BUS
cat > "$T/steps.sh" <<'STEPS'
#!/bin/bash
# inside the pretend desktop
say() { echo "$1" >> "$T/report.txt"; }
ok() { if [ "$2" = 1 ]; then say "ok $1"; else say "NO $1 → $3"; fi; }
alive() { pgrep -f "^$B" -u "$(id -u)" | while read -r p; do tr '\0' '\n' < "/proc/$p/environ" 2>/dev/null | grep -qx "HOME=$HOME" && echo "$p"; done; }
# a line of JavaScript inside the window manager; what it prints ends up in output.txt
kwin() { K="k$(date +%N)"; echo "$1" > "$T/$K.js"; I=$(dbus-send --session --print-reply --dest=org.kde.KWin /Scripting org.kde.kwin.Scripting.loadScript "string:$T/$K.js" "string:$K" | awk '/int32/{print $2}'); dbus-send --session --print-reply --dest=org.kde.KWin "/Scripting/Script$I" org.kde.kwin.Script.run > /dev/null; }
windows() { M="W$(date +%N)"; kwin "print('$M=' + workspace.windowList().filter((w) => w.normalWindow).length)"; sleep 0.25; sed -n "s/.*$M=\\([0-9]*\\).*/\\1/p" "$T/output.txt" | tail -1; }
close() { kwin "for (const w of workspace.windowList()) if (w.normalWindow) w.closeWindow()"; }
till() { for _ in $(seq 1 "$1"); do [ "$(eval "$2")" = "$3" ] && return 0; sleep 0.5; done; return 1; }
now() { date +%s%3N; }
"$B" > "$T/app1.txt" 2>&1 &
till 60 'windows' 1; sleep 3
ok "the app opens" "$([ "$(windows)" = 1 ] && echo 1)" "$(windows) windows"
DEV=$(cat "$DATA/device_id.txt")
echo "[{\"id\":\"bot:$DEV\",\"on\":true,\"stay\":true,\"os\":\"linux\",\"updatedAt\":$(now)},{\"id\":\"botTask:1\",\"device\":\"$DEV\",\"title\":\"Bread\",\"what\":\"Buy the bread\",\"remind\":true,\"on\":true,\"when\":{\"at\":$(($(now) + 6000))},\"updatedAt\":$(now)}]" > "$DATA/prefs.json"
P=$(alive | head -1)
close # as the X of the window does
till 20 'windows' 0
ok "the X takes the window away, the program stays" "$([ "$(windows)" = 0 ] && [ "$(alive | wc -l)" = 1 ] && echo 1)" "$(windows) windows, programs: $(alive | tr '\n' ' ')"
till 40 'grep -c "Buy the bread" "$DATA/bot_chat.json" 2>/dev/null' 1
ok "without a window the bot does its work" "$(grep -q 'Buy the bread' "$DATA/bot_chat.json" 2>/dev/null && echo 1)" "$(ls "$DATA")"
"$B" > "$T/app2.txt" 2>&1; R=$?
till 20 'windows' 1
ok "opened again: the same program shows its window" "$([ "$(windows)" = 1 ] && [ "$(alive)" = "$P" ] && echo 1)" "$(windows) windows, programs: $(alive | tr '\n' ' ') before $P, exit $R"
close; till 20 'windows' 0
# a newer version: the old one says goodbye and opens it
echo 9.9.9 > "$DATA/opened_version.txt"; dbus-send --session --type=method_call --dest="$ID.SingleInstance" "/com/colabaiserver/rust/SingleInstance" org.SingleInstance.DBus.ExecuteCallback array:string:"$B" string:/ >> "$T/output.txt" 2>&1
till 40 'alive | grep -vc "^$P$"' 1; till 40 'windows' 1
ok "a newer version takes its place" "$([ "$(alive | wc -l)" = 1 ] && [ "$(alive)" != "$P" ] && [ "$(windows)" = 1 ] && echo 1)" "programs: $(alive | tr '\n' ' ') before $P, $(windows) windows"
for p in $(alive); do kill "$p"; done
till 20 'alive | wc -l' 0
# started with the computer
"$B" --hidden > "$T/app3.txt" 2>&1 &
till 30 'alive | wc -l' 1; sleep 5
ok "started by the system it has no window" "$([ "$(windows)" = 0 ] && [ "$(alive | wc -l)" = 1 ] && echo 1)" "$(windows) windows, programs: $(alive | tr '\n' ' ')"
"$B" > "$T/app4.txt" 2>&1; till 20 'windows' 1
ok "and the user finds it there" "$([ "$(windows)" = 1 ] && [ "$(alive | wc -l)" = 1 ] && echo 1)" "$(windows) windows, programs: $(alive | tr '\n' ' ')"
for p in $(alive); do kill "$p"; done
STEPS
export T B D DATA ID
env QT_FORCE_STDERR_LOGGING=1 QT_LOGGING_RULES="js.debug=true;kwin_scripting.debug=true" HOME="$T/home" XDG_DATA_HOME="$T/home/.local/share" XDG_CONFIG_HOME="$T/home/.config" XDG_CACHE_HOME="$T/home/.cache" \
  timeout 100 dbus-run-session --config-file="$T/bus.conf" -- kwin_wayland --virtual --width 1200 --height 800 --no-lockscreen --socket "daemon-stay-$$" \
  --exit-with-session "env T=$T B=$B D=$D DATA=$DATA ID=$ID bash $T/steps.sh" > "$T/output.txt" 2>&1
cat "$T/report.txt" 2>/dev/null; grep -q '^ok' "$T/report.txt" && ! grep -q '^NO' "$T/report.txt"; OK=$?
[ $OK = 0 ] || tail -15 "$T/output.txt"
rm -r "$T"; exit $OK
