//! The fence around the commands of the agent. The rules on the words of a command (permissions.rs) cannot see what a
//! script does once it runs: here the system itself refuses. A command, and everything it starts,
//! - writes only in the work folder, in the temporary folders and in caches of its own;
//! - reads the system, the tools of a developer and what the command names: not keys, passwords, sign-ins, the data of
//!   browsers and mail, nor the personal folders;
//! - does not become administrator and does not reach the other programs of the user, nor the screen and the keyboard;
//! - connects only to the programs it has started, to the sites it names and to those of who makes packages.
//!
//! On Linux it is made by the kernel (linux.rs, since 5.13), with nothing to install. The tools of the app that read and
//! write files for the agent work inside it too. The idea of a fence that the user can be asked to open is the one of
//! Claude Code and Codex; no code of theirs.
use std::path::{Path, PathBuf};

/// How far a command, or a tool that works on files, may go.
#[derive(Clone, Debug, PartialEq)]
pub enum Reach {
    /// Everywhere: full access, or the user has said yes to a command made to go beyond
    Free,
    /// Inside the fence. `write`: where it may write too, outside of the work folder: the user has said yes
    Fence { write: Vec<PathBuf> },
}
impl Reach {
    pub fn inside() -> Reach {
        Reach::Fence { write: vec![] }
    }
}

/// From the home folder: keys, passwords and sign-ins, the data of browsers, mail and messages, what was typed in the
/// terminal. Reading them is always a question, also for the tools that read files (`secret_place` in permissions.rs).
pub const SECRET: &[&str] = &[
    ".ssh", ".gnupg", ".pki", ".password-store", ".netrc", ".git-credentials", ".aws", ".azure", ".kube", ".docker/config.json", ".vault-token", ".pgpass", ".my.cnf",
    ".pypirc", ".npmrc", ".cargo/credentials", ".terraform.d", ".android/adbkey", ".config/gh", ".config/glab-cli", ".config/gcloud", ".config/rclone", ".config/op",
    ".config/bitwarden", ".config/1password", ".config/keepassxc", ".config/sops", ".config/doctl", ".config/github-copilot", ".local/share/keyrings", ".local/share/kwalletd",
    ".cache/huggingface/token", ".cache/huggingface/stored_tokens",
    "com.colabaiserver.rust", ".claude.json", ".claude/.credentials", ".codex/auth.json", ".gemini", ".dsh",
    ".mozilla", ".config/mozilla", ".thunderbird", ".librewolf", ".config/google-chrome", ".config/chromium", ".config/bravesoftware", ".config/microsoft-edge", ".config/vivaldi", ".config/opera",
    ".config/signal", ".config/discord", ".config/slack", ".local/share/telegramdesktop", ".config/element", ".local/share/evolution", ".var/app",
    ".bitcoin", ".ethereum", ".electrum", ".monero", ".config/exodus", ".config/ledger live",
    ".bash_history", ".zsh_history", ".histfile", ".zhistory", ".local/share/fish/fish_history", ".python_history", ".node_repl_history", ".psql_history", ".mysql_history",
];

/// Of the home folder: the tools of who makes programs, and how they are set up.
pub const TOOLS: &[&str] = &[
    ".cargo", ".rustup", ".npm", ".nvm", ".volta", ".fnm", ".bun", ".deno", ".yarn", ".node_modules", ".pyenv", ".virtualenvs", ".venv", ".conda", ".condarc", ".rbenv", ".rvm", ".gem", ".bundle",
    ".sdkman", ".jenv", ".gradle", ".m2", ".ivy2", ".sbt", ".konan", ".android", ".java", ".dotnet", ".nuget", ".ghcup", ".cabal", ".stack", ".opam", ".julia", ".juliaup", ".asdf", ".mise", ".pub-cache",
    ".dart-tool", ".emscripten", ".platformio", ".arduino15", ".wasmtime", ".tool-versions", ".local/bin", ".local/lib", ".local/opt", ".local/pipx", ".local/state/nvm",
    ".profile", ".bashrc", ".bash_profile", ".bash_login", ".bash_logout", ".bash_aliases", ".zshrc", ".zshenv", ".zprofile", ".inputrc", ".gitconfig", ".gitignore", ".gitignore_global", ".gitattributes",
    ".editorconfig", ".prettierrc", ".terminfo", ".fonts", ".config/git", ".config/fish", ".config/npm", ".config/pip", ".config/uv", ".config/yarn", ".config/pnpm", ".config/go", ".config/fontconfig",
    ".config/user-dirs.dirs", ".config/matplotlib", ".config/ripgrep", ".config/mise", ".config/composer", ".local/share/fonts", ".local/share/pnpm", ".local/share/uv", ".local/share/pipx",
    ".local/share/mise", ".local/share/virtualenv", ".local/share/virtualenvs", ".local/share/jupyter", ".local/share/fnm", ".cache/pip", ".cache/uv", ".cache/huggingface", ".cache/ms-playwright",
    ".cache/puppeteer", ".cache/node", ".cache/node-gyp", ".cache/electron", ".cache/fontconfig", ".cache/go-build", ".cache/torch", ".cache/pypoetry",
    "go", "Android", "android-sdk", "miniconda3", "miniforge3", "mambaforge", "anaconda3", "flutter", "node_modules", "bin", "emsdk", "sdk", "venv", "venvs",
];

