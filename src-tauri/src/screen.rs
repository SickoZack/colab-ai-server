//! A screen for the agent alone, where it opens the programs with a window that it makes, looks at them and uses them. The
//! screen of the user, their mouse and their keyboard are never touched: the programs do not even know they are there.
//!
//! The screen is an X server without a monitor (Xwayland, drawing on `stage.rs`), started like any command of the agent,
//! inside the same fence. Its door is a socket that the app itself has opened: when the app goes in, the system says who
//! opened the door it has knocked at, so a program of the agent cannot put there the door of the user's screen.
mod stage;
mod x11;

use crate::shell::{self, Job};
use serde_json::{json, Value};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use x11::{Shot, X};

pub const SIZE: (i32, i32) = (1280, 800);
pub const TOOL: &str = "use_window";
/// It stays open for a moment after the last program has gone: another one may be about to come.
const IDLE: Duration = Duration::from_secs(20);
/// Until the picture stands still, no longer than this: some programs always move.
const STILL: Duration = Duration::from_millis(1800);

pub struct Screen {
    chat: String,
    no: u32,
    server: Arc<Job>,
    /// The hands of the agent, and those of the user who looks at it in the panel: neither waits for the other
    agent: Mutex<X>,
    user: Mutex<X>,
    on: Arc<AtomicBool>,
    door: PathBuf,
    wall: PathBuf,
    programs: Mutex<Vec<(Arc<Job>, usize)>>,
    /// The last picture the agent has been told about, and where its mouse is
    last: Mutex<Option<Shot>>,
    mouse: Mutex<(i32, i32)>,
}

static SCREENS: Mutex<Vec<Arc<Screen>>> = Mutex::new(Vec::new());
static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static NEXT: AtomicU32 = AtomicU32::new(20);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

fn server_program() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).chain([PathBuf::from("/usr/bin")]).map(|d| d.join("Xwayland")).find(|p| p.is_file())
}

/// A folder of the agent's `/tmp`, held by hand: one that is a link, or that becomes one, is not followed.
fn folder(at: &Path) -> std::io::Result<OwnedFd> {
    use std::os::unix::ffi::OsStrExt;
    let _ = std::fs::create_dir(at);
    let c = std::ffi::CString::new(at.as_os_str().as_bytes())?;
    // SAFETY: a valid text, and a new file of ours
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 { return Err(std::io::Error::last_os_error()); }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn door_in(dir: &OwnedFd, name: &str) -> std::io::Result<UnixListener> {
    let at = PathBuf::from(format!("/proc/self/fd/{}/{name}", dir.as_raw_fd()));
    let _ = std::fs::remove_file(&at);
    UnixListener::bind(at)
}

/// Knocks at a door, and goes in only if this app has opened it.
fn enter(door: &Path) -> std::io::Result<X> {
    let s = UnixStream::connect(door)?;
    let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut n = std::mem::size_of_val(&who) as libc::socklen_t;
    // SAFETY: the buffer and its size go together
    let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut who as *mut _ as *mut _, &mut n) };
    if r != 0 || who.pid as u32 != std::process::id() { return Err(std::io::Error::other("this door is not of the agent")); }
    X::enter(s)
}

/// The screen of a chat, if it is on.
pub fn of(chat: &str) -> Option<Arc<Screen>> { lock(&SCREENS).iter().find(|s| s.chat == chat && s.alive()).cloned() }

/// The ones that are on, for the panel.
pub fn all() -> Vec<Value> {
    let l: Vec<Arc<Screen>> = lock(&SCREENS).iter().filter(|s| s.alive()).cloned().collect();
    l.iter().map(|s| s.state()).collect()
}

