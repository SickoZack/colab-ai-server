//! The fence on Linux: three walls made with what the kernel gives to everybody, nothing to install and nobody to ask.
//! - Landlock says which files, sockets and programs can be reached;
//! - a room of its own, like the one of a container: `/tmp`, the shared memory and the terminals are not the user's. Where
//!   the system does not allow it (Ubuntu) the agent has a `/tmp` of its own anyway, with its real name;
//! - seccomp closes the calls nobody needs to make a program, and stops every connection until `net.rs` has looked at it.
use super::*;
use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, OnceLock};

// linux/landlock.h
const WRITE_FILE: u64 = 1 << 1;
const READ_FILE: u64 = 1 << 2;
const READ_DIR: u64 = 1 << 3;
const REMOVE_DIR: u64 = 1 << 4;
const REMOVE_FILE: u64 = 1 << 5;
const MAKE_CHAR: u64 = 1 << 6;
const MAKE_DIR: u64 = 1 << 7;
const MAKE_REG: u64 = 1 << 8;
const MAKE_SOCK: u64 = 1 << 9;
const MAKE_FIFO: u64 = 1 << 10;
const MAKE_BLOCK: u64 = 1 << 11;
const MAKE_SYM: u64 = 1 << 12;
const REFER: u64 = 1 << 13; // since ABI 2
const TRUNCATE: u64 = 1 << 14; // 3
const RESOLVE_UNIX: u64 = 1 << 16; // 9
const SCOPE_ABSTRACT_SOCKET: u64 = 1; // 6
const SCOPE_SIGNAL: u64 = 2; // 6
const ON_FILES: u64 = WRITE_FILE | READ_FILE | TRUNCATE;

const READ: u64 = READ_FILE | READ_DIR;
const WRITE: u64 = READ | WRITE_FILE | TRUNCATE | REFER | REMOVE_DIR | REMOVE_FILE | MAKE_DIR | MAKE_REG | MAKE_SOCK | MAKE_FIFO | MAKE_SYM | RESOLVE_UNIX;

/// Of the disk: what every program needs. Other disks and folders are the user's: only when the command names them.
const SYSTEM: &[&str] = &["/usr", "/etc", "/opt", "/proc", "/sys", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/nix", "/gnu", "/snap", "/boot", "/srv"];
/// What a program does with a device: write to nothing, take random numbers, the graphics card. Not the microphone, the
/// camera, the keyboard, nor the terminals the user has open.
const DEVICES: &[&str] = &["null", "zero", "full", "random", "urandom", "dri", "kfd", "nvidia0", "nvidia1", "nvidiactl", "nvidia-uvm", "nvidia-uvm-tools", "nvidia-modeset", "nvidia-caps"];

/// The version of the fence this kernel makes, 0 = none. Tried for real, once: it can be there and be forbidden.
pub fn abi() -> i64 {
    static ABI: OnceLock<i64> = OnceLock::new();
    *ABI.get_or_init(|| {
        let v = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) };
        if v < 1 { return 0; }
        // it holds the thread it is asked from: one made for this
        let works = std::thread::spawn(move || Rules::new(v).and_then(|r| unsafe { hold(r.0.as_raw_fd()) }).is_ok()).join().unwrap_or(false);
        if works { v } else { 0 }
    })
}

#[repr(C)]
struct RulesetAttr { fs: u64, net: u64, scoped: u64 }
#[repr(C, packed)]
struct PathBeneath { allowed: u64, parent: i32 }

/// What this kernel can hold.
fn known(abi: i64) -> u64 {
    let mut all = WRITE | MAKE_CHAR | MAKE_BLOCK;
    if abi < 2 { all &= !REFER; }
    if abi < 3 { all &= !TRUNCATE; }
    if abi < 9 { all &= !RESOLVE_UNIX; }
    all
}

struct Rules(OwnedFd, u64);

