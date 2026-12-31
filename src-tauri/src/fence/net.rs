//! The connections of the commands of the agent. A program inside the fence cannot connect by itself: its `connect` stops
//! in the kernel (seccomp), and it is made from here, on its own socket, when the place is one it may reach:
//! - the programs the agent has started on this computer;
//! - the sites of package managers and of code, the ones the command names, the ones the user has said yes to.
//!
//! Not the other programs of the user that listen on this computer, not the devices of the house, not an unknown site.
//! Names are known because the questions to the DNS pass from here too; everything that is not TCP does not go out.
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use super::sites;

/// What one command may reach, and what it has tried.
pub struct Net {
    chat: String,
    /// The sites its text names (not the devices of the house: those only after a yes)
    hosts: Vec<String>,
    /// Where the sockets of its own programs are (work folder, `/tmp`, caches), and what `/tmp` really is, in a room of its own
    places: Vec<PathBuf>,
    tmp: Option<PathBuf>,
    /// The addresses a permitted name has led to
    names: Mutex<HashMap<IpAddr, String>>,
    refused: Mutex<Vec<String>>,
    busy: AtomicUsize,
    /// Every site of the web, and these places at home (a plugin: the user has written its command)
    pub(super) everywhere: Option<Vec<String>>,
}

enum Way {
    Go,
    Dns,
    No(String),
}

impl Net {
    pub fn new(chat: &str, hosts: Vec<String>, places: Vec<PathBuf>, tmp: Option<PathBuf>) -> Net {
        Net { chat: chat.into(), hosts: hosts.into_iter().filter(|h| !sites::near(h)).collect(), places, tmp, names: Mutex::default(), refused: Mutex::default(), busy: AtomicUsize::new(0), everywhere: None }
    }