/// The screen of a chat: the one that is on, or a new one.
pub async fn open(ws: &Path, chat: &str) -> Result<Arc<Screen>, String> {
    let _one = OPENING.lock().await;
    if let Some(s) = of(chat) { return Ok(s); }
    let program = server_program().ok_or("Error: this computer has no Xwayland, which makes the screen of the agent. Tell the user to install it: `xorg-xwayland` on Arch, `xwayland` on Debian and Ubuntu, `xorg-x11-server-Xwayland` on Fedora.")?;
    let no = |e: std::io::Error| format!("Error: the screen of the agent does not open ({e}).");
    let own = crate::fence::OwnTmp::of(ws).map_err(no)?;
    let (doors, back) = (own.tmp.join(".X11-unix"), own.tmp.join(".daemon-screen"));
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let (dir, dir2) = (folder(&doors).map_err(no)?, folder(&back).map_err(no)?);
    let (door, wall) = (door_in(&dir, &format!("X{n}")).map_err(no)?, door_in(&dir2, &format!("w{n}")).map_err(no)?);
    let on = Arc::new(AtomicBool::new(true));
    let o = on.clone();
    std::thread::Builder::new().name("daemon-stage".into()).spawn(move || stage::serve(wall, SIZE, || o.load(Ordering::SeqCst))).map_err(no)?;
    let fenced = crate::fence::available();
    let reach = if fenced { crate::fence::Reach::inside() } else { crate::fence::Reach::Free };
    let seen = |p: &Path| if fenced && crate::fence::room() { Path::new("/tmp").join(p.strip_prefix(&own.tmp).unwrap_or(p)) } else { p.to_path_buf() };
    let cmd = format!("exec '{}' :{n} -listenfd {} -geometry {}x{} -noreset -nolisten tcp -shm", program.display(), door.as_raw_fd(), SIZE.0, SIZE.1);
    let env = vec![("WAYLAND_DISPLAY".into(), seen(&back.join(format!("w{n}"))).to_string_lossy().into_owned()), ("XDG_RUNTIME_DIR".into(), seen(&back).to_string_lossy().into_owned())];
    let started = shell::start_with(ws, &cmd, chat, &reach, shell::Extra { env, door: Some(door.as_raw_fd()), hidden: true }).await;
    drop(door); // from here on only the server has it: when it goes, nobody waits at a door that nobody opens
    let door = doors.join(format!("X{n}"));
    let wall_path = back.join(format!("w{n}"));
    let made = async {
        let server = started?;
        let (d, o) = (door.clone(), on.clone());
        let x = tokio::task::spawn_blocking(move || -> std::io::Result<(X, X)> {
            let (manager, agent, user) = (enter(&d)?, enter(&d)?, enter(&d)?);
            std::thread::Builder::new().name("daemon-windows".into()).spawn(move || { let _ = manager.manage(&o); })?;
            Ok((agent, user))
        }).await.map_err(|e| e.to_string());
        match x {
            Ok(Ok((agent, user))) => Ok(Arc::new(Screen { chat: chat.into(), no: n, server, agent: Mutex::new(agent), user: Mutex::new(user), on: on.clone(), door: door.clone(), wall: wall_path.clone(), programs: Mutex::default(), last: Mutex::default(), mouse: Mutex::new((SIZE.0 / 2, SIZE.1 / 2)) })),
            r => {
                server.stop().await;
                Err(format!("Error: the screen of the agent does not open ({}).\n{}", r.map_or_else(|e| e, |r| r.map_or_else(|e| e.to_string(), |_| String::new())), server.output().trim()))
            }
        }
    }.await;
    match made {
        Ok(s) => {
            lock(&SCREENS).push(s.clone());
            tokio::spawn(s.clone().keep());
            Ok(s)
        }
        Err(e) => {
            on.store(false, Ordering::SeqCst);
            let _ = std::fs::remove_file(&door);
            let _ = std::fs::remove_file(&wall_path);
            Err(e)
        }
    }
}

impl Screen {
    fn alive(&self) -> bool { self.on.load(Ordering::SeqCst) && !self.server.ended() }

    /// Closes the screen when its programs have gone.
    async fn keep(self: Arc<Self>) {
        let mut empty = Instant::now();
        while self.alive() && empty.elapsed() < IDLE {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            if lock(&self.programs).iter().any(|p| p.0.alive()) { empty = Instant::now(); }
        }
        self.on.store(false, Ordering::SeqCst);
        self.server.stop().await;
        let _ = std::fs::remove_file(&self.door);
        let _ = std::fs::remove_file(&self.wall);
        lock(&SCREENS).retain(|s| s.no != self.no);
    }

