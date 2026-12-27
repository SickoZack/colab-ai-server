//! Something for Xwayland to show itself on. Xwayland is an X server that draws in a window of a Wayland desktop: here the
//! desktop is this file, that says yes to everything, draws nothing and shows nothing to anybody. What is on the screen is
//! asked to the X server (x11.rs). It is spoken to by programs of the agent: whatever they send, nothing is done with it.
use std::collections::HashMap;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Is { Registry, Compositor, Shm, Pool, Buffer, Surface, Region, Output, Shell, Positioner, XdgSurface, Toplevel, Sub, SubSurface, Other }

/// What there is on this desktop: name, version, what it becomes.
const GLOBALS: &[(&str, u32, Is)] = &[("wl_compositor", 4, Is::Compositor), ("wl_shm", 1, Is::Shm), ("wl_output", 3, Is::Output), ("xdg_wm_base", 1, Is::Shell), ("wl_subcompositor", 1, Is::Sub)];
/// More things than any X server makes: who asks for them is not one.
const MOST: usize = 4096;
const BIGGEST: usize = 65_532;

struct Guest { wire: UnixStream, things: HashMap<u32, Is>, serial: u32, size: (i32, i32), out: Vec<u8> }

/// One guest at a time, until the socket goes away or `size` is no longer wanted.
pub fn serve(door: UnixListener, size: (i32, i32), on: impl Fn() -> bool) {
    let _ = door.set_nonblocking(true);
    while on() {
        match door.accept() {
            Ok((wire, _)) => { let _ = wire.set_nonblocking(false); let _ = wire.set_read_timeout(Some(Duration::from_millis(16))); let _ = wire.set_write_timeout(Some(Duration::from_secs(2))); let _ = Guest { wire, things: HashMap::new(), serial: 1, size, out: vec![] }.stay(&on); }
            Err(_) => std::thread::sleep(Duration::from_millis(15)),
        }
    }
}

/// Reads bytes; the files that come with them (the memory of the pictures) are closed at once.
fn take(wire: &UnixStream, buf: &mut [u8]) -> io::Result<usize> {
    let mut space = [0u64; 64];
    let mut iov = libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: buf.len() };
    // SAFETY: the buffers live as long as the call, and their lengths are the ones given
    unsafe {
        let mut m: libc::msghdr = std::mem::zeroed();
        (m.msg_iov, m.msg_iovlen, m.msg_control, m.msg_controllen) = (&mut iov, 1, space.as_mut_ptr().cast(), std::mem::size_of_val(&space) as _);
        let n = libc::recvmsg(wire.as_raw_fd(), &mut m, libc::MSG_CMSG_CLOEXEC);
        if n < 0 { return Err(io::Error::last_os_error()); }
        let mut c = libc::CMSG_FIRSTHDR(&m);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let count = ((*c).cmsg_len as usize).saturating_sub(libc::CMSG_LEN(0) as usize) / 4;
                for i in 0..count { libc::close(std::ptr::read_unaligned(libc::CMSG_DATA(c).cast::<i32>().add(i))); }
            }
            c = libc::CMSG_NXTHDR(&m, c);
        }
        Ok(n as usize)
    }
}