    /// The places it could not reach, in the order it tried them.
    pub fn refused(&self) -> Vec<String> {
        self.refused.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn refuse(&self, what: String) {
        let mut l = self.refused.lock().unwrap_or_else(|e| e.into_inner());
        // "api.x.y", then "api.x.y.lan" because the first was not found: it is the same attempt
        if l.len() < 12 && !l.iter().any(|x| *x == what || what.starts_with(&format!("{x}."))) {
            l.push(what);
        }
    }

    fn may(&self, host: &str) -> bool {
        self.hosts.iter().any(|h| sites::covers(h, host)) || sites::granted(&self.chat, host) || !sites::near(host) && (sites::known(host) || self.everywhere.is_some() || sites::all())
    }

    /// A place at home the user has said yes to.
    fn given(&self, at: &str) -> bool {
        sites::granted(&self.chat, at) || self.everywhere.as_ref().is_some_and(|l| l.iter().any(|x| x == at))
    }

    /// `pid`: who asks.
    fn way(&self, to: SocketAddr, pid: u32) -> Way {
        let (ip, port) = (to.ip().to_canonical(), to.port());
        if port == 53 {
            return Way::Dns;
        }
        if ip.is_unspecified() || ip.is_loopback() || TcpListener::bind((ip, 0)).is_ok() {
            // nobody there: the program hears it from the system
            let at = format!("localhost:{port}");
            return if crate::shell::own_port(Some(ip), port, Some(pid as i32)) != Some(false) || self.given(&at) { Way::Go } else { Way::No(at) };
        }
        let name = self.names.lock().unwrap_or_else(|e| e.into_inner()).get(&ip).cloned();
        let at = ip.to_string();
        // a name of the web that leads into the house is a trick
        let near = sites::near(&at);
        let fine = self.may(&at) || name.as_ref().is_some_and(|n| !near || self.given(n)) || near && self.given(&at);
        if fine { Way::Go } else { Way::No(name.filter(|_| !near).unwrap_or(at)) }
    }

    /// Makes the connection a program has asked for. The answer is the one of the system call.
    fn connect(self: &Arc<Self>, n: &Notif, listener: RawFd) -> i64 {
        let mut a = [0u8; 128];
        let len = (n.args[2] as usize).min(a.len());
        if len < 2 || read_memory(n.pid, n.args[1], &mut a[..len]).is_err() {
            return -(libc::EFAULT as i64);
        }
        let Ok(sock) = borrow(n.pid, n.args[0] as i32) else { return -(libc::EACCES as i64) };
        // the number of a process can be given to another one: is it still waiting?
        if unsafe { libc::ioctl(listener, ID_VALID as _, &n.id) } != 0 {
            return 0;
        }
        let mut kind = 0i32;
        let mut size = 4u32;
        unsafe { libc::getsockopt(sock.as_raw_fd(), libc::SOL_SOCKET, libc::SO_DOMAIN, &mut kind as *mut _ as *mut _, &mut size) };
        let made = match kind {
            libc::AF_INET | libc::AF_INET6 => match address(&a[..len]) {
                // back to no address
                None => raw_connect(&sock, &a[..len]),
                Some(to) => match self.way(to, n.pid) {
                    Way::Go => raw_connect(&sock, &a[..len]),
                    Way::Dns => self.to_dns(&sock, kind),
                    Way::No(what) => {
                        self.refuse(what);
                        Err(io::Error::from_raw_os_error(libc::EACCES))
                    }
                },
            },
            libc::AF_UNIX => self.to_program(&sock, n.pid, &a[2..len]),
            libc::AF_NETLINK => raw_connect(&sock, &a[..len]),
            _ => Err(io::Error::from_raw_os_error(libc::EACCES)),
        };
        made.map_or_else(|e| -(e.raw_os_error().unwrap_or(libc::EACCES) as i64), |_| 0)
    }

    /// A socket that is a file: only the ones its own programs have made.
    fn to_program(&self, sock: &OwnedFd, pid: u32, name: &[u8]) -> io::Result<()> {
        let no = || io::Error::from_raw_os_error(libc::EACCES);
        // one with no file: nobody is there. (Who draws windows asks there first, and only after this answer tries the file)
        let name = name.split(|b| *b == 0).next().filter(|n| !n.is_empty()).ok_or_else(|| io::Error::from_raw_os_error(libc::ECONNREFUSED))?;
        let p = Path::new(std::ffi::OsStr::from_bytes(name));
        let p = if p.is_absolute() { p.to_path_buf() } else { std::fs::read_link(format!("/proc/{pid}/cwd"))?.join(p) };
        let real = self.tmp.as_ref().and_then(|t| super::inside_tmp(&p, t)).unwrap_or(p).canonicalize()?;
        if !self.places.iter().any(|d| real.starts_with(d)) {
            return Err(no());
        }
        let c = std::ffi::CString::new(real.as_os_str().as_bytes()).map_err(|_| no())?;
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW) };
        if fd < 0 { return Err(io::Error::last_os_error()); }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut a = (libc::AF_UNIX as u16).to_ne_bytes().to_vec();
        a.extend(format!("/proc/self/fd/{}\0", fd.as_raw_fd()).bytes());
        raw_connect(sock, &a)
    }

    /// The question about a name goes to `answer` instead of the server it was for.
    fn to_dns(self: &Arc<Self>, sock: &OwnedFd, kind: i32) -> io::Result<()> {
        let here = |port: u16| {
            let ip = if kind == libc::AF_INET { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()) };
            raw_address(SocketAddr::new(ip, port))
        };
        let a = here(0);
        if unsafe { libc::bind(sock.as_raw_fd(), a.as_ptr() as *const _, a.len() as u32) } != 0 { return Err(io::Error::last_os_error()); }
        let (mut b, mut n) = ([0u8; 128], 128u32);
        if unsafe { libc::getsockname(sock.as_raw_fd(), b.as_mut_ptr() as *mut _, &mut n) } != 0 { return Err(io::Error::last_os_error()); }
        let port = address(&b[..n as usize]).map_or(0, |x| x.port());
        ASKING.lock().unwrap_or_else(|e| e.into_inner()).insert(port, self.clone());
        let res = raw_connect(sock, &here(dns_port()?));
        if let Err(ref e) = res {
            if e.raw_os_error() != Some(libc::EINPROGRESS) {
                ASKING.lock().unwrap_or_else(|e| e.into_inner()).remove(&port);
            }
        }
        res
    }

    fn answer(&self, question: &[u8]) -> Option<Vec<u8>> {
        let (name, end) = asked_name(question)?;
        if !self.may(&name) {
            self.refuse(name);
            return Some(not_found(question, end));
        }
        let a = ask_server(question)?;
        let mut l = self.names.lock().unwrap_or_else(|e| e.into_inner());
        for ip in addresses(&a) {
            l.insert(ip, name.clone());
        }
        Some(a)
    }
}