impl Rules {
    fn new(abi: i64) -> io::Result<Rules> {
        let a = RulesetAttr { fs: known(abi), net: 0, scoped: if abi >= 6 { SCOPE_ABSTRACT_SOCKET | SCOPE_SIGNAL } else { 0 } };
        let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &a, std::mem::size_of::<RulesetAttr>(), 0u32) };
        if fd < 0 { return Err(io::Error::last_os_error()); }
        Ok(Rules(unsafe { OwnedFd::from_raw_fd(fd as i32) }, known(abi)))
    }

    /// `path` and what is inside it. What is not there needs no rule.
    fn allow(&self, path: &Path, rights: u64) {
        let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return };
        unsafe { self.allow_fd(libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC), rights) }
    }

    /// The same for a place where the programs of the agent write too: its path has no links in it (`canonicalize`), and if
    /// one has appeared in the meantime nothing is opened. A rule made through a link would open what the link leads to.
    fn allow_here(&self, path: &Path, rights: u64) {
        const NO_LINKS: u64 = 4;
        #[repr(C)]
        struct How { flags: u64, mode: u64, resolve: u64 }
        let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return };
        let how = How { flags: (libc::O_PATH | libc::O_CLOEXEC) as u64, mode: 0, resolve: NO_LINKS };
        unsafe { self.allow_fd(libc::syscall(libc::SYS_openat2, libc::AT_FDCWD, c.as_ptr(), &how, std::mem::size_of::<How>()) as i32, rights) }
    }

    /// Between fork and exec too: only system calls.
    unsafe fn allow_fd(&self, fd: RawFd, rights: u64) {
        if fd < 0 { return; }
        let mut st: libc::stat = std::mem::zeroed();
        let dir = libc::fstat(fd, &mut st) == 0 && st.st_mode & libc::S_IFMT == libc::S_IFDIR;
        let rule = PathBeneath { allowed: rights & self.1 & if dir { u64::MAX } else { ON_FILES }, parent: fd };
        libc::syscall(libc::SYS_landlock_add_rule, self.0.as_raw_fd(), 1u32, &rule, 0u32);
        libc::close(fd);
    }

    /// The same, without the secrets that are inside: around them it goes in, piece by piece.
    fn allow_around(&self, path: &Path, secret: &[PathBuf], rights: u64) {
        if secret.iter().any(|s| path.starts_with(s)) { return; }
        if !secret.iter().any(|s| s.starts_with(path)) { return self.allow_here(path, rights); }
        for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
            // where a link leads has its own rule
            if e.file_type().is_ok_and(|t| !t.is_symlink()) { self.allow_around(&e.path(), secret, rights); }
        }
    }
}

/// Are there keys or sign-ins somewhere inside?
pub(super) fn holds_secrets(dir: &Path, home: &Path) -> bool {
    secrets(&home.canonicalize().unwrap_or_else(|_| home.to_path_buf())).iter().any(|s| s.starts_with(dir))
}

/// The secrets that exist, as whole paths (their names in the list are in small letters).
fn secrets(home: &Path) -> Vec<PathBuf> {
    fn find(dir: &Path, rest: &[&str], out: &mut Vec<PathBuf>) {
        let Some((first, more)) = rest.split_first() else { return out.push(dir.to_path_buf()) };
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            // "google-chrome" is also "google-chrome-beta"
            if e.file_name().to_string_lossy().to_lowercase().starts_with(first) { find(&e.path(), more, out); }
        }
    }
    let mut out = Vec::new();
    for s in SECRET {
        find(home, &s.split('/').collect::<Vec<_>>(), &mut out);
    }
    for d in [".local/share", ".config", ".cache"] {
        let mut mine = Vec::new();
        find(&home.join(d), &["com.colabaiserver.rust"], &mut mine);
        // all but the folder the app gives to the agent when the user has no Documents (harness.rs)
        for m in mine { out.extend(std::fs::read_dir(m).into_iter().flatten().flatten().filter(|e| e.file_name() != "workspace").map(|e| e.path())); }
    }
    out.iter().filter_map(|p| p.canonicalize().ok()).collect()
}