impl Guest {
    fn stay(mut self, on: &impl Fn() -> bool) -> io::Result<()> {
        let (mut had, mut buf, mut drawn) = (Vec::<u8>::new(), vec![0u8; 65_536], Vec::<u32>::new());
        while on() {
            match take(&self.wire, &mut buf) {
                Ok(0) => return Ok(()),
                Ok(n) => had.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e),
            }
            let mut at = 0;
            while had.len() - at >= 8 {
                let (id, head) = (word(&had, at), word(&had, at + 4));
                let (len, op) = ((head >> 16) as usize, head & 0xffff);
                if !(8..=BIGGEST).contains(&len) || len % 4 != 0 || self.things.len() > MOST { return Err(io::ErrorKind::InvalidData.into()); }
                if had.len() - at < len { break; }
                self.hear(id, op, &had[at + 8..at + len], &mut drawn);
                at += len;
            }
            had.drain(..at);
            // the pictures are "shown" sixty times a second at most: the X server does not run after itself
            if !drawn.is_empty() {
                std::thread::sleep(Duration::from_millis(8));
                for cb in drawn.drain(..) { let n = self.next(); self.tell(cb, 0, &[n]); self.gone(cb); }
            }
            if !self.out.is_empty() { let o = std::mem::take(&mut self.out); self.wire.write_all(&o)?; }
        }
        Ok(())
    }

    fn next(&mut self) -> u32 { self.serial = self.serial.wrapping_add(1); self.serial }
    fn tell(&mut self, id: u32, op: u32, args: &[u32]) {
        for w in [id, ((8 + args.len() as u32 * 4) << 16) | op].iter().chain(args) { self.out.extend_from_slice(&w.to_ne_bytes()); }
    }
    fn gone(&mut self, id: u32) { self.things.remove(&id); self.tell(1, 1, &[id]); } // wl_display.delete_id

    fn hear(&mut self, id: u32, op: u32, a: &[u8], drawn: &mut Vec<u32>) {
        let arg = |i: usize| if a.len() >= i * 4 + 4 { word(a, i * 4) } else { 0 };
        if id == 1 { // wl_display: sync, get_registry
            let new = arg(0);
            if op == 0 { let n = self.next(); self.tell(new, 0, &[n]); self.tell(1, 1, &[new]); }
            if op == 1 {
                self.things.insert(new, Is::Registry);
                for (i, (name, version, _)) in GLOBALS.iter().enumerate() {
                    let mut v = vec![i as u32 + 1]; v.extend(text(name)); v.push(*version); self.tell(new, 0, &v);
                }
            }
            return;
        }
        let Some(&is) = self.things.get(&id) else { return };
        match (is, op) {
            (Is::Registry, 0) => { // bind(name, interface, version, id)
                if a.len() < 12 { return; }
                let (Some(&(_, _, what)), version, new) = (GLOBALS.get((arg(0) as usize).wrapping_sub(1)), word(a, a.len() - 8), word(a, a.len() - 4)) else { return };
                self.things.insert(new, what);
                match what {
                    Is::Shm => for f in [0, 1] { self.tell(new, 0, &[f]); }, // ARGB, XRGB
                    Is::Output => {
                        let (w, h) = (self.size.0 as u32, self.size.1 as u32);
                        let mut v = vec![0, 0, w / 4, h / 4, 0]; v.extend(text("Daemon")); v.extend(text("screen")); v.push(0);
                        self.tell(new, 0, &v); self.tell(new, 1, &[3, w, h, 60_000]);
                        if version >= 2 { self.tell(new, 3, &[1]); self.tell(new, 2, &[]); }
                    }
                    _ => {}
                }
            }
            (Is::Compositor, 0) => { self.things.insert(arg(0), Is::Surface); }
            (Is::Compositor, 1) => { self.things.insert(arg(0), Is::Region); }
            (Is::Shm, 0) => { self.things.insert(arg(0), Is::Pool); }
            (Is::Pool, 0) => { self.things.insert(arg(0), Is::Buffer); }
            (Is::Pool, 1) | (Is::Buffer, 0) | (Is::Surface, 0) | (Is::Region, 0) | (Is::Positioner, 0) | (Is::XdgSurface, 0) | (Is::Toplevel, 0) | (Is::SubSurface, 0) => self.gone(id),
            (Is::Surface, 1) if arg(0) != 0 => self.tell(arg(0), 0, &[]), // attach: the picture is given back, nobody looks at it
            (Is::Surface, 3) => { self.things.insert(arg(0), Is::Other); if drawn.len() < 64 { drawn.push(arg(0)); } } // frame
            (Is::Shell, 1) => { self.things.insert(arg(0), Is::Positioner); }
            (Is::Shell, 2) => { self.things.insert(arg(0), Is::XdgSurface); }
            (Is::XdgSurface, 1) => { // get_toplevel: as big as it wants, and it can begin
                let new = arg(0); self.things.insert(new, Is::Toplevel);
                self.tell(new, 0, &[0, 0, 0]); let n = self.next(); self.tell(id, 0, &[n]);
            }
            (Is::Sub, 1) => { self.things.insert(arg(0), Is::SubSurface); }
            _ => {}
        }
    }
}

fn word(b: &[u8], at: usize) -> u32 { b.get(at..at + 4).map_or(0, |x| u32::from_ne_bytes([x[0], x[1], x[2], x[3]])) }
/// A text as Wayland wants it: its length, the bytes, a zero, up to a multiple of four.
fn text(s: &str) -> Vec<u32> {
    let mut b = s.as_bytes().to_vec(); b.push(0);
    let n = b.len() as u32; while !b.len().is_multiple_of(4) { b.push(0); }
    std::iter::once(n).chain(b.chunks(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))).collect()
}