// ---------------------------------------------------------------- the calls that wait in the kernel

#[repr(C)]
struct Notif { id: u64, pid: u32, flags: u32, nr: i32, arch: u32, at: u64, args: [u64; 6] }
#[repr(C)]
struct Reply { id: u64, val: i64, error: i32, flags: u32 }
const RECV: u64 = 0xc050_2100;
const SEND: u64 = 0xc018_2101;
const ID_VALID: u64 = 0x4008_2102;
/// Connections being made at the same time for a command.
const MANY: usize = 256;

/// Follows a command until the last of its programs has ended.
pub fn watch(listener: OwnedFd, net: Arc<Net>) {
    let _ = std::thread::Builder::new().name("daemon-rete".into()).spawn(move || {
        let listener = Arc::new(listener);
        loop {
            let mut p = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut p, 1, -1) };
            if r < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted { continue; }
            if r < 0 || p.revents & libc::POLLIN == 0 { break; }
            let mut n: Notif = unsafe { std::mem::zeroed() };
            if unsafe { libc::ioctl(listener.as_raw_fd(), RECV as _, &mut n) } != 0 { continue; } // it did not wait
            let (l, net_w) = (listener.clone(), net.clone());
            // a site can take long to answer: the other connections do not wait for it
            let many = net_w.busy.fetch_add(1, Ordering::SeqCst) >= MANY;
            let id = n.id;
            let work = move || {
                let r = if many { -(libc::EAGAIN as i64) } else { net_w.connect(&n, l.as_raw_fd()) };
                reply(&l, n.id, r);
                net_w.busy.fetch_sub(1, Ordering::SeqCst);
            };
            if many {
                work();
            } else if std::thread::Builder::new().stack_size(128 << 10).spawn(work).is_err() {
                net.busy.fetch_sub(1, Ordering::SeqCst);
                reply(&listener, id, -(libc::EAGAIN as i64));
            }
        }
    });
}

fn reply(listener: &OwnedFd, id: u64, r: i64) {
    let a = Reply { id, val: 0, error: r as i32, flags: 0 };
    unsafe { libc::ioctl(listener.as_raw_fd(), SEND as _, &a) };
}

fn read_memory(pid: u32, at: u64, to: &mut [u8]) -> io::Result<()> {
    let l = libc::iovec { iov_base: to.as_mut_ptr() as *mut _, iov_len: to.len() };
    let r = libc::iovec { iov_base: at as *mut _, iov_len: to.len() };
    let n = unsafe { libc::process_vm_readv(pid as i32, &l, 1, &r, 1, 0) };
    if n == to.len() as isize { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The same socket the program has, not a new one.
fn borrow(tid: u32, fd: i32) -> io::Result<OwnedFd> {
    const THREAD: i32 = libc::O_EXCL; // since 6.9
    let open = |pid: i32, flags: i32| unsafe { libc::syscall(libc::SYS_pidfd_open, pid, flags) } as i32;
    let mut p = open(tid as i32, THREAD);
    if p < 0 {
        let of = std::fs::read_to_string(format!("/proc/{tid}/status")).unwrap_or_default();
        p = open(of.lines().find_map(|l| l.strip_prefix("Tgid:")).and_then(|v| v.trim().parse().ok()).unwrap_or(tid as i32), 0);
    }
    if p < 0 { return Err(io::Error::last_os_error()); }
    let p = unsafe { OwnedFd::from_raw_fd(p) };
    let s = unsafe { libc::syscall(libc::SYS_pidfd_getfd, p.as_raw_fd(), fd, 0) } as i32;
    if s < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(s) }) }
}