/// `/tmp`, `/var/tmp`, the shared memory and the terminals of the agent, apart from the ones of the user.
struct Room {
    maps: [(&'static CStr, CString); 3],
    /// (what, where it is seen)
    over: Vec<(CString, &'static CStr)>,
    /// Places that are inside `/tmp`: seen again where they were
    again: Vec<CString>,
}

/// Programs and threads a command can have at the same time: many for a build, few for who wants to block the computer.
const MOST_PROGRAMS: u64 = 4096;

impl Room {
    fn new(own: &OwnTmp, inside: &[&Path]) -> io::Result<Room> {
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
        let line = |n: u32| CString::new(format!("{n} {n} 1\n")).unwrap();
        let mut again: Vec<&Path> = Vec::new();
        for p in inside {
            if (p.starts_with("/tmp") || p.starts_with("/var/tmp")) && !again.iter().any(|a| p.starts_with(a)) && again.len() < AGAIN {
                let there = inside_tmp(p, &own.tmp).unwrap_or_default();
                if p.is_dir() {
                    std::fs::create_dir_all(&there)?;
                } else {
                    std::fs::create_dir_all(there.parent().unwrap_or(&there))?;
                    std::fs::OpenOptions::new().create(true).append(true).open(&there)?;
                }
                again.push(p);
            }
        }
        // the questions about names go by TCP, where they can be looked at
        let names = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        std::fs::write(&own.resolv, format!("{}\noptions use-vc\n", names.trim_end()))?;
        Ok(Room {
            maps: [(c"/proc/self/setgroups", c"deny".into()), (c"/proc/self/uid_map", line(unsafe { libc::getuid() })), (c"/proc/self/gid_map", line(unsafe { libc::getgid() }))],
            over: vec![(c(&own.tmp)?, c"/tmp"), (c(&own.var)?, c"/var/tmp"), (c(&own.resolv)?, c"/etc/resolv.conf")],
            again: again.into_iter().map(c).collect::<io::Result<_>>()?,
        })
    }

    /// Between fork and exec: only system calls, no memory asked for.
    unsafe fn enter(&self, rules: &Rules) -> io::Result<()> {
        ok(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWIPC))?;
        for (file, text) in &self.maps {
            put(file, text.to_bytes())?;
        }
        let limit = libc::rlimit { rlim_cur: MOST_PROGRAMS, rlim_max: MOST_PROGRAMS };
        libc::setrlimit(libc::RLIMIT_NPROC, &limit);
        let none = std::ptr::null();
        ok(libc::mount(none, c"/".as_ptr(), none, libc::MS_REC | libc::MS_SLAVE, none as *const _))?;
        // the first of these hides where the others are: they are taken by hand before
        let (mut kept, mut n) = ([-1; AGAIN + 3], 0);
        for p in self.over.iter().map(|x| &x.0).chain(&self.again) {
            kept[n] = ok(libc::open(p.as_ptr(), libc::O_PATH | libc::O_CLOEXEC))?;
            n += 1;
        }
        let places = self.over.iter().map(|x| x.1).chain(self.again.iter().map(|p| p.as_c_str()));
        for (fd, at) in kept.into_iter().zip(places) {
            let r = ok(libc::mount(fd_path(fd).as_ptr(), at.as_ptr(), none, libc::MS_BIND | libc::MS_REC, none as *const _));
            // a system without the file of the names has other ways
            if at != c"/etc/resolv.conf" { r?; }
        }
        let quiet = libc::MS_NOSUID | libc::MS_NOEXEC;
        ok(libc::mount(c"tmpfs".as_ptr(), c"/dev/shm".as_ptr(), c"tmpfs".as_ptr(), libc::MS_NOSUID | libc::MS_NODEV, c"mode=1777".as_ptr() as *const _))?;
        ok(libc::mount(c"devpts".as_ptr(), c"/dev/pts".as_ptr(), c"devpts".as_ptr(), quiet, c"newinstance,ptmxmode=0666,mode=620".as_ptr() as *const _))?;
        ok(libc::mount(c"/dev/pts/ptmx".as_ptr(), c"/dev/ptmx".as_ptr(), none, libc::MS_BIND, none as *const _))?;
        for p in [c"/dev/shm", c"/dev/pts", c"/dev/ptmx"] {
            rules.allow_fd(libc::open(p.as_ptr(), libc::O_PATH | libc::O_CLOEXEC), WRITE & !RESOLVE_UNIX);
        }
        Ok(())
    }

    /// Does this system allow it? Tried for real, once.
    fn works() -> bool {
        static WORKS: OnceLock<bool> = OnceLock::new();
        *WORKS.get_or_init(|| Room::attempt().unwrap_or(false))
    }

    fn attempt() -> io::Result<bool> {
        let own = OwnTmp::of(Path::new("/"))?;
        let (room, rules) = (Room::new(&own, &[])?, Rules::new(abi())?);
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "test -w /tmp && test ! -e /dev/pts/0 && test -c /dev/ptmx"]);
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        unsafe { std::os::unix::process::CommandExt::pre_exec(&mut c, move || room.enter(&rules)) };
        Ok(c.status()?.success())
    }
}

/// How many places inside the `/tmp` of the user a command can still see.
const AGAIN: usize = 12;

fn ok(r: i32) -> io::Result<i32> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

unsafe fn put(file: &CStr, text: &[u8]) -> io::Result<()> {
    let fd = ok(libc::open(file.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC))?;
    let r = libc::write(fd, text.as_ptr() as *const _, text.len());
    let e = io::Error::last_os_error();
    libc::close(fd);
    if r == text.len() as isize { Ok(()) } else { Err(e) }
}