    /// What a program needs to know to open its windows here and nowhere else.
    pub fn env(&self, fenced: bool) -> Vec<(String, String)> {
        let here = if fenced && crate::fence::room() { format!(":{}", self.no) } else { self.door.to_string_lossy().into_owned() };
        let mut v: Vec<(String, String)> = vec![("DISPLAY".into(), here)];
        v.extend([
            ("GDK_BACKEND", "x11"), ("QT_QPA_PLATFORM", "xcb"), ("SDL_VIDEODRIVER", "x11"), ("SDL_VIDEO_DRIVER", "x11"), ("WINIT_UNIX_BACKEND", "x11"), ("ELECTRON_OZONE_PLATFORM_HINT", "x11"),
            ("XDG_SESSION_TYPE", "x11"), ("MOZ_ENABLE_WAYLAND", "0"), ("_JAVA_AWT_WM_NONREPARENTING", "1"), ("NO_AT_BRIDGE", "1"), ("GTK_A11Y", "none"), ("WEBKIT_DISABLE_DMABUF_RENDERER", "1"),
            // gone: these lead to the user's
            ("WAYLAND_DISPLAY", ""), ("WAYLAND_SOCKET", ""), ("XAUTHORITY", ""),
        ].map(|(k, x)| (k.to_string(), x.to_string())));
        v
    }

    pub fn add(&self, job: Arc<Job>) { lock(&self.programs).push((job, 0)); }
    /// The model has read what this one has printed until now, and how it has ended.
    pub fn known(&self, job: &Arc<Job>) {
        for p in lock(&self.programs).iter_mut().filter(|p| Arc::ptr_eq(&p.0, job)) { p.1 = job.output().chars().count(); }
        if job.ended() { job.told.store(true, Ordering::SeqCst); }
    }

