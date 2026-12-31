//! The eyes, the hands and the window manager of the screen of the agent: a small client of its X server, with only the
//! requests that are needed. The server runs among the programs of the agent: what it says is read with limits, and one
//! that stops answering is left there.
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(4);
/// The longest answer: a picture of the biggest screen.
const LONGEST: usize = 40 << 20;
const SHIFT: u32 = 0xffe1;
const CTRL: u32 = 0xffe3;
const ALT: u32 = 0xffe9;

pub struct X {
    wire: UnixStream,
    seq: u16,
    base: u32,
    made: u32,
    pub root: u32,
    pub size: (u16, u16),
    /// The numbers of the two extensions: the one that moves mouse and keys, the one of the keyboard
    test: u8,
    board: u8,
    keys: Keys,
    events: VecDeque<[u8; 32]>,
    atoms: HashMap<&'static str, u32>,
}

/// The keyboard: which key gives which sign. The signs that are on no key are put on the free ones.
#[derive(Default)]
struct Keys { min: u8, per: usize, signs: Vec<u32>, free: Vec<u8>, lent: VecDeque<(u32, u8)> }

pub struct Shot { pub w: usize, pub h: usize, pub rgb: Vec<u8> }

#[derive(Clone, Debug, PartialEq)]
pub struct Win { pub id: u32, pub x: i32, pub y: i32, pub w: i32, pub h: i32, pub title: String, /** A menu, a hint: no window manager for it */ pub loose: bool }

fn u16_at(b: &[u8], i: usize) -> u16 { b.get(i..i + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]])) }
fn u32_at(b: &[u8], i: usize) -> u32 { b.get(i..i + 4).map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]])) }
fn i16_at(b: &[u8], i: usize) -> i32 { u16_at(b, i) as i16 as i32 }
fn bad(why: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, why.to_string()) }
/// Numbers one after the other, as they go in a request.
fn words(v: &[u32]) -> Vec<u8> { v.iter().flat_map(|n| n.to_le_bytes()).collect() }

impl X {
    pub fn enter(mut wire: UnixStream) -> io::Result<X> {
        wire.set_read_timeout(Some(PATIENCE))?;
        wire.set_write_timeout(Some(PATIENCE))?;
        wire.write_all(&[b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0])?;
        let mut head = [0u8; 8];
        wire.read_exact(&mut head)?;
        let mut b = vec![0u8; u16_at(&head, 6) as usize * 4];
        wire.read_exact(&mut b)?;
        if head[0] != 1 { return Err(bad("the screen does not let in")); }
        let at = 32 + (u16_at(&b, 16) as usize).next_multiple_of(4) + *b.get(21).unwrap_or(&0) as usize * 8;
        if b.len() < at + 40 { return Err(bad("the screen has no shape")); }
        let (min, max) = (b[26].max(8), b[27]);
        let size = (u16_at(&b, at + 20), u16_at(&b, at + 22));
        if size.0 == 0 || size.1 == 0 { return Err(bad("the screen has zero size")); }
        let mut x = X { wire, seq: 0, base: u32_at(&b, 4), made: 0, root: u32_at(&b, at), size, test: 0, board: 0, keys: Keys::default(), events: VecDeque::new(), atoms: HashMap::new() };
        let e = x.with_name(98, b"XTEST")?;
        if e.get(8) != Some(&1) { return Err(bad("the screen has no hands")); }
        x.test = e[9];
        let e = x.with_name(98, b"XKEYBOARD")?;
        if e.get(8) != Some(&1) { return Err(bad("the screen has no keyboard")); }
        x.board = e[9];
        x.answer(x.board, 0, &[1, 0, 0, 0])?;
        x.learn_keys(min, max.max(min))?;
        Ok(x)
    }

    // ---------------------------------------------------------------- requests and answers