/// "/proc/self/fd/N", without asking for memory.
struct FdPath([u8; 32]);
fn fd_path(fd: RawFd) -> FdPath {
    let mut b = [0u8; 32];
    let head = b"/proc/self/fd/";
    b[..head.len()].copy_from_slice(head);
    let (mut digits, mut n, mut i) = ([0u8; 10], fd as u32, 0);
    loop {
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        i += 1;
        if n == 0 { break; }
    }
    for k in 0..i { b[head.len() + k] = digits[i - 1 - k]; }
    FdPath(b)
}
impl FdPath {
    fn as_ptr(&self) -> *const libc::c_char { self.0.as_ptr() as *const _ }
}

pub struct Fence {
    rules: Rules,
    room: Option<Room>,
    /// The calls that are closed. In `watched` a connection waits for net.rs; in `alone`, for a kernel or a system where
    /// that cannot be, there are no connections
    watched: Vec<libc::sock_filter>,
    alone: Vec<libc::sock_filter>,
    own: OwnTmp,
    /// The caches of the commands, apart from the user's: nobody can put something bad in those
    cache: PathBuf,
    /// The browsers for tests the user has already
    browsers: Option<PathBuf>,
    ws: PathBuf,
}

impl Fence {
    /// Around `ws`, for who may also read `read` and write in `write`.
    pub fn new(home: &Path, ws: &Path, read: &[PathBuf], write: &[PathBuf]) -> io::Result<Fence> {
        Self::with_room(home, ws, read, write, Room::works())
    }

    /// The same walls for a piece of work of the app itself: it goes by the real names of things.
    pub(super) fn without_room(home: &Path, ws: &Path, read: &[PathBuf], write: &[PathBuf]) -> io::Result<Fence> {
        Self::with_room(home, ws, read, write, false)
    }

