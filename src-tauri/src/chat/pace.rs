//! How fast the model writes, and how much. Counting the pieces that arrive is wrong: a service may put fifty tokens in one piece,
//! and a model that guesses ahead sends several together. A server that says how many it has written is believed; for the others the
//! tokens are weighed from the text, and the weight is put right with the true figure that comes at the end of every answer.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

/// What is known of a model: how many tokens it really spends for the ones weighed, and if it shows its thoughts whole.
#[derive(Clone, Copy)]
struct Known { ratio: f64, short: bool }
static KNOWN: LazyLock<Mutex<HashMap<String, Known>>> = LazyLock::new(Default::default);

/// Tokens of a piece of text, roughly: short words are one, long ones are cut every five letters, signs and figures one each.
fn weigh(text: &str) -> f64 {
    let (mut sum, mut word) = (0.0, 0usize);
    let close = |n: &mut usize| { let w = if *n == 0 { 0.0 } else { 1.0 + n.saturating_sub(6) as f64 / 5.0 }; *n = 0; w };
    for c in text.chars() {
        if c.is_ascii_alphabetic() || (c.is_alphabetic() && (c as u32) < 0x2E80) { word += 1; continue; }
        sum += close(&mut word);
        sum += if c == '\n' { 0.5 } else if c.is_whitespace() { 0.0 } else { 0.8 };
    }
    let all = sum + close(&mut word);
    if text.is_empty() { 0.0 } else { all.max(1.0) }
}

/// The thoughts, or the answer with what is written for the tools.
#[derive(Default, Clone, Copy)]
struct Part { from: Option<Instant>, to: Option<Instant>, first: f64, all: f64, pieces: u32 }

impl Part {
    fn add(&mut self, now: Instant, w: f64) {
        if self.from.is_none() { (self.from, self.first) = (Some(now), w); }
        (self.to, self.all, self.pieces) = (Some(now), self.all + w, self.pieces + 1);
    }
    fn secs(&self) -> f64 { self.from.zip(self.to).map_or(0.0, |(a, b)| b.duration_since(a).as_secs_f64()) }
}

/// The pieces of an answer with the moment each has come. They are taken from the network by somebody who does nothing else: with the
/// app busy they wait here, and the speed is still the one of the model (read all together they would look like a thousand tokens a second).
pub struct Arrivals<T> { rx: tokio::sync::mpsc::UnboundedReceiver<(Instant, T)>, reader: tokio::task::JoinHandle<()> }
impl<T: Send + 'static> Arrivals<T> {
    pub fn of(s: impl futures_util::Stream<Item = T> + Send + 'static) -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let reader = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut s = std::pin::pin!(s);
            while let Some(x) = s.next().await { if tx.send((Instant::now(), x)).is_err() { return; } }
        });
        Self { rx, reader }
    }
    pub async fn next(&mut self) -> Option<(Instant, T)> { self.rx.recv().await }
}
/// A stop closes the line at once.
impl<T> Drop for Arrivals<T> { fn drop(&mut self) { self.reader.abort(); } }

pub struct Meter {
    model: String,
    known: Known,
    /// The last figure given by the server, and what had been weighed then
    told: Option<(f64, f64)>,
    thoughts: Part,
    answer: Part,
    last: VecDeque<(Instant, f64)>,
}