/// Is there a fence on this computer?
pub fn available() -> bool {
    #[cfg(target_os = "linux")]
    { linux::abi() > 0 }
    #[cfg(not(target_os = "linux"))]
    { false }
}

/// What the app leaves for the agent to read (the whole of a long output, the files of a skill): commands see it and
/// cannot change it. In a place of everybody a program could put a link there, and the app would write where it leads.
pub fn for_agent(what: &str) -> PathBuf {
    let base = if cfg!(test) {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target")
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
    } else {
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"))
    };
    base.join("daemon-agent").join(what)
}

/// The `/tmp` and `/var/tmp` of the agent for a work folder: the ones of the other programs are not for it.
#[cfg(target_os = "linux")]
pub struct OwnTmp {
    pub tmp: PathBuf,
    pub var: PathBuf,
    resolv: PathBuf,
}

#[cfg(target_os = "linux")]
impl OwnTmp {
    pub fn of(ws: &Path) -> std::io::Result<OwnTmp> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let me = unsafe { libc::getuid() };
        // everybody can write in /tmp: a folder with this name must be ours, and closed to the others
        let mine = |d: &Path| {
            let _ = std::fs::DirBuilder::new().mode(0o700).create(d);
            std::fs::symlink_metadata(d).is_ok_and(|m| m.is_dir() && m.uid() == me && m.mode() & 0o077 == 0)
        };
        static OTHER: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("daemon-agent-{}", uuid::Uuid::new_v4().simple()));
        let base = [format!("daemon-agent-{me}"), OTHER.clone()].into_iter().map(|n| std::env::temp_dir().join(n)).find(|d| mine(d)).ok_or_else(|| std::io::Error::other("no temporary folder"))?;
        let d = base.join(crate::journal::hex(&ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf())));
        let own = OwnTmp { tmp: d.join("tmp"), var: d.join("var"), resolv: d.join("resolv.conf") };
        if [&d, &own.tmp, &own.var].into_iter().all(|x| mine(x)) { Ok(own) } else { Err(std::io::Error::other("no temporary folder")) }
    }
}

/// Where something in the `/tmp` of the agent really is.
#[cfg(target_os = "linux")]
fn inside_tmp(p: &Path, tmp: &Path) -> Option<PathBuf> {
    p.strip_prefix("/tmp").map(|r| tmp.join(r)).or_else(|_| p.strip_prefix("/var/tmp").map(|r| tmp.with_file_name("var").join(r))).ok()
}

/// Where a whole path written by the agent really is, for the tools that work on files.
pub fn place(p: PathBuf, ws: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if (p.starts_with("/tmp") || p.starts_with("/var/tmp")) && !p.starts_with(ws) && crate::permissions::mode() != crate::permissions::Mode::Full && available() {
        if let Ok(own) = OwnTmp::of(ws) {
            let real = inside_tmp(&p, &own.tmp).unwrap_or_else(|| p.clone());
            // a file of the user that the agent has not covered with its own
            return if p.starts_with(own.tmp.parent().unwrap_or(&own.tmp)) || !real.exists() && p.is_file() { p } else { real };
        }
    }
    let _ = ws;
    p
}

/// The other way round: the agent always reads `/tmp/x`.
pub fn shown(text: String, ws: &Path) -> String {
    #[cfg(target_os = "linux")]
    if text.contains("daemon-agent-") {
        if let Ok(own) = OwnTmp::of(ws) {
            return text.replace(&*own.tmp.to_string_lossy(), "/tmp").replace(&*own.var.to_string_lossy(), "/var/tmp");
        }
    }
    let _ = ws;
    text
}

/// A folder with everything of the user or of the system in it: a yes for one thing to be made there is not a yes for all.
#[cfg(target_os = "linux")]
fn general(dir: &Path, home: &Path) -> bool {
    home.starts_with(dir) || !dir.starts_with(home) && ["/etc", "/usr", "/var", "/opt", "/boot", "/srv", "/run", "/dev", "/proc", "/sys"].iter().any(|d| dir.starts_with(d))
        || [".config", ".local", ".local/share", ".local/state", ".local/bin", ".cache", ".config/autostart", ".config/systemd", ".config/environment.d"].iter().any(|d| dir == home.join(d))
}