fn raw_connect(s: &OwnedFd, a: &[u8]) -> io::Result<()> {
    if unsafe { libc::connect(s.as_raw_fd(), a.as_ptr() as *const _, a.len() as u32) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// `sockaddr_in` and `sockaddr_in6`, as they are in memory.
fn address(a: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes([*a.get(2)?, *a.get(3)?]);
    match u16::from_ne_bytes([a[0], a[1]]) as i32 {
        libc::AF_INET => Some(SocketAddr::new(IpAddr::from(<[u8; 4]>::try_from(a.get(4..8)?).ok()?), port)),
        libc::AF_INET6 => Some(SocketAddr::new(IpAddr::from(<[u8; 16]>::try_from(a.get(8..24)?).ok()?), port)),
        _ => None,
    }
}

fn raw_address(a: SocketAddr) -> Vec<u8> {
    let (family, mut v) = (if a.is_ipv4() { libc::AF_INET } else { libc::AF_INET6 }, Vec::with_capacity(28));
    v.extend((family as u16).to_ne_bytes());
    v.extend(a.port().to_be_bytes());
    match a.ip() {
        IpAddr::V4(ip) => { v.extend(ip.octets()); v.extend([0; 8]); }
        IpAddr::V6(ip) => { v.extend([0; 4]); v.extend(ip.octets()); v.extend([0; 4]); }
    }
    v
}

// ---------------------------------------------------------------- names

/// Who is about to ask, by the port it asks from.
static ASKING: LazyLock<Mutex<HashMap<u16, Arc<Net>>>> = LazyLock::new(Default::default);

fn dns_port() -> io::Result<u16> {
    static PORT: OnceLock<u16> = OnceLock::new();
    if let Some(p) = PORT.get() { return Ok(*p); }
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = l.local_addr()?.port();
    if PORT.set(port).is_ok() {
        std::thread::Builder::new().name("daemon-nomi".into()).spawn(move || {
            for s in l.incoming().flatten() {
                let who = s.peer_addr().ok().and_then(|a| ASKING.lock().unwrap_or_else(|e| e.into_inner()).remove(&a.port()));
                if let Some(net) = who { let _ = std::thread::Builder::new().stack_size(256 << 10).spawn(move || talk(s, &net)); }
            }
        })?;
    }
    Ok(*PORT.get().unwrap_or(&port))
}

fn talk(mut s: TcpStream, net: &Net) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let mut size = [0u8; 2];
    while s.read_exact(&mut size).is_ok() {
        let mut q = vec![0u8; u16::from_be_bytes(size) as usize];
        if s.read_exact(&mut q).is_err() { break; }
        let Some(a) = net.answer(&q) else { break };
        let mut out = (a.len() as u16).to_be_bytes().to_vec();
        out.extend(a);
        if s.write_all(&out).is_err() { break; }
    }
}

fn server() -> SocketAddr {
    let t = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let ip = t.lines().filter_map(|l| l.trim().strip_prefix("nameserver")).find_map(|v| v.split_whitespace().next()?.split('%').next()?.parse().ok());
    SocketAddr::new(ip.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)), 53)
}