impl Meter {
    pub fn new(endpoint: &str, model: &str) -> Self {
        let model = format!("{endpoint}|{model}");
        let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get(&model).copied().unwrap_or(Known { ratio: 1.0, short: false });
        Self { model, known, told: None, thoughts: Part::default(), answer: Part::default(), last: VecDeque::new() }
    }
    pub fn thought(&mut self, now: Instant, text: &str) { if !text.is_empty() { self.thoughts.add(now, weigh(text)); } }
    pub fn said(&mut self, now: Instant, text: &str) {
        if text.is_empty() { return; }
        if self.answer.pieces == 0 && self.known.short { self.last.clear(); } // the thoughts seen were only a summary: nothing to compare with
        self.answer.add(now, weigh(text));
    }
    /// The last letters, kept back in case they were the start of a mark: they count, but the time is over.
    pub fn kept(&mut self, thought: &str, said: &str) {
        for (p, text) in [(&mut self.thoughts, thought), (&mut self.answer, said)] { if p.pieces > 0 { p.all += weigh(text); } else if !text.is_empty() { p.add(Instant::now(), weigh(text)); } }
    }
    /// The server has written `n` tokens up to the piece just added.
    pub fn told(&mut self, n: u64) { self.told = Some((n as f64, self.weighed())); }
    pub fn nothing(&self) -> bool { self.thoughts.pieces + self.answer.pieces == 0 }
    fn weighed(&self) -> f64 { self.thoughts.all + self.answer.all }
    fn count(&self) -> f64 {
        let (n, at) = self.told.unwrap_or((0.0, 0.0));
        n + (self.weighed() - at) * self.known.ratio
    }
    pub fn tokens(&self) -> Option<u64> { (!self.nothing()).then(|| (self.count().round() as u64).max(1)) }

    /// Tokens per second over the last ~3 s (at least 1 s of samples): it follows the real speed while the answer comes, also when
    /// it slows down (long context, another chat on the same GPU).
    pub fn live(&mut self, now: Instant) -> Option<f64> {
        if self.known.short && self.told.is_none() && self.answer.pieces == 0 { return None; }
        let n = self.count();
        self.last.push_back((now, n));
        while self.last.len() > 2 && now.duration_since(self.last[1].0).as_secs_f64() >= 3.0 { self.last.pop_front(); }
        let (t0, n0) = *self.last.front()?;
        let dt = now.duration_since(t0).as_secs_f64();
        (dt >= 1.0 && n > n0).then(|| (n - n0) / dt)
    }

    /// The whole answer: tokens and the seconds they took. `total` and `thinking` as the server gives them. The first piece is not
    /// counted, it was written before the time starts. Thoughts that are hidden, or shown in short, are left out with their tokens.
    pub fn end(self, total: Option<u64>, thinking: Option<u64>) -> Option<(f64, f64)> {
        let (t, a) = (self.thoughts, self.answer);
        let ratio = self.known.ratio;
        let mut now = Known { short: false, ..self.known };
        let mut n = self.count();
        if let Some(all) = total.map(|n| n as f64) {
            let think = thinking.map(|n| n as f64).filter(|n| *n <= all);
            now.short = match think {
                Some(k) => k > 60.0 && k > t.all * ratio * 2.0,
                None => all > 120.0 && all > self.weighed() * ratio * 2.5,
            };
            n = match (now.short, think) { (false, _) => all, (true, Some(k)) => all - k, (true, None) => a.all * ratio };
            let of = if now.short { a.all } else { self.weighed() };
            if of >= 30.0 && !(now.short && think.is_none()) { now.ratio = (n / of).clamp(0.3, 3.0); }
            KNOWN.lock().unwrap_or_else(|e| e.into_inner()).insert(self.model, now);
        }
        let (secs, first, pieces) = if now.short { (a.secs(), a.first, a.pieces) } else {
            let (from, first) = if t.pieces > 0 { (t.from, t.first) } else { (a.from, a.first) };
            (Part { from, to: a.to.or(t.to), ..Part::default() }.secs(), first, t.pieces + a.pieces)
        };
        let n = n - first * now.ratio;
        (pieces >= 3 && secs >= 0.2 && n >= 1.0).then_some((n, secs))
    }
}

/// A whole answer, made of more requests when the agent works: all that was written, at its mean speed.
#[derive(Default, Clone, Copy)]
pub struct Whole { tokens: u64, timed: f64, secs: f64 }