    fn ask(&mut self, op: u8, detail: u8, body: &[u8]) -> io::Result<()> {
        let len = 4 + body.len().next_multiple_of(4);
        let mut m = Vec::with_capacity(len);
        m.extend([op, detail]);
        m.extend(((len / 4) as u16).to_le_bytes());
        m.extend(body);
        m.resize(len, 0);
        self.seq = self.seq.wrapping_add(1);
        self.wire.write_all(&m)
    }

    /// The next thing the server says, with all its length.
    fn hear(&mut self) -> io::Result<Vec<u8>> {
        let mut b = vec![0u8; 32];
        self.wire.read_exact(&mut b)?;
        if b[0] == 1 || b[0] & 0x7f == 35 {
            let more = u32_at(&b, 4) as usize * 4;
            if more > LONGEST { return Err(bad("the screen talks too much")); }
            b.resize(32 + more, 0);
            self.wire.read_exact(&mut b[32..])?;
        }
        Ok(b)
    }

    fn keep(&mut self, b: &[u8]) {
        if b[0] & 0x7f == 35 || b.len() != 32 { return; }
        if self.events.len() >= 2000 { self.events.pop_front(); }
        let mut e = [0u8; 32];
        e.copy_from_slice(b);
        self.events.push_back(e);
    }