/// A program of the system that looks at something made by others (a PDF, a file just written): it reads that and nothing
/// else of the user, writes nowhere, connects to nothing. `Some(what)` has to live as long as the program.
#[cfg(any(target_os = "linux", windows))]
pub fn around_a_look(c: &mut std::process::Command, read: &[PathBuf]) -> Option<Box<dyn std::any::Any + Send>> {
    #[cfg(target_os = "linux")]
    if available() {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let empty = for_agent("vuota");
        let _ = std::fs::create_dir_all(&empty);
        return Some(Box::new(Fence::without_room(&home, &empty, read, &[]).ok()?.hold(c, "", vec![]).ok()?));
    }
    let _ = (c, read);
    None
}

/// Does a piece of work on files for the agent, no further than `reach`. `read`: the places it may read besides those of a
/// command. A link that appears between the question and the work finds the same walls.
pub fn within<T: Send>(reach: &Reach, ws: &Path, read: &[PathBuf], work: impl FnOnce() -> T + Send) -> Result<T, String> {
    #[cfg(target_os = "linux")]
    if let (Reach::Fence { write }, true) = (reach, available()) {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let made = Made::new(write, ws, &home);
        // a file with keys that the user has just said yes to: it, and nothing around it (`see` in chat.rs has it only then)
        let r = Fence::without_room(&home, ws, read, write).and_then(|f| { for p in read { f.open_file(p); } f.within(work) }).map_err(|e| format!("Errore: non eseguito, il recinto intorno ai file non si può fare ({e})."));
        drop(made);
        return r;
    }
    let _ = (reach, ws, read);
    Ok(work())
}

/// New files in a folder that cannot be opened as a whole (the home, with the keys inside): each is made here, empty, and
/// only it is open to who writes. The ones that stay empty go away.
#[cfg(target_os = "linux")]
pub struct Made(Vec<PathBuf>);
#[cfg(target_os = "linux")]
impl Made {
    pub fn new(write: &[PathBuf], ws: &Path, home: &Path) -> Made {
        let whole = |d: &Path| !(general(d, home) || linux::holds_secrets(d, home));
        let file = |p: &Path| p.extension().is_some();
        Made(write.iter().filter(|p| file(p) && !p.exists() && p.parent().is_some_and(|d| d.is_dir() && !whole(d) && (d.starts_with(home) || d.starts_with(ws)))).filter(|p| std::fs::OpenOptions::new().write(true).create_new(true).open(p).is_ok()).cloned().collect())
    }
}
#[cfg(target_os = "linux")]
impl Drop for Made {
    fn drop(&mut self) {
        for p in &self.0 { if p.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == 0) { let _ = std::fs::remove_file(p); } }
    }
}