fn ask_server(q: &[u8]) -> Option<Vec<u8>> {
    let to = server();
    for _ in 0..2 {
        let s = UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        s.connect(to).ok()?;
        s.send(q).ok()?;
        let mut b = vec![0u8; 65_535];
        let Ok(n) = s.recv(&mut b) else { continue };
        b.truncate(n);
        if n < 12 || b[..2] != q[..2] { continue; }
        if b[2] & 2 == 0 { return Some(b); }
        break; // cut: the whole of it by TCP
    }
    let mut s = TcpStream::connect_timeout(&to, Duration::from_secs(4)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(4))).ok()?;
    s.write_all(&[&(q.len() as u16).to_be_bytes()[..], q].concat()).ok()?;
    let mut size = [0u8; 2];
    s.read_exact(&mut size).ok()?;
    let mut b = vec![0u8; u16::from_be_bytes(size) as usize];
    s.read_exact(&mut b).ok()?;
    Some(b)
}

/// The name a question is about, and where the question ends.
fn asked_name(q: &[u8]) -> Option<(String, usize)> {
    if q.len() < 17 || u16::from_be_bytes([q[4], q[5]]) != 1 { return None; }
    let (mut at, mut name) = (12, String::new());
    loop {
        let n = *q.get(at)? as usize;
        at += 1;
        if n == 0 { break; }
        if n > 63 { return None; }
        if !name.is_empty() { name.push('.'); }
        name.push_str(&String::from_utf8_lossy(q.get(at..at + n)?).to_lowercase());
        at += n;
    }
    (q.len() >= at + 4).then_some((name, at + 4))
}

/// "There is no such name": the program gives up at once.
fn not_found(q: &[u8], end: usize) -> Vec<u8> {
    let mut a = q[..end].to_vec();
    a[2] = 0x80 | q[2] & 0x79;
    a[3] = 0x83;
    a[6..12].fill(0);
    a
}

/// The addresses in an answer.
fn addresses(a: &[u8]) -> Vec<IpAddr> {
    fn skip(a: &[u8], mut at: usize) -> Option<usize> {
        loop {
            match *a.get(at)? as usize {
                0 => return Some(at + 1),
                n if n >= 0xc0 => return Some(at + 2),
                n => at += n + 1,
            }
        }
    }
    let go = || -> Option<Vec<IpAddr>> {
        let count = |i: usize| Some(u16::from_be_bytes([*a.get(i)?, *a.get(i + 1)?]));
        let mut at = 12;
        for _ in 0..count(4)? { at = skip(a, at)? + 4; }
        let mut out = Vec::new();
        for _ in 0..count(6)? {
            at = skip(a, at)?;
            let (kind, n) = (count(at)?, count(at + 8)? as usize);
            let data = a.get(at + 10..at + 10 + n)?;
            match (kind, n) {
                (1, 4) => out.push(IpAddr::from(<[u8; 4]>::try_from(data).ok()?)),
                (28, 16) => out.push(IpAddr::from(<[u8; 16]>::try_from(data).ok()?).to_canonical()),
                _ => {}
            }
            at += 10 + n;
        }
        Some(out)
    };
    go().unwrap_or_default()
}