    /// Asks, and waits for the answer to this.
    fn answer(&mut self, op: u8, detail: u8, body: &[u8]) -> io::Result<Vec<u8>> {
        self.ask(op, detail, body)?;
        let end = std::time::Instant::now() + PATIENCE;
        while std::time::Instant::now() < end {
            let b = self.hear()?;
            let this = u16_at(&b, 2) == self.seq;
            match b[0] {
                1 if this => return Ok(b),
                0 if this => return Err(bad("the screen says no")),
                0 | 1 => {}
                _ => self.keep(&b),
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }

    /// Everything asked until now has been done.
    pub fn sync(&mut self) -> io::Result<()> { self.answer(43, 0, &[]).map(|_| ()) }

    fn with_name(&mut self, op: u8, name: &[u8]) -> io::Result<Vec<u8>> {
        let mut b = (name.len() as u16).to_le_bytes().to_vec();
        b.extend([0, 0]);
        b.extend(name);
        self.answer(op, 0, &b)
    }

    fn atom(&mut self, name: &'static str) -> io::Result<u32> {
        if let Some(a) = self.atoms.get(name) { return Ok(*a); }
        let a = u32_at(&self.with_name(16, name.as_bytes())?, 8);
        self.atoms.insert(name, a);
        Ok(a)
    }

    /// Something that happened, if it does within `wait`.
    fn event(&mut self, wait: Duration) -> io::Result<Option<[u8; 32]>> {
        if self.events.is_empty() {
            let mut p = libc::pollfd { fd: self.wire.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd
            if unsafe { libc::poll(&mut p, 1, wait.as_millis() as i32) } <= 0 { return Ok(None); }
            let b = self.hear()?;
            if b[0] > 1 { self.keep(&b); }
        }
        Ok(self.events.pop_front())
    }

    // ---------------------------------------------------------------- eyes

    pub fn shot(&mut self) -> io::Result<Shot> {
        let (w, h) = (self.size.0, self.size.1);
        let mut b = words(&[self.root, 0]);
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(u32::MAX.to_le_bytes());
        let a = self.answer(73, 2, &b)?;
        let (w, h) = (w as usize, h as usize);
        let px = a.get(32..32 + w * h * 4).ok_or_else(|| bad("half a picture"))?;
        Ok(Shot { w, h, rgb: px.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect() })
    }

    /// What is open, from the back to the front.
    pub fn windows(&mut self) -> io::Result<Vec<Win>> {
        let a = self.answer(15, 0, &words(&[self.root]))?;
        let mut out = Vec::new();
        for i in 0..(u16_at(&a, 16) as usize).min(200) {
            let id = u32_at(&a, 32 + i * 4);
            // one that closes in the meantime is not there any more
            let Ok(s) = self.answer(3, 0, &words(&[id])) else { continue };
            if s.get(26) != Some(&2) { continue; }
            let Ok(g) = self.answer(14, 0, &words(&[id])) else { continue };
            let (x, y, w, h) = (i16_at(&g, 12), i16_at(&g, 14), u16_at(&g, 16) as i32, u16_at(&g, 18) as i32);
            if w < 3 || h < 3 { continue; }
            out.push(Win { id, x, y, w, h, title: self.title(id), loose: s[27] != 0 });
        }
        Ok(out)
    }

    fn property(&mut self, win: u32, name: u32) -> io::Result<Vec<u8>> {
        let a = self.answer(20, 0, &words(&[win, name, 0, 0, 256]))?;
        let n = u32_at(&a, 16) as usize * (*a.get(1).unwrap_or(&0) as usize / 8);
        Ok(a.get(32..32 + n.min(1024)).unwrap_or_default().to_vec())
    }

    fn title(&mut self, win: u32) -> String {
        let new = self.atom("_NET_WM_NAME").and_then(|a| self.property(win, a)).unwrap_or_default();
        let t = if new.is_empty() { self.property(win, 39).unwrap_or_default().iter().map(|b| *b as char).collect() } else { String::from_utf8_lossy(&new).into_owned() };
        t.chars().filter(|c| !c.is_control()).take(120).collect()
    }

    // ---------------------------------------------------------------- hands

    fn fake(&mut self, kind: u8, detail: u8, x: i32, y: i32) -> io::Result<()> {
        let mut b = vec![kind, detail, 0, 0];
        b.extend(words(&[0, if kind == 6 { self.root } else { 0 }, 0, 0]));
        b.extend((x as i16).to_le_bytes());
        b.extend((y as i16).to_le_bytes());
        b.extend([0; 8]);
        self.ask(self.test, 2, &b)
    }

    pub fn point(&mut self, x: i32, y: i32) -> io::Result<()> {
        let max_x = (self.size.0 as i32).saturating_sub(1);
        let max_y = (self.size.1 as i32).saturating_sub(1);
        self.fake(6, 0, x.clamp(0, max_x), y.clamp(0, max_y))
    }
    /// 1 left, 2 middle, 3 right, 4-7 the wheel.
    pub fn button(&mut self, b: u8, down: bool) -> io::Result<()> { self.fake(if down { 4 } else { 5 }, b.clamp(1, 9), 0, 0)?; self.sync() }

    pub fn click(&mut self, x: i32, y: i32, b: u8, times: u8) -> io::Result<()> {
        self.point(x, y)?;
        self.bring_to_front(x, y)?;
        std::thread::sleep(Duration::from_millis(30));
        for _ in 0..times {
            self.button(b, true)?;
            std::thread::sleep(Duration::from_millis(25));
            self.button(b, false)?;
            std::thread::sleep(Duration::from_millis(45));
        }
        Ok(())
    }

    pub fn drag(&mut self, from: (i32, i32), to: (i32, i32)) -> io::Result<()> {
        self.point(from.0, from.1)?;
        self.bring_to_front(from.0, from.1)?;
        self.button(1, true)?;
        const STEPS: i32 = 16;
        for i in 1..=STEPS {
            self.point(from.0 + (to.0 - from.0) * i / STEPS, from.1 + (to.1 - from.1) * i / STEPS)?;
            self.sync()?;
            std::thread::sleep(Duration::from_millis(14));
        }
        self.button(1, false)
    }

    /// Notches of the wheel: down and right are positive.
    pub fn wheel(&mut self, x: i32, y: i32, down: i32, right: i32) -> io::Result<()> {
        self.point(x, y)?;
        for (n, more, less) in [(down, 5, 4), (right, 7, 6)] {
            for _ in 0..n.unsigned_abs().min(50) { let b = if n > 0 { more } else { less }; self.button(b, true)?; self.button(b, false)?; }
        }
        Ok(())
    }

    /// As in any desktop, who is clicked comes to the front and gets the keys.
    pub fn bring_to_front(&mut self, x: i32, y: i32) -> io::Result<()> {
        let l = self.windows()?;
        let Some(i) = l.iter().rposition(|w| x >= w.x && y >= w.y && x < w.x + w.w && y < w.y + w.h) else { return Ok(()) };
        if l[i].loose || l[i + 1..].iter().all(|w| w.loose) { return Ok(()); }
        self.configure(l[i].id, 0x40, &[0])?;
        self.focus(l[i].id)
    }

    fn configure(&mut self, win: u32, mask: u32, v: &[u32]) -> io::Result<()> { self.ask(12, 0, &words(&[&[win, mask][..], v].concat())) }

    fn focus(&mut self, win: u32) -> io::Result<()> {
        self.ask(42, 1, &words(&[win, 0]))?;
        self.tell(win, "WM_TAKE_FOCUS").map(|_| ())
    }

    /// Says something to a window that has declared to understand it.
    fn tell(&mut self, win: u32, what: &'static str) -> io::Result<bool> {
        let (list, what) = (self.atom("WM_PROTOCOLS")?, self.atom(what)?);
        if !self.property(win, list)?.as_chunks::<4>().0.iter().any(|c| u32_at(c, 0) == what) { return Ok(false); }
        let mut b = words(&[win, 0]);
        b.extend([33, 32, 0, 0]);
        b.extend(words(&[win, list, what, 0, 0, 0, 0]));
        self.ask(25, 0, &b)?;
        Ok(true)
    }

    /// Closes the window in front, as its X would.
    pub fn close(&mut self) -> io::Result<bool> {
        let Some(w) = self.windows()?.into_iter().rfind(|w| !w.loose) else { return Ok(false) };
        if !self.tell(w.id, "WM_DELETE_WINDOW")? { self.ask(113, 0, &words(&[w.id]))?; }
        self.sync()?;
        Ok(true)
    }

    // ---------------------------------------------------------------- the keyboard

    fn learn_keys(&mut self, min: u8, max: u8) -> io::Result<()> {
        let a = self.answer(101, 0, &[min, max - min + 1, 0, 0])?;
        let per = *a.get(1).unwrap_or(&0) as usize;
        if per == 0 { return Err(bad("the screen has no keyboard")); }
        let signs: Vec<u32> = a[32..].as_chunks::<4>().0.iter().map(|c| u32_at(c, 0)).collect();
        let free = signs.chunks_exact(per).enumerate().filter(|(_, k)| k.iter().all(|s| *s == 0)).map(|(i, _)| min.wrapping_add(i as u8)).collect();
        self.keys = Keys { min, per, signs, free, lent: VecDeque::new() };
        Ok(())
    }

    /// The key that gives a sign, and whether with the shift.
    fn key_of(&mut self, sign: u32) -> io::Result<(u8, bool)> {
        let k = &mut self.keys;
        if let Some((_, c)) = k.lent.iter().find(|l| l.0 == sign) { return Ok((*c, false)); }
        for shift in [false, true] {
            if let Some(i) = k.signs.chunks_exact(k.per).position(|s| s.get(shift as usize) == Some(&sign)) { return Ok((k.min.wrapping_add(i as u8), shift)); }
        }
        let c = match k.free.pop() {
            Some(c) => c,
            None => k.lent.pop_front().ok_or_else(|| bad("no key for this sign"))?.1,
        };
        k.lent.push_back((sign, c));
        let mut b = vec![c, 2, 0, 0];
        b.extend(words(&[sign, sign]));
        self.ask(100, 1, &b)?;
        self.sync()?;
        // the programs learn the new key by themselves, a moment later
        std::thread::sleep(Duration::from_millis(90));
        Ok((c, false))
    }

    /// Shift, Ctrl, Alt and Super held down, for what comes next. Without the keyboard of a desktop Xwayland tells the
    /// programs that a Shift is pressed, but writes "a" all the same: it has to be said to it apart.
    pub fn hold(&mut self, mods: u8) -> io::Result<()> { self.ask(self.board, 5, &[0, 1, 0x4d, mods, 0, 0, 0, 0, 0, 0, 0, 0]) }

    fn press(&mut self, sign: u32, with: &[u32]) -> io::Result<()> {
        let (code, shift) = self.key_of(sign)?;
        let with: Vec<u32> = with.iter().copied().chain((shift && !with.contains(&SHIFT)).then_some(SHIFT)).collect();
        let mut held = Vec::new();
        for m in &with { held.push(self.key_of(*m)?.0); }
        for c in &held { self.fake(2, *c, 0, 0)?; }
        if !with.is_empty() { self.hold(with.iter().map(|m| match *m { SHIFT => 1, CTRL => 4, ALT => 8, _ => 0x40 }).sum())?; }
        self.fake(2, code, 0, 0)?;
        self.fake(3, code, 0, 0)?;
        if !with.is_empty() { self.hold(0)?; }
        for c in held.iter().rev() { self.fake(3, *c, 0, 0)?; }
        self.sync()
    }

    pub fn write(&mut self, text: &str) -> io::Result<()> {
        for c in text.chars().take(20_000) {
            if let Some(s) = sign_of(c) { self.press(s, &[])?; std::thread::sleep(Duration::from_millis(6)); }
        }
        Ok(())
    }

    /// "ctrl+s", "Enter", "alt+F4".
    pub fn key(&mut self, name: &str) -> io::Result<bool> {
        let Some((with, sign)) = combination(name) else { return Ok(false) };
        self.press(sign, &with).map(|_| true)
    }

    // ---------------------------------------------------------------- the window manager

    /// Puts the windows in the middle and in front, no bigger than the screen, and gives the keys to the last one opened.
    /// Without somebody who does it a program would open in a corner, deaf to the keyboard.
    pub fn manage(mut self, on: &AtomicBool) -> io::Result<()> {
        const KNOWN: [&str; 6] = ["_NET_WM_NAME", "_NET_WM_STATE", "_NET_WM_STATE_FULLSCREEN", "_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ", "_NET_ACTIVE_WINDOW"];
        // a soft grey instead of black; SubstructureRedirect, SubstructureNotify
        self.ask(2, 0, &words(&[self.root, 0x2 | 0x800, 0x5a_5452, 0x10_0000 | 0x8_0000]))?;
        self.ask(61, 0, &words(&[self.root, 0, 0]))?; // the whole of it is drawn again
        let me = self.base | self.made;
        self.made += 1;
        let mut b = words(&[me, self.root]);
        for n in [0u16, 0, 1, 1, 0, 2] { b.extend(n.to_le_bytes()); }
        b.extend(words(&[0, 0]));
        self.ask(1, 0, &b)?;
        let check = self.atom("_NET_SUPPORTING_WM_CHECK")?;
        for w in [self.root, me] { self.put(w, check, 33, &[me])?; }
        let (name, utf8) = (self.atom("_NET_WM_NAME")?, self.atom("UTF8_STRING")?);
        self.put8(me, name, utf8, b"Daemon")?;
        let mut l = vec![check];
        for k in KNOWN { l.push(self.atom(k)?); }
        let all = self.atom("_NET_SUPPORTED")?;
        self.put(self.root, all, 4, &l)?;
        self.sync()?;
        let (state, normal) = (self.atom("_NET_WM_STATE")?, self.atom("WM_STATE")?);
        let active = self.atom("_NET_ACTIVE_WINDOW")?;
        // who has been opened, the last one at the end, and how big it was before it took the whole screen
        let mut open: Vec<u32> = Vec::new();
        let mut before: HashMap<u32, [u32; 4]> = HashMap::new();
        let (sw, sh) = (self.size.0 as u32, self.size.1 as u32);
        while on.load(Ordering::SeqCst) {
            let Some(e) = self.event(Duration::from_millis(200))? else { continue };
            let win = u32_at(&e, 8);
            // a window can go away at any moment: what is asked about it fails, and life goes on
            let done = match e[0] & 0x7f {
                20 => self.show(win, normal).map(|_| { open.retain(|w| *w != win); open.push(win); }).and_then(|_| self.put(self.root, active, 33, &[win])),
                23 => { // it asks for a place or a size
                    let mask = u16_at(&e, 26) as u32;
                    let (x, y, w, h) = (i16_at(&e, 16), i16_at(&e, 18), (u16_at(&e, 20) as u32).clamp(1, sw), (u16_at(&e, 22) as u32).clamp(1, sh));
                    if open.contains(&win) {
                        self.place(win, mask, x, y, w, h)
                    } else {
                        let v: Vec<u32> = [(1, x as u32), (2, y as u32), (4, w), (8, h), (16, u16_at(&e, 24) as u32)].iter().filter(|(m, _)| mask & m != 0).map(|x| x.1).collect();
                        self.configure(win, mask & 0x1f, &v)
                    }
                }
                17 | 18 if open.contains(&win) => { // closed, or hidden
                    open.retain(|w| *w != win);
                    before.remove(&win);
                    match open.last() { Some(w) => { let w = *w; self.focus(w).and_then(|_| self.put(self.root, active, 33, &[w])) } None => Ok(()) }
                }
                33 if win == state => self.grow(u32_at(&e, 4), &e, &mut before, state),
                33 if win == active => { let w = u32_at(&e, 4); if open.contains(&w) { self.configure(w, 0x40, &[0]).and_then(|_| self.focus(w)) } else { Ok(()) } }
                _ => Ok(()),
            };
            if let Err(e) = done { if e.kind() != io::ErrorKind::InvalidData { return Err(e); } }
        }
        Ok(())
    }

    fn put(&mut self, win: u32, name: u32, kind: u32, v: &[u32]) -> io::Result<()> { self.ask(18, 0, &words(&[&[win, name, kind, 32, v.len() as u32][..], v].concat())) }
    fn put8(&mut self, win: u32, name: u32, kind: u32, v: &[u8]) -> io::Result<()> { self.ask(18, 0, &[&words(&[win, name, kind, 8, v.len() as u32])[..], v].concat()) }

    fn geometry(&mut self, win: u32) -> io::Result<[u32; 4]> {
        let g = self.answer(14, 0, &words(&[win]))?;
        Ok([i16_at(&g, 12) as u32, i16_at(&g, 14) as u32, u16_at(&g, 16) as u32, u16_at(&g, 18) as u32])
    }

    fn show(&mut self, win: u32, normal: u32) -> io::Result<()> {
        let [_, _, w, h] = self.geometry(win)?;
        let (sw, sh) = (self.size.0 as u32, self.size.1 as u32);
        let (w, h) = (w.min(sw), h.min(sh));
        self.configure(win, 0x4f, &[(sw - w) / 2, (sh - h) / 2, w, h, 0])?;
        self.put(win, normal, normal, &[1, 0])?;
        self.ask(8, 0, &words(&[win]))?;
        self.sync()?;
        self.focus(win)
    }

    /// Where an open window asks to be: always whole on the screen. It is told where it is also when nothing changes.
    fn place(&mut self, win: u32, mask: u32, x: i32, y: i32, w: u32, h: u32) -> io::Result<()> {
        let g = self.geometry(win)?;
        let (sw, sh) = (self.size.0 as i32, self.size.1 as i32);
        let (w, h) = (if mask & 4 != 0 { w } else { g[2] }, if mask & 8 != 0 { h } else { g[3] });
        // it grows around its middle, unless it says where
        let x = if mask & 1 != 0 { x } else { g[0] as i32 + (g[2] as i32 - w as i32) / 2 }.clamp(0, (sw - w as i32).max(0));
        let y = if mask & 2 != 0 { y } else { g[1] as i32 + (g[3] as i32 - h as i32) / 2 }.clamp(0, (sh - h as i32).max(0));
        self.configure(win, 0xf, &[x as u32, y as u32, w, h])?;
        let mut b = words(&[win, 0x2_0000]);
        b.extend([22, 0, 0, 0]);
        b.extend(words(&[win, win, 0]));
        for n in [x as u16, y as u16, w as u16, h as u16, 0, 0, 0, 0] { b.extend(n.to_le_bytes()); }
        self.ask(25, 0, &b)
    }

    /// The whole screen, and back.
    fn grow(&mut self, win: u32, e: &[u8; 32], before: &mut HashMap<u32, [u32; 4]>, state: u32) -> io::Result<()> {
        let whole = [self.atom("_NET_WM_STATE_FULLSCREEN")?, self.atom("_NET_WM_STATE_MAXIMIZED_VERT")?, self.atom("_NET_WM_STATE_MAXIMIZED_HORZ")?];
        let asked: Vec<u32> = [u32_at(e, 16), u32_at(e, 20)].into_iter().filter(|a| whole.contains(a)).collect();
        if asked.is_empty() { return Ok(()); }
        let big = before.contains_key(&win);
        let grow = match u32_at(e, 12) { 0 => false, 1 => true, _ => !big };
        if grow && !big {
            if before.len() > 200 { return Ok(()); }
            let g = self.geometry(win)?;
            before.insert(win, g);
            self.configure(win, 0xf, &[0, 0, self.size.0 as u32, self.size.1 as u32])?;
            self.put(win, state, 4, &asked)
        } else if let Some(g) = before.remove(&win).filter(|_| !grow) {
            self.configure(win, 0xf, &g)?;
            self.put(win, state, 4, &[])
        } else {
            Ok(())
        }
    }
}

impl Shot {
    pub fn png(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        e.set_compression(png::Compression::Fast);
        let mut w = e.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&self.rgb).map_err(|e| e.to_string())?;
        w.finish().map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// Tells one picture from another.
    pub fn mark(&self) -> u64 {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        h.write(&self.rgb);
        h.finish()
    }

    /// What has changed since `old`: how much of the screen (0-100) and in which part of it.
    pub fn changed(&self, old: &Shot) -> Option<(f64, [usize; 4])> {
        if self.w != old.w || self.h != old.h { return Some((100.0, [0, 0, self.w, self.h])); }
        let (mut n, mut x0, mut y0, mut x1, mut y1) = (0usize, self.w, self.h, 0, 0);
        for (y, (a, b)) in self.rgb.chunks_exact(self.w * 3).zip(old.rgb.chunks_exact(self.w * 3)).enumerate() {
            if a == b { continue; }
            for (x, (p, q)) in a.as_chunks::<3>().0.iter().zip(b.as_chunks::<3>().0).enumerate() {
                if p != q { n += 1; x0 = x0.min(x); x1 = x1.max(x); y0 = y0.min(y); y1 = y1.max(y); }
            }
        }
        (n > 0).then(|| (n as f64 * 100.0 / (self.w * self.h) as f64, [x0, y0, x1 - x0 + 1, y1 - y0 + 1]))
    }

    /// Nothing but one colour: a program that has not drawn yet.
    pub fn blank(&self) -> bool { self.rgb.as_chunks::<3>().0.iter().all(|p| p == &self.rgb[..3]) }
}

fn sign_of(c: char) -> Option<u32> {
    Some(match c {
        '\n' => 0xff0d,
        '\t' => 0xff09,
        ' '..='~' | '\u{a0}'..='\u{ff}' => c as u32,
        c if c.is_control() => return None,
        c => 0x0100_0000 | c as u32,
    })
}

/// "Ctrl+Shift+s" → what is held, and the key.
fn combination(name: &str) -> Option<(Vec<u32>, u32)> {
    let name = name.trim();
    let (with, last) = match name.strip_suffix('+') {
        Some(rest) => (rest.trim_end_matches('+'), "+"), // "ctrl++", "+"
        None => name.rsplit_once('+').unwrap_or(("", name)),
    };
    let mut held = Vec::new();
    for m in with.split('+').map(str::trim).filter(|m| !m.is_empty()) {
        let m = match m.to_ascii_lowercase().as_str() { "ctrl" | "control" | "cmdorctrl" => CTRL, "shift" => SHIFT, "alt" | "option" => ALT, "super" | "meta" | "win" | "cmd" => 0xffeb, _ => return None };
        if !held.contains(&m) { held.push(m); }
    }
    let last = last.trim();
    let mut one = last.chars();
    if let (Some(c), None) = (one.next(), one.next()) {
        // "ctrl+S" is the key S, not a big one
        return sign_of(if held.is_empty() { c } else { c.to_ascii_lowercase() }).map(|s| (held, s));
    }
    let l = last.to_ascii_lowercase().replace(['_', '-', ' '], "");
    let sign = match l.as_str() {
        "enter" | "return" => 0xff0d, "tab" => 0xff09, "escape" | "esc" => 0xff1b, "backspace" => 0xff08, "delete" | "del" => 0xffff, "insert" | "ins" => 0xff63,
        "space" | "spacebar" => 0x20, "plus" => 0x2b, "minus" => 0x2d,
        "home" => 0xff50, "end" => 0xff57, "pageup" | "prior" | "pgup" => 0xff55, "pagedown" | "next" | "pgdn" | "pgdown" => 0xff56,
        "left" | "arrowleft" => 0xff51, "up" | "arrowup" => 0xff52, "right" | "arrowright" => 0xff53, "down" | "arrowdown" => 0xff54,
        "menu" | "contextmenu" => 0xff67, "shift" => SHIFT, "ctrl" | "control" => CTRL, "alt" => ALT, "super" | "meta" => 0xffeb,
        f => match f.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) { Some(n @ 1..=12) => 0xffbd + n, _ => return None },
    };
    Some((held, sign))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_the_keys() {
        assert_eq!(combination("ctrl+S"), Some((vec![0xffe3], 's' as u32)));
        assert_eq!(combination("Enter"), Some((vec![], 0xff0d)));
        assert_eq!(combination("alt+F4"), Some((vec![0xffe9], 0xffc1)));
        assert_eq!(combination("ctrl++"), Some((vec![0xffe3], '+' as u32)));
        assert_eq!(combination("+"), Some((vec![], '+' as u32)));
        assert_eq!(combination("è"), Some((vec![], 0xe8)));
        assert_eq!(combination("ArrowLeft"), Some((vec![], 0xff51)));
        assert_eq!((combination("ctrl+boh"), combination(""), combination("F13")), (None, None, None));
        assert_eq!((sign_of('€'), sign_of('\u{7}')), (Some(0x0100_20ac), None));
    }

    #[test]
    fn what_has_changed() {
        let shot = |dots: &[(usize, usize)]| { let mut s = Shot { w: 10, h: 10, rgb: vec![0; 300] }; for (x, y) in dots { s.rgb[(y * 10 + x) * 3] = 9; } s };
        assert!(shot(&[]).blank() && !shot(&[(1, 1)]).blank());
        assert!(shot(&[(1, 1)]).changed(&shot(&[(1, 1)])).is_none());
        assert_eq!(shot(&[(2, 3), (5, 7)]).changed(&shot(&[])), Some((2.0, [2, 3, 4, 5])));
        assert!(shot(&[(2, 3)]).png().unwrap().starts_with(b"\x89PNG"));
    }

    /// A server that says anything at all does not take the app down with it, nor hold it.
    #[test]
    fn a_server_that_lies() {
        let mut n = 7u32;
        let mut any = move || { n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345); (n >> 16) as u8 };
        for round in 0..300 {
            let (a, mut b) = UnixStream::pair().unwrap();
            let mut said = vec![1u8, 0, 11, 0, 0, 0, 30, 0];
            said.extend((0..(if round % 3 == 0 { 40 } else { 2000 })).map(|_| any()));
            if round % 2 == 0 && said.len() > 40 { said[8 + 16..8 + 18].copy_from_slice(&[0, 0]); said[8 + 21] = 0; }
            b.write_all(&said).unwrap();
            drop(b);
            if let Ok(mut x) = X::enter(a) { let _ = (x.windows(), x.shot().map(|_| ())); }
        }
    }
}