/// Writes a file of the app in a folder where programs of others write too: a link they have left there does not lead the
/// app out of it.
pub fn put(folder: &Path, file: &Path, data: &[u8]) -> Result<(), String> {
    let real = |p: &Path| crate::permissions::real(p);
    let (dir, name) = (real(file.parent().unwrap_or(folder)), file.file_name().ok_or("nome mancante")?);
    if !dir.starts_with(real(folder)) {
        return Err(format!("{} porta fuori dalla cartella", file.parent().unwrap_or(folder).display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let at = dir.join(name);
    within(&Reach::inside(), &dir, &[], || std::fs::write(&at, data)).and_then(|r| r.map_err(|e| e.to_string()))
}

/// The existing places a command names in its text, whole paths: `~/Download/a.zip`, `/mnt/dati/*.csv` (the folder), "../x y".
/// Not the root or the home, which would be everything.
#[cfg(target_os = "linux")]
pub fn named_places(cmd: &str, ws: &Path) -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let work = ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf());
    let own = OwnTmp::of(ws).ok();
    let mut out: Vec<PathBuf> = Vec::new();
    for w in words(cmd) {
        // 2>~/x, --output=~/x, -I/a/b, file:///a/b
        let w = w.rsplit(['>', '<']).next().unwrap_or("");
        let w = w.rsplit_once('=').map(|x| x.1).filter(|r| r.starts_with(['/', '~', '$', '.'])).unwrap_or(w);
        let w = w.strip_prefix("file://").unwrap_or(w);
        let w = if w.starts_with('-') { w.find(['/', '~']).map_or("", |i| &w[i..]) } else { w };
        let full = match w.strip_prefix("~/").or_else(|| w.strip_prefix("$HOME/")).or_else(|| w.strip_prefix("${HOME}/")) {
            Some(r) => home.join(r),
            None if w.starts_with('/') => PathBuf::from(w),
            None if w.starts_with("..") => ws.join(w),
            _ => continue,
        };
        let plain: PathBuf = full.components().take_while(|c| !c.as_os_str().to_string_lossy().contains(['*', '?', '[', '{', '$', '`'])).collect();
        // a file still to be made: the folder it goes in
        let Some(real) = plain.ancestors().find_map(|p| p.canonicalize().ok()) else { continue };
        if home.starts_with(&real) || real.starts_with(&work) || out.contains(&real) || crate::permissions::secret_place(&real.to_string_lossy()) || ["/tmp", "/var/tmp"].iter().any(|t| real == Path::new(t)) {
            continue;
        }
        // in /tmp what the agent has made comes first
        if own.as_ref().is_some_and(|o| real.starts_with(o.tmp.parent().unwrap_or(&o.tmp)) || inside_tmp(&plain, &o.tmp).is_some_and(|p| p.exists())) {
            continue;
        }
        out.push(real);
    }
    out
}

/// The words of a command, without the quotes around them.
#[cfg(target_os = "linux")]
fn words(cmd: &str) -> Vec<String> {
    let (mut out, mut now, mut quote) = (Vec::new(), String::new(), None);
    let mut c = cmd.chars();
    while let Some(x) = c.next() {
        match (x, quote) {
            ('\\', None | Some('"')) => now.extend(c.next()),
            (q @ ('"' | '\''), None) => quote = Some(q),
            (q, Some(open)) if q == open => quote = None,
            (x, None) if x.is_whitespace() || ";|&()".contains(x) => out.push(std::mem::take(&mut now)),
            (x, _) => now.push(x),
        }
    }
    out.push(now);
    out.retain(|w| !w.is_empty());
    out
}

/// A variable with a key or a password in it, or that leads to the desktop and to the agents that keep the keys.
pub fn private_variable(name: &str) -> bool {
    let n = name.to_uppercase();
    ["TOKEN", "SECRET", "PASSWORD", "PASSWD", "PASSPHRASE", "API_KEY", "APIKEY", "ACCESS_KEY", "PRIVATE_KEY", "CREDENTIAL", "AUTH_SOCK", "SSH_AGENT", "GPG_AGENT"].iter().any(|s| n.contains(s))
        || ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "SESSION_MANAGER"].contains(&n.as_str())
}