/// For the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn broken(s: &str) {
    let b = s.as_bytes();
    if let Some((_, end)) = asked_name(b) { not_found(b, end); }
    addresses(b);
    if b.len() > 1 { address(b); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(name: &str) -> Vec<u8> {
        let mut q = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in name.split('.') { q.push(l.len() as u8); q.extend(l.bytes()); }
        q.extend([0, 0, 1, 0, 1]);
        q
    }

    #[test]
    fn questions_and_answers_about_names() {
        let q = question("Registry.npmjs.org");
        let (name, end) = asked_name(&q).unwrap();
        assert_eq!((name.as_str(), end), ("registry.npmjs.org", q.len()));
        let no = not_found(&q, end);
        assert_eq!((&no[..2], no[3] & 15, no.len()), (&q[..2], 3, q.len()));
        // a CNAME, then an address with the name compressed, then one of version 6
        let mut a = q.clone();
        a[2] = 0x81;
        a[7] = 3;
        a.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 4, 1, b'x', 0xc0, 21]);
        a.extend([0xc0, 40, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 104, 16, 1, 35]);
        a.extend([0xc0, 40, 0, 28, 0, 1, 0, 0, 0, 9, 0, 16, 0x26, 6, 0x47, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(addresses(&a), ["104.16.1.35".parse::<IpAddr>().unwrap(), "2606:4700::1".parse().unwrap()]);
        assert!(addresses(&a[..a.len() - 3]).is_empty() && addresses(&[]).is_empty());
    }

    #[test]
    fn addresses_as_the_kernel_writes_them() {
        for a in ["127.0.0.1:80", "8.8.4.4:65535", "[2606:4700::1]:443"] {
            let a: SocketAddr = a.parse().unwrap();
            assert_eq!(address(&raw_address(a)), Some(a));
        }
        assert_eq!(address(&[0, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn where_a_program_may_connect() {
        let chat = format!("net-{}", uuid::Uuid::new_v4());
        let n = Net::new(&chat, vec!["example.com".into()], vec![], None);
        let go = |ip: &str, port: u16| matches!(n.way(SocketAddr::new(ip.parse().unwrap(), port), 1), Way::Go);
        for h in ["example.com", "www.example.com", "registry.npmjs.org", "objects.githubusercontent.com"] { assert!(n.may(h), "{h}"); }
        for h in ["example.com.evil.test", "notexample.com", "evil.test", "npmjs.org.evil.test", "fritz.box", "router", "192.168.1.1", "8.8.8.8", ""] { assert!(!n.may(h), "{h}"); }
        // an address is reached only when a permitted name has led to it
        assert!(!go("93.184.216.34", 443));
        n.names.lock().unwrap().insert("93.184.216.34".parse().unwrap(), "example.com".into());
        assert!(go("93.184.216.34", 443) && go("::ffff:93.184.216.34", 443));
        // a name that leads into the house, a name server, the devices around
        n.names.lock().unwrap().insert("192.168.1.1".parse().unwrap(), "registry.npmjs.org".into());
        for ip in ["192.168.1.1", "10.0.0.7", "169.254.169.254", "100.100.100.100", "fe80::1", "1.1.1.1"] { assert!(!go(ip, 80), "{ip}"); }
        assert!(matches!(n.way("192.168.1.1:53".parse().unwrap(), 1), Way::Dns));
        sites::grant(&chat, "192.168.1.1");
        assert!(go("192.168.1.1", 80));
        // this computer: a program that is not of the agent, one nobody has started
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(!go("127.0.0.1", port) && !go("::ffff:127.0.0.1", port) && !go("0.0.0.0", port));
        sites::grant(&chat, &format!("localhost:{port}"));
        assert!(go("127.0.0.1", port));
        n.refuse("api.x.y".into());
        n.refuse("api.x.y.lan".into());
        n.refuse("api.x.y".into());
        assert_eq!(n.refused(), ["api.x.y"]);
    }

    /// For real: a program inside the fence that reads a page of the web and one it may not.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn a_known_site_and_an_unknown_one() {
        let ws = std::env::temp_dir().join(format!("daemon-rete-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&ws).unwrap();
        let py = |u: &str| format!("python3 -c \"import urllib.request as r; h='{u}'; print(r.urlopen('https' + '://' + h, timeout=9).status)\"");
        for (site, fine) in [("registry.npmjs.org/left-pad", true), ("example.org", false)] {
            let j = crate::shell::start(&ws, &py(site), "net-real", &crate::fence::Reach::inside()).await.unwrap();
            j.wait(Duration::from_secs(20)).await;
            let r = j.report();
            assert_eq!(r.contains("200"), fine, "{r}");
            assert!(!r.contains("example.org:"));
            assert_eq!(r.contains("stopped the connections to example.org"), !fine, "{r}");
        }
        std::fs::remove_dir_all(ws).unwrap();
    }
}