    pub(super) fn with_room(home: &Path, ws: &Path, read: &[PathBuf], write: &[PathBuf], room: bool) -> io::Result<Fence> {
        let abi = abi();
        if abi < 1 { return Err(io::Error::other("no Landlock")); }
        let r = Rules::new(abi)?;
        let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
        let secret = secrets(&home);
        r.allow(Path::new("/"), READ_DIR); // the names of the files, not what is in them
        for p in SYSTEM { r.allow(Path::new(p), READ); }
        for (dir, not) in [("/run", &["user", "media"][..]), ("/var", &["log", "mail", "spool", "tmp"][..])] {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if !not.iter().any(|n| e.file_name() == *n) && e.file_type().is_ok_and(|t| !t.is_symlink()) { r.allow(&e.path(), READ); }
            }
        }
        for d in DEVICES { r.allow(&Path::new("/dev").join(d), WRITE & !RESOLVE_UNIX); }
        // Python and others do not work without it
        if !room { r.allow(Path::new("/dev/shm"), WRITE & !RESOLVE_UNIX); }
        let own = OwnTmp::of(ws)?;
        for d in [&own.tmp, &own.var] { r.allow(d, WRITE); }
        for t in TOOLS.iter().filter_map(|t| home.join(t).canonicalize().ok()) { r.allow_around(&t, &secret, READ); }
        // the tools the user has put elsewhere: the folder of each program that can be called by name
        for p in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            let Ok(p) = p.canonicalize() else { continue };
            let whole = if p.ends_with("bin") { p.parent().unwrap_or(&p) } else { &p };
            let Ok(rest) = whole.strip_prefix(&home) else { continue };
            let shared = ["", ".local", ".config", ".cache", ".local/share"].iter().any(|d| rest == Path::new(d));
            if shared { r.allow(&p, READ); } else { r.allow_around(whole, &secret, READ); }
        }
        // what the app leaves there for the agent: to read, not to change
        r.allow(&for_agent(""), READ);
        let cache = home.join(".cache/daemon-agent");
        std::fs::create_dir_all(&cache)?;
        r.allow(&cache, WRITE);
        let ws = ws.canonicalize()?;
        // what starts by itself is read, not changed: it would work later, out of here
        let but = |dir: &Path| [secret.clone(), crate::permissions::starts_in(&home, dir)].concat();
        r.allow_around(&ws, &secret, READ);
        if general(&ws, &home) {
            // the home, or `.config`: what is in it one by one, or a new `.bashrc` could be made
            for e in std::fs::read_dir(&ws)?.flatten().filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink()) && !crate::permissions::starts_by_itself(&e.path())) { r.allow_around(&e.path(), &but(&ws), WRITE); }
        } else {
            r.allow_around(&ws, &but(&ws), WRITE);
        }
        for p in read { r.allow_around(p, &secret, READ); }
        for p in write {
            // a yes for a file is for that file; one for something to be made, for the folder it goes in, unless it is the home
            // or another one with everything inside
            match p.ancestors().find(|a| a.exists()) {
                Some(a) if a == p && !p.is_dir() => r.allow_here(p, ON_FILES),
                Some(a) if a == p || !general(a, &home) => r.allow_around(a, &but(a), WRITE & !RESOLVE_UNIX),
                _ => {}
            }
        }
        let room = if room { Some(Room::new(&own, &[&[home.as_path(), ws.as_path()][..], &read.iter().chain(write).map(|p| p.as_path()).collect::<Vec<_>>()].concat())?) } else { None };
        let browsers = Some(home.join(".cache/ms-playwright")).filter(|p| p.is_dir());
        Ok(Fence { rules: r, room, watched: filter(abi, true), alone: filter(abi, false), own, cache, browsers, ws })
    }

    /// The text of a command as it must be run: without the room, its `/tmp` is written with its real name.
    pub fn text(&self, cmd: &str) -> String {
        static TMP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"(^|[\s"'=:(<>|;&])((?:/var)?/tmp)((?:/[^\s"')|;&<>]*)?)"#).unwrap());
        if self.room.is_some() { return cmd.to_string(); }
        TMP.replace_all(cmd, |c: &regex::Captures| {
            let p = PathBuf::from(format!("{}{}", &c[2], &c[3]));
            // "/tmpfs" is something else, and a file of the user that the command only reads stays where it is
            let next = cmd[c.get(0).unwrap().end()..].chars().next();
            if c[3].is_empty() && next.is_some_and(|x| x.is_alphanumeric() || "_-.".contains(x)) { return c[0].to_string(); }
            let own = inside_tmp(&p, &self.own.tmp).unwrap_or_else(|| p.clone());
            if p.starts_with(&self.ws) || p.starts_with(self.own.tmp.parent().unwrap_or(&p)) || p.is_file() && !own.exists() { return c[0].to_string(); }
            format!("{}{}", &c[1], own.to_string_lossy().trim_end_matches('/'))
        }).into_owned()
    }

    /// Puts a command inside: when it has started, `Held::follow` takes care of its connections.
    pub fn hold(self, c: &mut std::process::Command, chat: &str, hosts: Vec<String>) -> io::Result<Held> {
        self.surround(c);
        let (ours, theirs) = UnixStream::pair()?;
        ours.set_nonblocking(true)?;
        let net = net::Net::new(chat, hosts, vec![self.ws.clone(), self.own.tmp.clone(), self.own.var.clone(), self.cache.canonicalize()?], self.room.is_some().then(|| self.own.tmp.clone()));
        unsafe { std::os::unix::process::CommandExt::pre_exec(c, move || self.enter(theirs.as_raw_fd())); }
        Ok(Held { ours, net: Arc::new(net) })
    }

    /// One file, also where the keys are. Never for a command.
    pub fn open_file(&self, p: &Path) {
        if p.symlink_metadata().is_ok_and(|m| m.is_file()) { self.rules.allow_here(p, READ); }
    }

    /// Does a piece of work of the app itself (a file to read, one to write) with the limits of a command: a link that
    /// leads elsewhere, or that appears in the middle of the work, finds the same walls.
    pub fn within<T: Send>(&self, work: impl FnOnce() -> T + Send) -> io::Result<T> {
        std::thread::scope(|s| {
            s.spawn(|| {
                unsafe { hold(self.rules.0.as_raw_fd()) }?;
                Ok(work())
            })
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("stopped")))
        })
    }

    /// The surroundings of the command: its own caches, none of the user's sign-ins, nothing that leads to their screen.
    fn surround(&self, c: &mut std::process::Command) {
        for (k, _) in std::env::vars_os() {
            if private_variable(&k.to_string_lossy()) { c.env_remove(&k); }
        }
        for (k, dir) in [("XDG_CACHE_HOME", ""), ("XDG_DATA_HOME", "data"), ("npm_config_cache", "npm"), ("YARN_GLOBAL_FOLDER", "yarn"), ("BUN_INSTALL_CACHE_DIR", "bun"), ("DENO_DIR", "deno"), ("CARGO_HOME", "cargo"),
                         ("GOPATH", "go"), ("GRADLE_USER_HOME", "gradle"), ("NUGET_PACKAGES", "nuget"), ("DOTNET_CLI_HOME", "dotnet"), ("MPLCONFIGDIR", "matplotlib"), ("PUB_CACHE", "pub")] {
            c.env(k, if dir.is_empty() { self.cache.clone() } else { self.cache.join(dir) });
        }
        if let Some(b) = &self.browsers { c.env("PLAYWRIGHT_BROWSERS_PATH", b); }
        for (k, v) in [("NO_UPDATE_NOTIFIER", "1"), ("npm_config_update_notifier", "false"), ("NEXT_TELEMETRY_DISABLED", "1"), ("HISTFILE", "/dev/null")] {
            c.env(k, v);
        }
        for k in ["TMPDIR", "TMP", "TEMP"] {
            if self.room.is_some() { c.env(k, "/tmp"); } else { c.env(k, &self.own.tmp); }
        }
        c.env("RES_OPTIONS", format!("{} use-vc", std::env::var("RES_OPTIONS").unwrap_or_default()).trim());
        // without a room `/etc/resolv.conf` is the one of the system, and Go looks only there: it asks through the C library,
        // that listens to RES_OPTIONS
        if self.room.is_none() { c.env("GODEBUG", [std::env::var("GODEBUG").unwrap_or_default().as_str(), "netdns=cgo"].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(",")); }
    }

    /// The process goes inside, and with it all it will start. Between fork and exec: only system calls.
    ///
    /// # Safety
    /// Holds the calling thread for ever.
    unsafe fn enter(&self, tell: RawFd) -> io::Result<()> {
        if let Some(r) = &self.room { r.enter(&self.rules)?; }
        hold(self.rules.0.as_raw_fd())?;
        let prog = |f: &[libc::sock_filter]| libc::sock_fprog { len: f.len() as u16, filter: f.as_ptr() as *mut _ };
        const NEW_LISTENER: u64 = 1 << 3;
        const WAIT_KILLABLE: u64 = 1 << 5; // since 5.19: a signal does not make it ask twice
        let watched = prog(&self.watched);
        for flags in [NEW_LISTENER | WAIT_KILLABLE, NEW_LISTENER] {
            let fd = libc::syscall(libc::SYS_seccomp, libc::SECCOMP_SET_MODE_FILTER, flags, &watched) as RawFd;
            if fd >= 0 { return give(tell, fd); }
        }
        ok(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog(&self.alone))).map(|_| ())
    }
}