impl Whole {
    pub fn add(&mut self, tokens: Option<u64>, timed: Option<(f64, f64)>) {
        self.tokens += tokens.unwrap_or(0);
        if let Some((n, s)) = timed { self.timed += n; self.secs += s; }
    }
    pub fn join(&mut self, o: Self) { self.tokens += o.tokens; self.timed += o.timed; self.secs += o.secs; }
    pub fn tokens(&self) -> Option<u64> { (self.tokens > 0).then_some(self.tokens) }
    pub fn speed(&self) -> Option<f64> { (self.secs > 0.0).then(|| self.timed / self.secs) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    const WORDS: &str = "la casa sul mare ha una porta rossa e due finestre ";
    fn ms(t: Instant, n: u64) -> Instant { t + Duration::from_millis(n) }
    fn near(v: Option<f64>, want: f64, by: f64) { let v = v.expect("a speed"); assert!((v - want).abs() <= want * by, "{v} instead of {want}"); }

    /// The app is held up for a second and a half, then reads all that has come meanwhile: the speed stays the one of the model.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_app_held_up_does_not_make_the_model_fast() {
        let s = futures_util::stream::unfold(0, |i| async move { if i == 120 { return None; } tokio::time::sleep(Duration::from_millis(25)).await; Some(("casa ", i + 1)) });
        let (mut a, mut m, mut most) = (Arrivals::of(s), Meter::new("held", "a"), 0.0f64);
        let mut i = 0;
        while let Some((at, x)) = a.next().await {
            i += 1;
            if i == 40 { std::thread::sleep(Duration::from_millis(1500)); }
            m.said(at, x);
            if let Some(v) = m.live(at) { most = most.max(v); }
        }
        assert!(i == 120 && most > 20.0 && most < 60.0, "{most}");
    }

    #[test]
    fn a_server_that_counts_is_believed_and_a_slowdown_is_followed() {
        let (t, mut m, mut n) = (Instant::now(), Meter::new("own", "a"), 0);
        let mut v = None;
        for i in 1..=100 { n += 4; m.said(ms(t, i * 100), "x"); m.told(n); v = m.live(ms(t, i * 100)); } // four in every piece
        near(v, 40.0, 0.03);
        assert_eq!(m.tokens(), Some(400));
        for i in 101..=200 { if i % 5 == 0 { n += 1; } m.said(ms(t, i * 100), "x"); m.told(n); v = m.live(ms(t, i * 100)); }
        near(v, 2.0, 0.3);
    }

    #[test]
    fn big_pieces_are_not_one_token_each_and_the_second_answer_is_right() {
        // 5 pieces a second of 11 short words: 22 tokens each for this service, 110 a second
        let run = || { let (t, mut m) = (Instant::now(), Meter::new("api", "b")); let mut v = None; for i in 0..50 { m.said(ms(t, i * 200), WORDS); v = m.live(ms(t, i * 200)); } (v, m.end(Some(1100), Some(0))) };
        let (first, end) = run();
        assert!(first.unwrap() > 45.0, "far from the 5 pieces a second: {first:?}");
        near(end.map(|(n, s)| n / s), 110.0, 0.03);
        near(run().0, 110.0, 0.03);
    }

    #[test]
    fn hidden_thoughts_do_not_make_it_faster() {
        for think in [Some(3000), None] {
            let (t, mut m) = (Instant::now(), Meter::new("api", if think.is_some() { "c" } else { "d" }));
            for i in 0..40 { m.said(ms(t, i * 100), WORDS); }
            near(m.end(Some(3440), think).map(|(n, s)| n / s), 110.0, 0.05); // 440 in 4 s, not 3440
        }
        let mut again = Meter::new("api", "c"); // thoughts told in short: no speed is better than a wrong one
        let t = Instant::now();
        for i in 0..30 { again.thought(ms(t, i * 100), "penso "); assert_eq!(again.live(ms(t, i * 100)), None); }
        let mut v = None;
        for i in 0..20 { again.said(ms(t, 3000 + i * 100), WORDS); v = again.live(ms(t, 3000 + i * 100)); }
        near(v, 110.0, 0.1);
    }

    #[test]
    fn an_answer_in_one_piece_has_no_speed_and_the_steps_make_a_mean() {
        let mut m = Meter::new("api", "e");
        m.said(Instant::now(), WORDS);
        assert_eq!(m.end(Some(12), None), None);
        let mut w = Whole::default();
        assert_eq!((w.tokens(), w.speed()), (None, None));
        w.add(Some(100), Some((100.0, 1.0))); w.add(Some(300), Some((300.0, 9.0))); w.add(Some(12), None);
        assert_eq!((w.tokens(), w.speed()), (Some(412), Some(40.0)));
    }
}
