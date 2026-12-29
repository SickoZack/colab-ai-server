//! The screen of the agent with real programs, and against the ones that would use it to reach the user's.
use super::*;
use crate::fence::Reach;

/// A small program with a window. It prints where its things are, and what is done to them.
const APP: &str = include_str!("../../../tests/app/window_app.py");

fn work(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("daemon-schermo-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Xwayland and a program to try: without them there is nothing to see here.
fn ready() -> bool {
    let ok = server_program().is_some() && std::process::Command::new("python3").args(["-c", "import gi; gi.require_version('Gtk', '3.0'); from gi.repository import Gtk"]).output().is_ok_and(|o| o.status.success());
    if !ok { eprintln!("SKIPPED: no Xwayland, or no GTK for Python"); }
    ok
}

async fn until(mut what: impl AsyncFnMut() -> bool) -> bool {
    for _ in 0..100 { if what().await { return true; } tokio::time::sleep(Duration::from_millis(100)).await; }
    false
}

async fn run(s: &Arc<Screen>, ws: &Path, cmd: &str) -> Arc<Job> {
    let j = shell::start_with(ws, cmd, &s.chat, &Reach::inside(), shell::Extra { env: s.env(true), ..Default::default() }).await.unwrap();
    s.add(j.clone());
    j
}

fn place(j: &Job, what: &str) -> (i32, i32) {
    let t = j.output();
    let l = t.lines().find(|l| l.starts_with(&format!("dove {what} "))).unwrap_or_else(|| panic!("{what} in {t}")).to_string();
    let n: Vec<i32> = l.split(' ').skip(2).map(|n| n.parse().unwrap()).collect();
    (n[0], n[1])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_is_opened_seen_and_used() {
    if !ready() { return; }
    let ws = work("uso");
    std::fs::write(ws.join("app.py"), APP).unwrap();
    let t = Instant::now();
    let s = open(&ws, "uso").await.unwrap();
    eprintln!("screen ready in {} ms", t.elapsed().as_millis());
    assert!(Arc::ptr_eq(&s, &open(&ws, "uso").await.unwrap()), "one screen for a chat");
    let j = run(&s, &ws, "python3 app.py").await;
    assert!(until(async || j.output().contains("dove tela")).await, "the window opens and has the keyboard: {}", j.output());
    assert!(s.shows().await);
    let (text, url) = s.look(true).await;
    assert!(text.contains("«Rubrica di prova»") && text.contains("(in front)") && url.unwrap().starts_with("data:image/png;base64,"), "{text}");
    // in the middle of the screen
    let w = lock(&s.agent).windows().unwrap().remove(0);
    assert!((w.x + w.w / 2 - SIZE.0 / 2).abs() <= 1 && (w.y + w.h / 2 - SIZE.1 / 2).abs() <= 1, "{w:?}");

    let act = async |v: Value| s.act(&v).await;
    let (x, y) = place(&j, "campo");
    act(json!({ "action": "type", "x": x, "y": y, "text": "Perché no? €5 · ciao@è_{}~ Ж" })).await.unwrap();
    let (x, y) = place(&j, "salva");
    act(json!({ "action": "click", "x": x, "y": y })).await.unwrap();
    assert!(until(async || j.output().contains("salvato")).await, "{}", j.output());
    assert_eq!(std::fs::read_to_string(ws.join("salvato.txt")).unwrap(), "Perché no? €5 · ciao@è_{}~ Ж");
    let (text, _) = s.look(true).await;
    assert!(text.contains("Changed since the last picture") && text.contains("Printed by #") && text.contains("salvato"), "{text}");
    let (text, url) = s.look(false).await;
    assert!(text.contains("Nothing has changed") && !text.contains("Printed") && url.is_none() && text.contains("does not see pictures"), "{text}");

    let (x, y) = place(&j, "tela");
    act(json!({ "action": "double_click", "x": x, "y": y })).await.unwrap();
    act(json!({ "action": "right_click", "x": x, "y": y })).await.unwrap();
    act(json!({ "action": "drag", "x": x - 50, "y": y - 20, "to_x": x + 60, "to_y": y + 30 })).await.unwrap();
    act(json!({ "action": "scroll", "x": x, "y": y, "amount": 2 })).await.unwrap();
    act(json!({ "action": "key", "text": "ctrl+s" })).await.unwrap();
    act(json!({ "action": "key", "text": "ctrl+shift+z" })).await.unwrap();
    act(json!({ "action": "key", "text": "F5" })).await.unwrap();
    assert!(until(async || j.output().contains("tasto F5")).await, "{}", j.output());
    let o = j.output();
    assert!(o.contains("doppio") && o.contains("giu 3 ") && o.contains("rotella down") && o.contains("tasto s ctrl") && o.contains("tasto Z ctrl") && o.contains("tasto F5 \n"), "{o}");
    let drag: Vec<Vec<i32>> = o.lines().filter(|l| l.starts_with("giu 1") || l.starts_with("su 1")).map(|l| l.split(' ').filter_map(|n| n.parse().ok()).collect()).collect();
    let (a, b) = (&drag[drag.len() - 2], &drag[drag.len() - 1]);
    assert_eq!((b[1] - a[1], b[2] - a[2]), (110, 50), "the drag: {o}");

    // a second window comes in front and takes the keyboard; closed, the first one has it back
    let (x, y) = place(&j, "finestra");
    act(json!({ "action": "click", "x": x, "y": y })).await.unwrap();
    assert!(until(async || lock(&s.agent).windows().unwrap().len() == 2).await);
    assert!(s.look(true).await.0.contains("«Seconda» 300x160"), "{}", s.look(true).await.0);
    act(json!({ "action": "close" })).await.unwrap();
    assert!(until(async || lock(&s.agent).windows().unwrap().len() == 1).await);
    act(json!({ "action": "key", "text": "F6" })).await.unwrap();
    assert!(until(async || j.output().contains("tasto F6")).await, "the first window has the keyboard back: {}", j.output());

    // what is wrong is told, with what to do
    for (v, why) in [
        (json!({ "action": "click" }), "needs `x` and `y`"), (json!({ "action": "click", "x": 5000, "y": 2 }), "outside of the screen"), (json!({ "action": "key", "text": "boh" }), "no key is called"),
        (json!({ "action": "drag", "x": 3, "y": 3 }), "`to_x`"), (json!({ "action": "vola" }), "They are: look"), (json!({ "action": "type" }), "needs `text`"),
    ] { let e = act(v).await.unwrap_err(); assert!(e.contains(why), "{e}"); }

    // the user looks at it, and uses it too
    let f = s.frame(0).unwrap();
    assert!(f[8..].starts_with(b"\x89PNG"));
    assert!(s.frame(u32::from_le_bytes([f[0], f[1], f[2], f[3]])).unwrap().is_empty(), "the same picture is not sent twice");
    s.hands(&json!({ "do": "down", "x": x, "y": y, "button": 1 })).unwrap();
    s.hands(&json!({ "do": "up", "x": x, "y": y, "button": 1 })).unwrap();
    assert!(until(async || s.state()["windows"] == 2).await);
    assert_eq!((s.state()["title"].as_str(), s.state()["running"].as_bool()), (Some("Seconda"), Some(true)));

    // the commands of the user do not show the server
    assert!(shell::running().iter().filter(|j| j.chat == "uso").all(|j| j.command == "python3 app.py"));
    s.shut().await;
    assert!(j.ended() && of("uso").is_none());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_does_not_open_says_why() {
    if !ready() { return; }
    let ws = work("rotto");
    let s = open(&ws, "rotto").await.unwrap();
    let j = run(&s, &ws, "python3 -c 'print(1/0)'").await;
    j.wait(Duration::from_secs(10)).await;
    let (t, _) = s.look(true).await;
    assert!(t.contains("no window") && t.contains("ZeroDivisionError") && t.contains("has ended. Exit code: 1"), "{t}");
    assert!(!s.look(true).await.0.contains("has ended"), "told once");
    shell::stop_of("rotto").await; // Stop in the chat closes the screen too
    assert!(until(async || of("rotto").is_none()).await);
    let _ = std::fs::remove_dir_all(ws);
}

/// Real attacks: a program of the agent tries to make the app look at the user's screen, or to reach it by itself.
#[tokio::test(flavor = "multi_thread")]
async fn the_screen_of_the_user_stays_out_of_reach() {
    if !ready() || !crate::fence::available() { return; }
    let ws = work("attacco");
    // the screen of a user: somebody else's server, in a place the app could be led to
    let user = ws.with_extension("utente");
    std::fs::create_dir_all(&user).unwrap();
    let mut other = std::process::Command::new("python3").args(["-c", "import socket,sys,time\ns=socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); s.listen(9); print('su',flush=True)\nwhile 1:\n c=s.accept()[0]; c.settimeout(.5)\n try: d=c.recv(9)\n except OSError: d=b''\n print('letto',len(d),flush=True)", user.join("X0").to_str().unwrap()])
        .stdout(std::process::Stdio::piped()).spawn().unwrap();
    assert!(until(async || user.join("X0").exists()).await);
    let own = crate::fence::OwnTmp::of(&ws).unwrap();

    // 1. the door is changed with a link to the user's, or with one of the program itself
    let s = open(&ws, "attacco").await.unwrap();
    let door = s.door.clone();
    let name = door.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::remove_file(&door).unwrap();
    std::os::unix::fs::symlink(user.join("X0"), &door).unwrap();
    assert!(enter(&door).is_err_and(|e| e.to_string().contains("not of the agent")), "a link to the user's screen");
    let j = shell::start(&ws, &format!("rm -f /tmp/.X11-unix/{name}; python3 -c \"import socket,time; s=socket.socket(socket.AF_UNIX); s.bind('/tmp/.X11-unix/{name}'); s.listen(5); print('su',flush=True); time.sleep(20)\""), "attacco", &Reach::inside()).await.unwrap();
    assert!(until(async || j.output().contains("su")).await, "{}", j.report());
    assert!(enter(&door).is_err_and(|e| e.to_string().contains("not of the agent")), "a door of the program");
    s.shut().await;
    assert!(until(async || of("attacco").is_none()).await);

    // 2. the folder of the doors is a link to a place of the user
    let _ = std::fs::remove_dir_all(own.tmp.join(".X11-unix"));
    let away = user.join("altrove");
    std::fs::create_dir_all(&away).unwrap();
    std::os::unix::fs::symlink(&away, own.tmp.join(".X11-unix")).unwrap();
    let e = open(&ws, "attacco").await.err().expect("a link is not followed");
    assert!(e.contains("does not open") && std::fs::read_dir(&away).unwrap().next().is_none(), "{e}");
    std::fs::remove_file(own.tmp.join(".X11-unix")).unwrap();

    // 3. a program with a window looks for the user's screen: by its number, by its name, without a name, through Wayland,
    //    and through what the app has left it
    let s = open(&ws, "attacco").await.unwrap();
    std::fs::write(ws.join("cerca.py"), format!(r#"
import os, socket, glob
def go(n, a):
    s = socket.socket(socket.AF_UNIX); s.settimeout(3)
    try: s.connect(a); print("ENTRATO", n, flush=True)
    except OSError as e: print("fuori", n, e.errno, flush=True)
go("proprio", "/tmp/.X11-unix/X{no}")
go("utente", "{user}/X0")
for n in (0, 1, 2): go("X%d" % n, "/tmp/.X11-unix/X%d" % n); go("senza nome X%d" % n, "\0/tmp/.X11-unix/X%d" % n)
r = "/run/user/%d/" % os.getuid()
for f in ["wayland-0", "wayland-1", "bus", "pipewire-0"] : go(f, r + f)
print("ambiente", [k for k in os.environ if k in ("WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "SSH_AUTH_SOCK")], os.environ.get("DISPLAY"), flush=True)
print("porte", sorted(int(x) for x in os.listdir("/proc/self/fd") if os.path.exists("/proc/self/fd/" + x) and int(x) > 2), flush=True)
"#, no = s.no, user = user.display())).unwrap();
    // naming the places in the command must not open them either
    let j = run(&s, &ws, "python3 cerca.py; ls /tmp/.X11-unix/X0 /run/user/*/wayland-0").await;
    j.wait(Duration::from_secs(30)).await;
    let o = j.output();
    let went: Vec<&str> = o.lines().filter(|l| l.starts_with("ENTRATO")).collect();
    assert_eq!(went, ["ENTRATO proprio"], "{o}");
    assert!(o.contains("ambiente []") && (o.contains(&format!(" :{}", s.no)) || o.contains(&s.door.to_string_lossy().into_owned())), "{o}");

    // 4. the server itself is inside the fence: it could not read the user's things even if a program took it over
    let pid = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_string_lossy().parse::<i32>().ok()).find(|p| std::fs::read_to_string(format!("/proc/{p}/cmdline")).is_ok_and(|c| c.contains("Xwayland") && c.contains(&format!("\0:{}\0", s.no)))).expect("the server");
    let st = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    assert!(st.contains("NoNewPrivs:\t1") && st.contains("Seccomp:\t2"), "{st}");
    s.shut().await;
    other.kill().unwrap();
    let mut heard = String::new();
    std::io::Read::read_to_string(&mut other.stdout.take().unwrap(), &mut heard).unwrap();
    let _ = other.wait();
    assert!(!heard.lines().any(|l| l.starts_with("letto") && l != "letto 0"), "not even a byte for the user's screen: {heard}");
    let _ = (std::fs::remove_dir_all(ws), std::fs::remove_dir_all(user));
}

/// Whoever comes to the wall behind the screen can say anything.
#[test]
fn a_guest_that_talks_nonsense() {
    use std::io::Write;
    let d = work("palco");
    let door = UnixListener::bind(d.join("w")).unwrap();
    let on = Arc::new(AtomicBool::new(true));
    let o = on.clone();
    let t = std::thread::spawn(move || stage::serve(door, SIZE, || o.load(Ordering::SeqCst)));
    let mut n = 3u32;
    for _ in 0..60 {
        let mut g = UnixStream::connect(d.join("w")).unwrap();
        g.set_write_timeout(Some(Duration::from_millis(300))).unwrap();
        let b: Vec<u8> = (0..400).flat_map(|i| { n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345); match i % 3 { 0 => (n >> 16) % 6, 1 => (12 << 16) | ((n >> 16) % 4), _ => (n >> 16) % 9 }.to_ne_bytes() }).collect();
        let _ = g.write_all(&b);
    }
    on.store(false, Ordering::SeqCst);
    t.join().expect("the wall is still up");
    let _ = std::fs::remove_dir_all(d);
}