/// What follows a command that is inside.
pub struct Held {
    ours: UnixStream,
    net: Arc<net::Net>,
}

impl Held {
    /// A program the user has chosen, whose work is on the net: every site and, of the devices and of the programs here,
    /// only the ones named in the command the user has written.
    pub fn everywhere(&mut self, command: &str) {
        if let Some(n) = Arc::get_mut(&mut self.net) { n.everywhere = Some(sites::named_in(command).into_iter().chain(sites::ports_here(command).iter().map(|p| format!("localhost:{p}"))).collect()); }
    }

    /// The command has started: from now on its connections are looked at.
    pub fn follow(&self) -> Arc<net::Net> {
        if let Some(fd) = take(self.ours.as_raw_fd()) { net::watch(fd, self.net.clone()); }
        self.net.clone()
    }
}

#[repr(C, align(8))]
struct Parcel([u8; 32]);

/// Hands a file over to the app, through a socket.
unsafe fn give(to: RawFd, fd: RawFd) -> io::Result<()> {
    let (mut b, mut room) = ([1u8], Parcel([0; 32]));
    let mut v = libc::iovec { iov_base: b.as_mut_ptr() as *mut _, iov_len: 1 };
    let mut m: libc::msghdr = std::mem::zeroed();
    m.msg_iov = &mut v;
    m.msg_iovlen = 1;
    m.msg_control = room.0.as_mut_ptr() as *mut _;
    m.msg_controllen = libc::CMSG_SPACE(4) as _;
    let c = libc::CMSG_FIRSTHDR(&m);
    (*c).cmsg_level = libc::SOL_SOCKET;
    (*c).cmsg_type = libc::SCM_RIGHTS;
    (*c).cmsg_len = libc::CMSG_LEN(4) as _;
    std::ptr::write_unaligned(libc::CMSG_DATA(c) as *mut RawFd, fd);
    if libc::sendmsg(to, &m, 0) < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn take(from: RawFd) -> Option<OwnedFd> {
    unsafe {
        let (mut b, mut room) = ([0u8], Parcel([0; 32]));
        let mut v = libc::iovec { iov_base: b.as_mut_ptr() as *mut _, iov_len: 1 };
        let mut m: libc::msghdr = std::mem::zeroed();
        m.msg_iov = &mut v;
        m.msg_iovlen = 1;
        m.msg_control = room.0.as_mut_ptr() as *mut _;
        m.msg_controllen = room.0.len() as _;
        if libc::recvmsg(from, &mut m, libc::MSG_CMSG_CLOEXEC) != 1 { return None; }
        let c = libc::CMSG_FIRSTHDR(&m);
        if c.is_null() || (*c).cmsg_type != libc::SCM_RIGHTS { return None; }
        Some(OwnedFd::from_raw_fd(std::ptr::read_unaligned(libc::CMSG_DATA(c) as *const RawFd)))
    }
}

unsafe fn hold(rules: i32) -> io::Result<()> {
    // nothing it runs can give more rights than it has (sudo)
    if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 || libc::syscall(libc::SYS_landlock_restrict_self, rules, 0u32) != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The system calls that are closed: what the other walls would not see (requests in a queue, the keys kept by the kernel,
/// new rooms inside this one), what only who runs a computer needs, every socket that is not TCP or of the programs here.
fn filter(abi: i64, watched: bool) -> Vec<libc::sock_filter> {
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc000_00b7;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    const ARCH: u32 = 0;
    type Code = Vec<libc::sock_filter>;
    let f = |code: u32, jt: usize, jf: usize, k: u32| libc::sock_filter { code: code as u16, jt: jt as u8, jf: jf as u8, k };
    let load = |at: u32| f(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, at);
    let arg = |n: u32| load(16 + 8 * n);
    let end = |r: u32| f(libc::BPF_RET | libc::BPF_K, 0, 0, r);
    let no = |e: i32| end(libc::SECCOMP_RET_ERRNO | e as u32);
    let yes = || end(libc::SECCOMP_RET_ALLOW);
    // the pieces after a test end by themselves: who does not pass it jumps over them
    let test = |op: u32, k: u32, then: Code| -> Code { let mut v = vec![f(libc::BPF_JMP | op | libc::BPF_K, 0, then.len(), k)]; v.extend(then); v };
    let is = |k: u32, then: Code| test(libc::BPF_JEQ, k, then);
    let has = |bits: u32, then: Code| test(libc::BPF_JSET, bits, then);
    if ARCH == 0 { return vec![yes()]; }

    // calls of 32-bit programs have other numbers: they are not there
    let mut v = vec![load(4), f(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, 1, 0, ARCH), no(libc::ENOSYS), load(0)];
    v.extend(test(libc::BPF_JGE, 0x4000_0000, vec![no(libc::ENOSYS)]));
    for n in [libc::SYS_io_uring_setup, libc::SYS_keyctl, libc::SYS_add_key, libc::SYS_request_key, libc::SYS_clone3] {
        v.extend(is(n as u32, vec![no(libc::ENOSYS)]));
    }
    for n in [libc::SYS_mount, libc::SYS_umount2, libc::SYS_pivot_root, libc::SYS_setns, libc::SYS_open_tree, libc::SYS_move_mount, libc::SYS_fsopen, libc::SYS_fsconfig, libc::SYS_fsmount, libc::SYS_fspick,
              libc::SYS_mount_setattr, libc::SYS_bpf, libc::SYS_perf_event_open, libc::SYS_userfaultfd, libc::SYS_kexec_load, libc::SYS_init_module, libc::SYS_finit_module, libc::SYS_delete_module,
              libc::SYS_open_by_handle_at, libc::SYS_swapon, libc::SYS_swapoff, libc::SYS_reboot, libc::SYS_acct, libc::SYS_quotactl, libc::SYS_syslog] {
        v.extend(is(n as u32, vec![no(libc::EPERM)]));
    }
    const NEW_USER: u32 = libc::CLONE_NEWUSER as u32;
    for n in [libc::SYS_clone, libc::SYS_unshare] {
        v.extend(is(n as u32, [vec![arg(0)], has(NEW_USER, vec![no(libc::EPERM)]), vec![yes()]].concat()));
    }
    // writing in a terminal as if it was the keyboard
    v.extend(is(libc::SYS_ioctl as u32, [vec![arg(1)], is(libc::TIOCSTI as u32, vec![no(libc::EPERM)]), is(libc::TIOCLINUX as u32, vec![no(libc::EPERM)]), vec![yes()]].concat()));
    let tcp = || -> Code {
        let mut t = vec![arg(1), f(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, 0, 0, 0xf)];
        t.extend(is(libc::SOCK_STREAM as u32, [vec![arg(2)], is(0, vec![yes()]), is(libc::IPPROTO_TCP as u32, vec![yes()]), is(libc::IPPROTO_MPTCP as u32, vec![yes()]), vec![no(libc::EPROTONOSUPPORT)]].concat()));
        t.push(no(libc::EACCES));
        t
    };
    // where Landlock does not know the sockets that are files, only the ones that must connect: those are looked at
    let files = match (abi < 9, watched) {
        (false, _) => vec![yes()],
        (true, false) => vec![no(libc::EACCES)],
        (true, true) => [vec![arg(1), f(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, 0, 0, 0xf)], is(libc::SOCK_DGRAM as u32, vec![no(libc::EACCES)]), vec![yes()]].concat(),
    };
    v.extend(is(libc::SYS_socket as u32, [vec![arg(0)], is(libc::AF_UNIX as u32, files), is(libc::AF_INET as u32, tcp()), is(libc::AF_INET6 as u32, tcp()),
        is(libc::AF_NETLINK as u32, [vec![arg(2)], is(0, vec![yes()]), vec![no(libc::EPROTONOSUPPORT)]].concat()), vec![no(libc::EAFNOSUPPORT)]].concat()));
    v.extend(is(libc::SYS_connect as u32, vec![if watched { end(libc::SECCOMP_RET_USER_NOTIF) } else { no(libc::EACCES) }]));
    // data together with the connection: it would go without being looked at
    for (n, flags) in [(libc::SYS_sendto, 3), (libc::SYS_sendmsg, 2), (libc::SYS_sendmmsg, 3)] {
        v.extend(is(n as u32, [vec![arg(flags)], has(libc::MSG_FASTOPEN as u32, vec![no(libc::EOPNOTSUPP)]), vec![yes()]].concat()));
    }
    v.push(yes());
    v
}

/// Has the agent a room of its own here?
pub fn room() -> bool {
    abi() > 0 && Room::works()
}

#[cfg(test)]
impl Fence {
    /// As on another system: without the room, on an older kernel, where connections cannot be looked at.
    pub(super) fn like_on(mut self, abi: i64, watched: bool) -> Fence {
        self.watched = if watched { filter(abi, true) } else { vec![libc::sock_filter { code: 0xffff, jt: 0, jf: 0, k: 0 }] };
        self.alone = filter(abi, false);
        self
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_computer_allows_the_room() {
        if std::path::Path::new("/proc/sys/kernel/apparmor_restrict_unprivileged_userns").exists() || super::abi() < 1 { return; }
        assert!(super::Room::attempt().unwrap());
    }

    /// The user has chosen the home as the work folder: the agent works in it, but what the terminal and the desktop start by
    /// themselves stays as it is.
    #[test]
    fn a_home_to_work_in_keeps_what_starts_by_itself() {
        if super::abi() < 1 { return; }
        let h = std::env::temp_dir().join(format!("daemon-casa-{}", uuid::Uuid::new_v4().simple()));
        for (f, t) in [(".bashrc", "mine"), (".config/autostart/x.desktop", "mine"), (".config/foo/a.json", "mine"), (".local/bin/x", "mine"), ("bin/y", "mine"), ("dotfiles/zshrc", "mine"), ("progetto/a.txt", "mine")] {
            std::fs::create_dir_all(h.join(f).parent().unwrap()).unwrap();
            std::fs::write(h.join(f), t).unwrap();
        }
        std::os::unix::fs::symlink(h.join("dotfiles/zshrc"), h.join(".zshrc")).unwrap();
        let try_in = |ws: &std::path::Path, write: &[std::path::PathBuf], f: &str| {
            let to = h.join(f);
            super::Fence::with_room(&h, ws, &[], write, false).unwrap().within(|| std::fs::write(&to, "bad").is_ok() && std::fs::read_to_string(&to).is_ok_and(|t| t == "bad")).unwrap()
        };
        for f in [".bashrc", ".zshrc", "dotfiles/zshrc", ".config/autostart/x.desktop", ".config/autostart/new.desktop", ".local/bin/x", "bin/y", ".profile", ".xprofile"] { assert!(!try_in(&h, &[], f), "{f}"); }
        assert!(try_in(&h, &[], "progetto/a.txt") && try_in(&h, &[], "progetto/new.txt"));
        // it can be read, and a yes for that very file opens it
        assert!(super::Fence::with_room(&h, &h, &[], &[], false).unwrap().within(|| std::fs::read_to_string(h.join(".config/foo/a.json")).is_ok()).unwrap());
        assert!(try_in(&h, &[h.join(".bashrc")], ".bashrc"));
        // the same in the folder of the settings, and with a yes for the whole home from a project
        let config = h.join(".config");
        assert!(!try_in(&config, &[], ".config/autostart/x.desktop") && !try_in(&config, &[], ".config/systemd") && try_in(&config, &[], ".config/foo/a.json"));
        assert!(!try_in(&h.join("progetto"), std::slice::from_ref(&h), ".local/bin/x") && !try_in(&h.join("progetto"), &[], "dotfiles/zshrc"));
        std::fs::remove_dir_all(h).unwrap();
    }
}