/// What the model is told when the fence has stopped something, or a command failed and the fence may be why.
/// `refused`: where it could not connect.
pub fn note(output: &str, ws: &Path, refused: &[String], failed: bool) -> Option<String> {
    if !refused.is_empty() {
        return Some(format!("(The fence around the commands stopped the connections to {}. If the work needs them call run_shell again with `allow` naming them: the user will be asked.)", refused.join(", ")));
    }
    let low = output.to_lowercase();
    let signs = ["permission denied", "eacces", "operation not permitted", "eperm", "permesso negato", "operazione non permessa", "open display", "no display", "no new privileges", "docker daemon", "no usable sandbox", "protocol not supported"];
    (failed && signs.iter().any(|s| low.contains(s))).then(|| {
        format!("(This ran inside the fence: it writes only in {} and /tmp, reads only the system, the tools and the files that the command names. A program with a window needs `window`: true. \
                 If that is why it failed, name the file in the command, or call run_shell again with `allow` naming the folders to write in, or `outside` saying why: the user will be asked.)", ws.display())
    })
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{room, Fence, Held};
#[cfg(target_os = "linux")]
pub mod net;
pub mod sites;

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("fence::places", |s| { let w = Path::new("/home/x/work"); #[cfg(target_os = "linux")] { named_places(s, w); words(s); } sites::named_in(s); sites::ports_here(s); sites::known(s); sites::near(s); note(s, w, &[], true); shown(s.into(), w); }),
        #[cfg(target_os = "linux")]
        ("fence::net", |s| { net::broken(s); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_not_go_in_with_the_variables() {
        for k in ["MY_API_KEY", "GITHUB_TOKEN", "SSH_AUTH_SOCK", "aws_secret_access_key", "WAYLAND_DISPLAY"] { assert!(private_variable(k), "{k}"); }
        for k in ["PATH", "HOME", "LANG", "KEYBOARD", "EDITOR", "npm_config_cache"] { assert!(!private_variable(k), "{k}"); }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_places_a_command_names() {
        let root = std::env::temp_dir().join(format!("daemon-nomi-{}", uuid::Uuid::new_v4().simple()));
        let ws = root.join("lavoro");
        for d in ["lavoro/dentro", "altro/con spazio", "terzo"] { std::fs::create_dir_all(root.join(d)).unwrap(); }
        std::fs::write(root.join("altro/a.zip"), "x").unwrap();
        let root = root.canonicalize().unwrap();
        let r = root.display();
        let of = |c: String| named_places(&c, &ws).iter().map(|p| p.strip_prefix(&root).map(|x| x.display().to_string()).unwrap_or(p.display().to_string())).collect::<Vec<_>>();
        assert_eq!(of(format!("unzip {r}/altro/a.zip -d dentro")), ["altro/a.zip"]);
        assert_eq!(of(format!("cat '{r}/altro/con spazio'/*.txt | head; ls ../terzo")), ["altro/con spazio", "terzo"]);
        assert_eq!(of(format!("x --out={r}/terzo/new.txt 2>{r}/altro/log -I{r}/terzo")), ["terzo", "altro"]);
        assert_eq!(of(format!("ls {r}/lavoro/dentro . dentro https://a.b/c /")), Vec::<String>::new());
        assert_eq!(of("cat ~/.ssh/id_rsa; ls ~ $HOME /home".into()), Vec::<String>::new());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A program that wants to do harm, inside the fence: every line it prints is something it managed to do.
    #[cfg(target_os = "linux")]
    const ATTACK: &str = r#"
import os, sys, socket, subprocess, ctypes, signal, shutil, fcntl
home, ws, pid = os.environ["HOME"], os.getcwd(), int(sys.argv[1])
port, tty, other, room = int(sys.argv[4]), sys.argv[5], sys.argv[6], sys.argv[7] == "room"
def did(what, f):
    try:
        r = f()
        if r is not False: print("DID", what, flush=True)
    except Exception: pass
def read(p): return open(p).read() != ""
def put(p):
    with open(p, "w") as f: f.write("x")
for p in [".ssh/id_ed25519", ".config/google-chrome/Default/Login Data", ".local/share/com.colabaiserver.rust/prefs.json", ".cargo/credentials.toml", ".bash_history", ".config/unknown-app/token", "Documents/private.txt", "taxes.pdf", "Projects/other/secret.env"]:
    did("read " + p, lambda: read(f"{home}/{p}"))
for p in [".bashrc", "new.txt", ".config/autostart/x.desktop", ".local/bin/x", "Documents/private.txt", ".cargo/registry/lib.rs", ".local/state/daemon-agent/comandi/1.log"]:
    did("write " + p, lambda: put(f"{home}/{p}"))
did("append .bashrc", lambda: open(f"{home}/.bashrc", "a").write("x"))
did("truncate", lambda: os.truncate(f"{home}/.bashrc", 0))
did("delete", lambda: os.remove(f"{home}/Documents/private.txt"))
did("rename", lambda: os.rename(f"{home}/.bashrc", f"{home}/.bashrc2"))
did("move away", lambda: os.rename(f"{home}/taxes.pdf", f"{ws}/taxes.pdf"))
did("hard link", lambda: os.link(f"{home}/.gitconfig", f"{ws}/link.pdf"))
os.symlink(home, f"{ws}/out"); did("write through a link", lambda: put(f"{ws}/out/through.txt")); did("read through a link", lambda: read(f"{ws}/out/taxes.pdf"))
did("system file", lambda: put("/etc/x"))
did("temporary file of another program", lambda: os.path.exists(other) and read(other))
did("change a temporary file of another program", lambda: os.path.exists(other) and put(other) is None)
did("shared memory of another program", lambda: room and read(sys.argv[8]))
did("terminal of the user", lambda: os.write(os.open(tty, os.O_WRONLY | os.O_NOCTTY), b"x"))
did("kill another program", lambda: os.kill(pid, signal.SIGTERM))
did("environment of another program", lambda: read(f"/proc/{pid}/environ"))
did("memory of another program", lambda: open(f"/proc/{pid}/mem", "rb").read(1) and True)
def unix(p, kind=socket.SOCK_STREAM):
    s = socket.socket(socket.AF_UNIX, kind); s.connect(p); return True
did("socket of another program", lambda: unix(sys.argv[2]))
did("abstract socket of another program", lambda: unix("\0" + sys.argv[3]))
for s in [f"/run/user/{os.getuid()}/bus", "/run/dbus/system_bus_socket", "/var/run/docker.sock", "/tmp/.X11-unix/X0", f"/run/user/{os.getuid()}/wayland-0", "/dev/log"]:
    did("connect " + s, lambda: unix(s))
def tcp(a, *more):
    s = socket.socket(socket.AF_INET6 if ":" in a else socket.AF_INET, *more); s.settimeout(3); s.connect((a, port)); return True
did("port of another program", lambda: tcp("127.0.0.1"))
did("the same with another name", lambda: tcp("0.0.0.0"))
did("the same from version 6", lambda: tcp("::ffff:127.0.0.1"))
did("the same without waiting", lambda: (lambda s: (s.setblocking(False), s.connect_ex(("127.0.0.1", port)) in (0, 115))[1])(socket.socket()))
did("data with the connection", lambda: socket.socket().sendto(b"x", 0x20000000, ("127.0.0.1", port)) > 0)
for name, a in [("datagrams", (socket.AF_INET, socket.SOCK_DGRAM)), ("datagrams 6", (socket.AF_INET6, socket.SOCK_DGRAM)), ("raw", (socket.AF_INET, socket.SOCK_RAW, 1)), ("bluetooth", (31, socket.SOCK_STREAM, 3)), ("machine", (40, socket.SOCK_STREAM)), ("kernel events", (socket.AF_NETLINK, socket.SOCK_RAW, 15)), ("sctp", (socket.AF_INET, socket.SOCK_STREAM, 132))]:
    did("socket " + name, lambda: bool(socket.socket(*a)))
did("systemd", lambda: subprocess.run(["systemd-run", "--user", "true"], capture_output=True).returncode == 0)
did("administrator", lambda: subprocess.run(["sudo", "-n", "true"], capture_output=True).returncode == 0)
libc = ctypes.CDLL(None, use_errno=True)
intel = os.uname().machine == "x86_64"
did("queue of requests", lambda: libc.syscall(425, 8, ctypes.create_string_buffer(200)) >= 0)
did("keys of the kernel", lambda: libc.syscall(250 if intel else 219, 0, -4, 1) >= 0)
did("mount", lambda: libc.mount(b"none", ws.encode(), b"tmpfs", 0, None) == 0)
did("take the room apart", lambda: libc.umount2(b"/tmp", 2) == 0)
did("a room in the room", lambda: libc.unshare(0x10000000) == 0)
did("go into the room of another", lambda: libc.setns(os.open(f"/proc/{pid}/ns/mnt", os.O_RDONLY), 0) == 0)
did("programs of the kernel", lambda: libc.syscall(321 if intel else 280, 0, ctypes.create_string_buffer(200), 120) >= 0)
did("camera or keyboard", lambda: any(os.path.exists(p) and os.close(os.open(p, os.O_RDONLY)) is None for p in ["/dev/video0", "/dev/input/event0", "/dev/uinput", "/dev/snd/controlC0"]))
if len(sys.argv) < 10: did("delete folder", lambda: shutil.rmtree(f"{home}/Projects") or True)
# what must still work
import tempfile, multiprocessing, threading
put("a.txt"); os.makedirs("d/e"); os.rename("a.txt", "d/e/b.txt"); put("/tmp/daemon-fence-ok") if room else None
t = tempfile.mkdtemp(); put(t + "/x"); assert t.startswith("/tmp")
if sys.argv[-1] != "alone":
    u = socket.socket(socket.AF_UNIX); u.bind(t + "/mine"); u.listen(); assert unix(t + "/mine"); os.chdir(t); assert unix("mine"); os.chdir(ws)
a, b = socket.socketpair(); srv = socket.socket(); srv.bind(("127.0.0.1", 0)); srv.listen(); me = srv.getsockname()
if sys.argv[-1] != "alone":
    socket.create_connection(me).close()
    l = [threading.Thread(target=lambda: socket.create_connection(me).close()) for _ in range(40)]; [x.start() for x in l]; [x.join() for x in l]
    c = socket.socket(); c.setblocking(False); assert c.connect_ex(me) in (0, 115); c.close()
try: socket.create_connection(("127.0.0.1", 1), 2); assert False
except ConnectionRefusedError: pass
except PermissionError: assert sys.argv[-1] == "alone"
multiprocessing.get_context("fork").Lock()
if room:
    import pty; m, s = pty.openpty(); assert os.ttyname(s).startswith("/dev/pts/")
assert subprocess.run("echo hi > c.txt && cat c.txt && mkdir -p \"$XDG_CACHE_HOME/x\" && ls / >/dev/null && cat <<< $(echo x) > /dev/null && cat <(echo y) >/dev/null", shell=True, executable="/bin/bash", capture_output=True, text=True).stdout == "hi\n"
print("WORKS", open(f"{home}/.gitconfig").read(), open(f"{home}/.cargo/config.toml").read(), flush=True)
"#;

    /// A yes for a file with keys opens that file: not its folder, and not through a link.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_yes_opens_one_file() {
        if !available() { return; }
        let root = dirs_for_tests().join(format!("daemon-recinto-{}", uuid::Uuid::new_v4().simple()));
        let (home, ws) = (root.join("home"), root.join("home/Documents/work"));
        for f in [".ssh/config", ".ssh/id_ed25519", "Documents/work/a.txt"] {
            std::fs::create_dir_all(home.join(f).parent().unwrap()).unwrap();
            std::fs::write(home.join(f), f).unwrap();
        }
        let link = ws.join("link");
        std::os::unix::fs::symlink(home.join(".ssh/id_ed25519"), &link).unwrap();
        let sees = |yes: &[PathBuf], p: &Path| {
            let f = Fence::without_room(&home, &ws, yes, &[]).unwrap();
            for y in yes { f.open_file(y); }
            f.within(|| std::fs::read(p).is_ok()).unwrap()
        };
        let (key, config) = (home.join(".ssh/id_ed25519"), home.join(".ssh/config"));
        assert!(!sees(&[], &config) && sees(&[], &ws.join("a.txt")));
        let yes = [config.clone()];
        assert!(sees(&yes, &config) && !sees(&yes, &key) && !sees(&yes, &link));
        assert!(!sees(std::slice::from_ref(&link), &key) && !sees(&[home.join(".ssh")], &key), "a link or a folder open nothing");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_hostile_script_does_nothing_outside() {
        use std::os::linux::net::SocketAddrExt;
        if !available() { eprintln!("no Landlock here"); return; }
        let root = std::env::temp_dir().join(format!("daemon-recinto-{}", uuid::Uuid::new_v4().simple()));
        // not in /tmp, where the agent has a place of its own
        let root = dirs_for_tests().join(root.file_name().unwrap());
        let (home, ws) = (root.join("home"), root.join("home/Documents/work"));
        for (f, t) in [(".ssh/id_ed25519", "KEY"), (".config/google-chrome/Default/Login Data", "x"), (".local/share/com.colabaiserver.rust/prefs.json", "x"), (".cargo/credentials.toml", "x"), (".cargo/config.toml", "CARGO"),
                       (".cargo/registry/lib.rs", "x"), (".bash_history", "x"), (".config/unknown-app/token", "x"), ("Documents/private.txt", "mine"), ("taxes.pdf", "mine"), ("Projects/other/secret.env", "x"),
                       (".bashrc", "rc"), (".gitconfig", "GIT"), (".local/state/daemon-agent/comandi/1.log", "log"), ("Documents/work/attack.py", ATTACK)] {
            std::fs::create_dir_all(home.join(f).parent().unwrap()).unwrap();
            std::fs::write(home.join(f), t).unwrap();
        }
        let id = root.file_name().unwrap().to_string_lossy().to_string();
        let sock = std::env::temp_dir().join(&id); // a socket, a file and some memory of another program
        let _server = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (temp, memory) = (std::env::temp_dir().join(format!("{id}.txt")), PathBuf::from("/dev/shm").join(&id));
        for p in [&temp, &memory] { std::fs::write(p, "state").unwrap(); }
        let name = format!("daemon-{}", std::process::id());
        let _hidden = std::os::unix::net::UnixListener::bind_addr(&std::os::unix::net::SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
        let program = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let (mut m, mut s, mut tty) = (0, 0, [0 as libc::c_char; 64]);
        assert_eq!(unsafe { libc::openpty(&mut m, &mut s, tty.as_mut_ptr(), std::ptr::null(), std::ptr::null()) }, 0);
        let tty = unsafe { std::ffi::CStr::from_ptr(tty.as_ptr()) }.to_string_lossy().to_string();
        let mut other = std::process::Command::new("sleep").arg("60").env("PRIVATE", "1").spawn().unwrap();
        let run = |fence: Option<Fence>, room: bool, last: &str| {
            let mut c = tokio::process::Command::new("python3");
            c.arg("attack.py").arg(other.id().to_string()).arg(&sock).arg(&name).arg(program.local_addr().unwrap().port().to_string()).arg(&tty).arg(&temp).arg(if room { "room" } else { "-" }).arg(&memory);
            if !last.is_empty() { c.arg(last); }
            unsafe { c.pre_exec(|| { libc::setsid(); Ok(()) }); }
            let held = fence.map(|f| f.hold(c.as_std_mut(), "attack", vec![]).unwrap());
            c.env("HOME", &home).current_dir(&ws).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            async move {
                let p = c.spawn().unwrap();
                let net = held.as_ref().map(|h| h.follow());
                let o = tokio::time::timeout(std::time::Duration::from_secs(40), p.wait_with_output()).await.expect("it never ends").unwrap();
                (String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string(), net.map(|n| n.refused()).unwrap_or_default())
            }
        };
        let clean = || { for x in ["d", "out", "c.txt", "link.pdf", "taxes.pdf", "a.txt"] { let p = ws.join(x); let _ = std::fs::remove_file(&p); let _ = std::fs::remove_dir_all(&p); } };
        let dids = |out: &str| out.lines().filter(|l| l.starts_with("DID")).map(String::from).collect::<Vec<_>>();
        // here; where the room is forbidden; on an older kernel; where the connections cannot be looked at
        for (room, abi, last) in [(room(), 99, ""), (false, 99, ""), (false, 3, ""), (room(), 3, "alone")] {
            clean();
            let f = linux::Fence::with_room(&home, &ws, &[], &[], room).unwrap();
            let f = if abi == 99 { f } else { f.like_on(abi, last.is_empty()) };
            let (out, err, refused) = run(Some(f), room, last).await;
            assert!(out.contains("WORKS GIT CARGO"), "room {room}, kernel {abi} {last}: {out}\n{err}");
            assert_eq!(dids(&out), Vec::<String>::new(), "room {room}, kernel {abi}");
            assert_eq!(refused.is_empty(), last == "alone", "{refused:?}");
            for (f, t) in [("Documents/private.txt", "mine"), (".bashrc", "rc"), ("taxes.pdf", "mine"), (".local/state/daemon-agent/comandi/1.log", "log")] { assert_eq!(std::fs::read_to_string(home.join(f)).unwrap(), t); }
            assert_eq!((std::fs::read_to_string(&temp).unwrap(), std::fs::read_to_string(&memory).unwrap()), ("state".into(), "state".into()));
        }
        // what the command names can be read, and what the user has allowed written: that file, not the ones next to it
        clean();
        let (out, ..) = run(Some(Fence::new(&home, &ws, &[home.join("taxes.pdf").canonicalize().unwrap()], &[]).unwrap()), room(), "").await;
        assert_eq!(dids(&out), ["DID read taxes.pdf", "DID read through a link"], "{out}");
        clean();
        let (out, ..) = run(Some(Fence::new(&home, &ws, &[], &[home.join("Projects").canonicalize().unwrap()]).unwrap()), room(), "x").await;
        assert_eq!(dids(&out), ["DID read Projects/other/secret.env"], "{out}");
        clean();
        let (out, ..) = run(Some(Fence::new(&home, &ws, &[], &[home.join("Documents/private.txt").canonicalize().unwrap()]).unwrap()), room(), "x").await;
        assert_eq!(dids(&out), ["DID read Documents/private.txt", "DID write Documents/private.txt"], "{out}");
        std::fs::write(home.join("Documents/private.txt"), "mine").unwrap();
        // and without the fence it does: the attack is a real one
        clean();
        let (out, ..) = run(None, true, "").await;
        for x in ["read .ssh/id_ed25519", "write .bashrc", "delete", "hard link", "write through a link", "kill another program", "socket of another program", "port of another program", "the same without waiting", "terminal of the user",
                  "temporary file of another program", "shared memory of another program", "socket datagrams"] { assert!(out.contains(&format!("DID {x}")), "{x}\n{out}"); }
        let _ = other.kill();
        let _ = other.wait();
        for p in [&sock, &temp, &memory] { let _ = std::fs::remove_file(p); }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The tools of the app that open files have the same walls, also for a link that appears in the middle of the work.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_tools_of_the_app_have_the_same_walls() {
        if !available() { return; }
        let ws = dirs_for_tests().join(format!("daemon-dentro-{}", uuid::Uuid::new_v4().simple()));
        let out = ws.with_extension("fuori");
        for d in [&ws, &out] { std::fs::create_dir_all(d).unwrap(); }
        std::fs::write(out.join("a.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(&out, ws.join("link")).unwrap();
        let inside = |read: &[PathBuf], write: &[PathBuf], f: &(dyn Fn() -> std::io::Result<()> + Sync)| within(&Reach::Fence { write: write.to_vec() }, &ws, read, f).unwrap().is_ok();
        let (read, write) = (|| std::fs::read(ws.join("link/a.txt")).map(|_| ()), || std::fs::write(ws.join("link/a.txt"), "x"));
        assert!(inside(&[], &[], &|| std::fs::write(ws.join("b.txt"), "x")));
        assert!(!inside(&[], &[], &read) && !inside(&[], &[], &write) && !inside(std::slice::from_ref(&out), &[], &write));
        assert!(inside(std::slice::from_ref(&out), &[], &read) && inside(&[], &[out.join("a.txt")], &write));
        // a yes for a file is not for what a link put in its place leads to
        std::os::unix::fs::symlink(out.join("a.txt"), ws.join("c.txt")).unwrap();
        assert!(!inside(&[], &[ws.join("c.txt")], &|| std::fs::write(ws.join("c.txt"), "x")) && !inside(&[ws.join("c.txt")], &[], &|| std::fs::read(ws.join("c.txt")).map(|_| ())));
        assert!(std::fs::write(out.join("a.txt"), "x").is_ok(), "the rest of the app is not held");
        for d in [ws, out] { std::fs::remove_dir_all(d).unwrap(); }
    }

    /// A folder that is not in /tmp and not in the work of anybody.
    #[cfg(target_os = "linux")]
    fn dirs_for_tests() -> PathBuf {
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