    async fn with<T: Send + 'static>(self: &Arc<Self>, work: impl FnOnce(&Screen, &mut X) -> std::io::Result<T> + Send + 'static) -> Result<T, String> {
        let s = self.clone();
        tokio::task::spawn_blocking(move || work(&s, &mut lock(&s.agent))).await.map_err(|e| e.to_string())?.map_err(|e| format!("Error: the screen does not answer ({e})."))
    }

    /// Is there a window, with something in it?
    pub async fn shows(self: &Arc<Self>) -> bool {
        self.with(|_, x| Ok(!x.windows()?.is_empty() && !x.shot()?.blank())).await.unwrap_or(false)
    }

    /// What is on the screen: in words, and the picture for who can see it.
    pub async fn look(self: &Arc<Self>, sees: bool) -> (String, Option<String>) {
        let seen = self.with(|s, x| {
            let end = Instant::now() + STILL;
            let mut shot = x.shot()?;
            loop {
                std::thread::sleep(Duration::from_millis(130));
                let new = x.shot()?;
                let still = new.rgb == shot.rgb;
                shot = new;
                if still || Instant::now() > end { break; }
            }
            let (list, url) = (x.windows()?, shot.png().map(|p| data_url(&p)).map_err(std::io::Error::other)?);
            let old = lock(&s.last).replace(shot);
            let new = lock(&s.last);
            let what = match (&old, new.as_ref().and_then(|n| old.as_ref().and_then(|o| n.changed(o)))) {
                (None, _) => String::new(),
                (_, None) => " Nothing has changed since the last picture.".into(),
                (_, Some((much, [x, y, w, h]))) => format!(" Changed since the last picture: {much:.1}% of the screen, inside {w}x{h} at {x},{y}."),
            };
            Ok((list, what, url))
        }).await;
        let (list, what, url) = match seen { Ok(s) => s, Err(e) => return (format!("{e}{}", self.said()), None) };
        let front = list.iter().rposition(|w| !w.loose);
        let names: Vec<String> = list.iter().enumerate().rev().map(|(i, w)| {
            let title = if w.title.is_empty() { if w.loose { "a menu or a hint".into() } else { "a window without a title".into() } } else { format!("«{}»", w.title) };
            format!("{title} {}x{} at {},{}{}", w.w, w.h, w.x, w.y, if Some(i) == front { " (in front)" } else { "" })
        }).collect();
        let mut t = format!("On your screen, {}x{}: {}.{what}", SIZE.0, SIZE.1, if names.is_empty() { "no window".to_string() } else { names.join("; ") });
        if !sees { t.push_str(" (This model does not see pictures: go by the titles, by what the program prints and by what changes, and tell the user that you have not seen how it looks.)"); }
        t.push_str(&self.said());
        (t, sees.then_some(url))
    }

    /// What the programs have printed since the last time, and which ones have ended.
    fn said(&self) -> String {
        let mut out = String::new();
        for (j, read) in lock(&self.programs).iter_mut() {
            let t = j.output();
            let n = t.chars().count();
            if n > *read {
                let new: String = t.chars().skip((*read).max(n.saturating_sub(1500))).collect();
                if !new.trim().is_empty() { out.push_str(&format!("\nPrinted by #{}:\n{}", j.id, new.trim_end())); }
                *read = n;
            }
            if j.ended() && !j.told.swap(true, Ordering::SeqCst) { out.push_str(&format!("\nThe program #{} has ended. {}", j.id, j.report().lines().next().unwrap_or(""))); }
        }
        out
    }

    /// `use_window`. What was done, in Italian for the user, or why not, for the model.
    pub async fn act(self: &Arc<Self>, args: &Value) -> Result<(), String> {
        let n = |k: &str| args.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))).map(|n| n.round() as i32);
        let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("look").to_string();
        let inside = |x: i32, y: i32| (0..SIZE.0).contains(&x) && (0..SIZE.1).contains(&y);
        let at = match (n("x"), n("y")) {
            (Some(x), Some(y)) if inside(x, y) => Some((x, y)),
            (Some(x), Some(y)) => return Err(format!("Error: {x},{y} is outside of the screen, which is {}x{}.", SIZE.0, SIZE.1)),
            _ => None,
        };
        let need = || at.ok_or_else(|| format!("Error: `{action}` needs `x` and `y`, in pixels of the picture."));
        let hand = |p: (i32, i32)| *lock(&self.mouse) = p;
        match action.as_str() {
            "look" => tokio::time::sleep(Duration::from_secs(n("amount").unwrap_or(0).clamp(0, 60) as u64)).await,
            "click" | "double_click" | "right_click" => {
                let (p, a) = (need()?, action.clone());
                hand(p);
                self.with(move |_, x| x.click(p.0, p.1, if a == "right_click" { 3 } else { 1 }, if a == "double_click" { 2 } else { 1 })).await?;
            }
            "move" => { let p = need()?; hand(p); self.with(move |_, x| { x.point(p.0, p.1)?; x.sync() }).await?; }
            "drag" => {
                let (p, q) = (need()?, (n("to_x"), n("to_y")));
                let (Some(a), Some(b)) = q else { return Err("Error: `drag` needs `to_x` and `to_y` too.".into()) };
                if !inside(a, b) { return Err(format!("Error: {a},{b} is outside of the screen, which is {}x{}.", SIZE.0, SIZE.1)); }
                hand((a, b));
                self.with(move |_, x| x.drag(p, (a, b))).await?;
            }
            "type" => {
                if text.is_empty() { return Err("Error: `type` needs `text`.".into()); }
                self.with(move |_, x| { if let Some(p) = at { x.click(p.0, p.1, 1, 1)?; } x.write(&text) }).await?;
            }
            "key" => {
                let name = text.clone();
                if !self.with(move |_, x| x.key(&name)).await? { return Err(format!("Error: no key is called `{text}`. For example: Enter, Tab, Escape, ArrowDown, ctrl+s, F5.")); }
            }
            "scroll" => { let (p, k) = (at.unwrap_or(*lock(&self.mouse)), n("amount").filter(|k| *k != 0).unwrap_or(3)); self.with(move |_, x| x.wheel(p.0, p.1, k, 0)).await?; }
            "close" => if !self.with(|_, x| x.close()).await? { return Err("Error: no window is open.".into()); },
            _ => return Err(format!("Error: no action `{action}`. They are: look, click, double_click, right_click, move, drag, type, key, scroll, close.")),
        }
        Ok(())
    }

    // ---------------------------------------------------------------- the user, who looks at it in the panel

    /// The picture, only when it is not the one already there (`have`): four bytes that tell it from the others, where the
    /// mouse of the agent is, and the PNG.
    pub fn frame(&self, have: u32) -> Result<Vec<u8>, String> {
        let shot = lock(&self.user).shot().map_err(|e| e.to_string())?;
        let (x, y) = *lock(&self.mouse);
        let mark = (shot.mark() as u32 ^ (x as u32) << 16 ^ y as u32).max(1);
        if mark == have { return Ok(vec![]); }
        let mut b = mark.to_le_bytes().to_vec();
        for n in [x as u16, y as u16] { b.extend(n.to_le_bytes()); }
        b.extend(shot.png()?);
        Ok(b)
    }

    pub fn state(&self) -> Value {
        let l = lock(&self.user).windows().unwrap_or_default();
        json!({ "chat": self.chat, "w": SIZE.0, "h": SIZE.1, "title": l.iter().rfind(|w| !w.loose).map(|w| w.title.clone()), "windows": l.len(), "running": lock(&self.programs).iter().any(|p| p.0.alive()) })
    }

    /// The mouse and the keyboard of the user, over the picture.
    pub fn hands(&self, what: &Value) -> Result<(), String> {
        let n = |k: &str| what[k].as_f64().unwrap_or(0.0).round() as i32;
        let x = &mut *lock(&self.user);
        let (px, py, b) = (n("x"), n("y"), n("button").clamp(1, 3) as u8);
        match what["do"].as_str().unwrap_or("") {
            "move" => x.point(px, py).and_then(|_| x.sync()),
            "down" if !(0..SIZE.0).contains(&px) || !(0..SIZE.1).contains(&py) => Ok(()),
            "down" => x.point(px, py).and_then(|_| x.bring_to_front(px, py)).and_then(|_| x.hold(n("mods") as u8)).and_then(|_| x.button(b, true)),
            "up" => x.point(px, py).and_then(|_| x.button(b, false)).and_then(|_| x.hold(0)),
            "wheel" => x.wheel(px, py, n("down"), n("right")),
            "type" => x.write(what["text"].as_str().unwrap_or("")),
            "key" => x.key(what["text"].as_str().unwrap_or("")).map(|_| ()),
            _ => Ok(()),
        }.map_err(|e| e.to_string())
    }

    /// The user closes it: the programs go with it.
    pub async fn shut(&self) {
        let l: Vec<Arc<Job>> = lock(&self.programs).iter().map(|p| p.0.clone()).filter(|j| j.alive()).collect();
        futures_util::future::join_all(l.iter().map(|j| j.stop())).await;
        self.on.store(false, Ordering::SeqCst);
        self.server.stop().await;
    }
}

fn data_url(png: &[u8]) -> String {
    use base64::Engine;
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
}

/// What the user reads in the step.
pub fn label(args: &Value) -> String {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").chars().take(40).collect::<String>();
    match s("action").as_str() {
        "click" => "Clicco nella finestra".into(),
        "double_click" => "Doppio clic nella finestra".into(),
        "right_click" => "Clic destro nella finestra".into(),
        "move" => "Muovo il mouse nella finestra".into(),
        "drag" => "Trascino nella finestra".into(),
        "type" => format!("Scrivo nella finestra: {}", s("text")),
        "key" => format!("Premo nella finestra: {}", s("text")),
        "scroll" => "Scorro nella finestra".into(),
        "close" => "Chiudo la finestra".into(),
        _ => "Guardo la finestra".into(),
    }
}

#[cfg(test)]
mod tests;
