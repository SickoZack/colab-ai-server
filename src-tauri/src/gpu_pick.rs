//! "Auto parallelo": several GPUs asked at the same time, the strongest one kept. "Scelgo io": the same search, round
//! after round, and the user decides what to do with the one that arrives.
//!
//! What Colab does (measured on a real account, December 2026): a T4 is nearly always free and comes in 3 seconds; a
//! stronger GPU that is free comes in 3 to 32; one that is not is refused after 31. And an account keeps one GPU on at
//! a time: once one is given, the other requests are refused at once (HTTP 412). Asked all together, the T4 always
//! arrived first and closed the door to the others. So the strong ones are asked together, and the T4 only when all of
//! them have said no.
//!
//! Colab never says which GPUs are free: a request is the only way to know, and the GPU it gives is on, and paid for.
//! Everything here makes sure that one which is not kept goes off again, also when it comes late.

use crate::catalog::{gpu_rank, ColabAssignment, GpuSearch, GpuTile};
use crate::colab_api::{should_send_high_mem_param, ColabError, BLOCKED};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

/// With a GPU in hand, how long an answer about a stronger one is still waited for.
const FOR_A_BETTER_ONE: Duration = Duration::from_secs(35);

pub struct Asked {
    /// The strongest that was given
    pub best: Option<ColabAssignment>,
    pub refused: Vec<(String, ColabError)>,
}

/// The strongest first: by GPU, then the one with more memory.
fn rank(gpu: &str, high_mem: bool) -> (usize, bool) {
    (gpu_rank(gpu), !high_mem)
}

/// How a GPU is asked for and given back. Clones talk to the same account. Whoever stops waiting for `ask` (drops it) gets
/// nothing: a GPU that was arriving goes off by itself.
pub trait Colab: Clone + Send + Sync + 'static {
    fn ask(&self, gpu: String, high_mem: bool) -> impl Future<Output = Result<ColabAssignment, ColabError>> + Send;
    fn release(&self, gpu: ColabAssignment) -> impl Future<Output = ()> + Send;
}

/// Ends when the user presses "Annulla" (never, if whoever could say it is gone).
pub(crate) async fn cancelled(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|s| *s).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// "Auto parallelo": the strongest that Colab gives among `gpus`.
pub async fn ask_together(gpus: &[String], colab: &impl Colab, stop: &watch::Receiver<bool>) -> Asked {
    let (last, strong): (Vec<String>, Vec<String>) = gpus.iter().cloned().partition(|g| g.eq_ignore_ascii_case("T4"));
    let mut s = stop.clone();
    let mut asked = ask_strong(strong, colab, true, async move { cancelled(&mut s).await }).await;
    for gpu in last {
        for hm in [true, false] {
            if asked.best.is_some() || *stop.borrow() {
                break;
            }
            let mut s = stop.clone();
            let answer = tokio::select! {
                biased;
                _ = cancelled(&mut s) => return asked,
                r = colab.ask(gpu.clone(), hm) => r,
            };
            match answer {
                Ok(given) => asked.best = Some(given),
                Err(e) => {
                    let full = matches!(e.code, 412 | BLOCKED);
                    asked.refused.push((gpu.clone(), e));
                    if full {
                        break;
                    }
                }
            }
        }
    }
    asked
}

/// All of `strong` at the same time. `wait`: with one in hand, the answers about stronger ones are waited for. `stop`:
/// enough, whoever has not answered yet is no longer needed.
async fn ask_strong(strong: Vec<String>, colab: &impl Colab, wait: bool, stop: impl Future<Output = ()>) -> Asked {
    let mut refused = Vec::new();
    tokio::pin!(stop);
    // an A100 has two sizes: both are asked for, the big one a moment before
    let mut waiting: Vec<(String, bool)> = strong
        .into_iter()
        .flat_map(|g| [true, false].into_iter().filter(|hm| *hm || should_send_high_mem_param(&g, true)).map(|hm| (g.clone(), hm)).collect::<Vec<_>>())
        .collect();
    waiting.sort_by_key(|(g, hm)| rank(g, *hm));

    let mut asked = JoinSet::new();
    for (i, (gpu, hm)) in waiting.clone().into_iter().enumerate() {
        let colab = colab.clone();
        asked.spawn(async move {
            tokio::time::sleep(Duration::from_millis(250 * i as u64)).await;
            let r = colab.ask(gpu.clone(), hm).await;
            (gpu, hm, r)
        });
    }
    let mut best: Option<((usize, bool), ColabAssignment)> = None;
    let mut until = tokio::time::Instant::now() + Duration::from_secs(3600);
    while !waiting.is_empty() {
        // with one in hand, only the answers about stronger ones matter
        if best.as_ref().is_some_and(|(b, _)| !wait || !waiting.iter().any(|(g, hm)| rank(g, *hm) < *b)) {
            break;
        }
        let next = tokio::select! {
            biased;
            n = asked.join_next() => n,
            _ = &mut stop => break,
            _ = tokio::time::sleep_until(until) => break,
        };
        let Some(Ok((gpu, hm, answer))) = next else { break };
        waiting.retain(|w| *w != (gpu.clone(), hm));
        match answer {
            Ok(given) => {
                let r = rank(&gpu, hm);
                if best.is_none() {
                    until = tokio::time::Instant::now() + FOR_A_BETTER_ONE;
                }
                if best.as_ref().is_none_or(|(b, _)| r < *b) {
                    if let Some((_, weaker)) = best.replace((r, given)) {
                        colab.release(weaker).await;
                    }
                } else {
                    colab.release(given).await;
                }
            }
            Err(e) => refused.push((gpu, e)),
        }
    }
    // what still comes from the others is not needed: it must not stay on
    let colab = colab.clone();
    tokio::spawn(async move {
        while let Some(late) = asked.join_next().await {
            if let Ok((_, _, Ok(given))) = late {
                colab.release(given).await;
            }
        }
    });
    Asked { best: best.map(|(_, g)| g), refused }
}

/// How long a GPU that has arrived waits for an answer; without one it is used.
pub const TO_DECIDE: Duration = Duration::from_secs(120);
/// Between a round of requests and the next one, after so many: longer and longer. Google has blocked the accounts of programs
/// that kept asking without a rest (December 2026).
pub fn rest(rounds: u32) -> Duration {
    const SECS: [u64; 7] = [20, 40, 60, 90, 120, 180, 240];
    Duration::from_secs(SECS.get(rounds.saturating_sub(1) as usize).copied().unwrap_or(300))
}

/// What the user can say during the search.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// The one that has arrived
    Use,
    /// It is let go, the search goes on for something better
    Skip,
    /// This one, now: the T4, or one let go before
    Ask(String),
}

/// The search as the page shows it: every change goes through here and is sent.
#[derive(Clone)]
struct Shown {
    state: Arc<Mutex<GpuSearch>>,
    out: mpsc::UnboundedSender<GpuSearch>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Shown {
    fn change(&self, f: impl FnOnce(&mut GpuSearch)) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut s);
        let _ = self.out.send(s.clone());
    }
    fn tile(&self, gpu: &str, state: &str) {
        self.change(|s| {
            if let Some(t) = s.tiles.iter_mut().find(|t| t.gpu == gpu) {
                t.state = state.into();
                t.at = now();
            }
        });
    }
}

/// `Colab`, with what happens written on the tiles.
#[derive(Clone)]
struct Watched<C> {
    colab: C,
    shown: Shown,
}

impl<C: Colab> Colab for Watched<C> {
    async fn ask(&self, gpu: String, high_mem: bool) -> Result<ColabAssignment, ColabError> {
        self.shown.change(|s| {
            if let Some(t) = s.tiles.iter_mut().find(|t| t.gpu == gpu) {
                t.asking += 1;
            }
        });
        let r = self.colab.ask(gpu.clone(), high_mem).await;
        self.shown.change(|s| {
            if let Some(t) = s.tiles.iter_mut().find(|t| t.gpu == gpu) {
                t.asking -= 1;
                match &r {
                    Err(e) if e.code == 412 => {} // another one is on: it says nothing about this one
                    Err(e) if t.asking == 0 => {
                        t.state = if e.code == 503 { "busy" } else { "error" }.into();
                        t.note = if e.code == 503 { String::new() } else { e.message.chars().take(160).collect() };
                        t.at = now();
                    }
                    _ => {}
                }
            }
        });
        r
    }
    async fn release(&self, gpu: ColabAssignment) {
        self.colab.release(gpu).await
    }
}

/// How the search ended.
#[derive(Debug)]
pub enum Chosen {
    Gpu(ColabAssignment),
    Cancelled,
    /// Another GPU of the account is on: nothing can arrive
    Full,
    /// Google gives nothing more to this account for now
    Blocked,
}

/// "Scelgo io": asks for `gpus` round after round until the user takes one. `out` gets every change of what is to be
/// shown, `picks` what the user says.
pub async fn choose(gpus: &[String], colab: &impl Colab, mut picks: mpsc::UnboundedReceiver<Pick>, stop: &watch::Receiver<bool>, out: mpsc::UnboundedSender<GpuSearch>) -> Chosen {
    let is_t4 = |g: &str| g.eq_ignore_ascii_case("T4");
    let mut stop = stop.clone();
    let shown = Shown { state: Default::default(), out };
    shown.change(|s| {
        s.since = now();
        s.tiles = gpus.iter().map(|g| GpuTile { gpu: g.clone(), state: if is_t4(g) { "free".into() } else { String::new() }, ..Default::default() }).collect();
    });
    let colab = Watched { colab: colab.clone(), shown: shown.clone() };
    let mut left: Vec<String> = Vec::new(); // let go: not asked for again, unless the user says so
    let strong = |left: &[String]| -> Vec<String> {
        let best_left = left.iter().map(|g| gpu_rank(g)).min().unwrap_or(usize::MAX);
        let all: Vec<String> = gpus.iter().filter(|g| !is_t4(g)).cloned().collect();
        // whoever lets an L4 go wants something better; when nothing is better, the others
        let better: Vec<String> = all.iter().filter(|g| gpu_rank(g) < best_left).cloned().collect();
        let others: Vec<String> = all.iter().filter(|g| !left.contains(g)).cloned().collect();
        [better, others, all].into_iter().find(|l| !l.is_empty()).unwrap_or_default()
    };
    let mut wanted: Option<String> = None;
    let mut closed = 0; // rounds in which everybody said that another one is on
    let mut rounds = 0;
    loop {
        let mut arrived = None;
        if let Some(gpu) = wanted.take().or_else(|| strong(&left).is_empty().then(|| "T4".to_string())) {
            // this one, now; the door may still be closing behind the one just released
            for _ in 0..8 {
                let mut code = 0;
                for hm in [true, false] {
                    if *stop.borrow() {
                        return Chosen::Cancelled;
                    }
                    let mut s = stop.clone();
                    match tokio::select! { biased; _ = cancelled(&mut s) => return Chosen::Cancelled, r = colab.ask(gpu.clone(), hm) => r } {
                        Ok(given) => return Chosen::Gpu(given),
                        Err(e) if e.code == BLOCKED => return Chosen::Blocked,
                        Err(e) => code = e.code,
                    }
                    if code == 412 || !should_send_high_mem_param(&gpu, true) {
                        break;
                    }
                }
                if code != 412 {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            left.retain(|g| *g != gpu);
        } else {
            shown.change(|s| {
                s.round += 1;
                s.again = 0;
            });
            let mut picked = None;
            let r = {
                let enough = async {
                    tokio::select! {
                        _ = cancelled(&mut stop) => {}
                        p = asked_for(&mut picks) => picked = Some(p),
                    }
                };
                ask_strong(strong(&left), &colab, false, enough).await
            };
            if r.best.is_none() && r.refused.iter().any(|(_, e)| e.code == BLOCKED) {
                return Chosen::Blocked;
            }
            rounds += 1;
            closed = if !r.refused.is_empty() && r.refused.iter().all(|(_, e)| e.code == 412) { closed + 1 } else { 0 };
            if closed > 2 && r.best.is_none() {
                return Chosen::Full; // not the door closing behind one just released
            }
            arrived = r.best;
            wanted = picked;
        }
        if *stop.borrow() || wanted.is_some() {
            if let Some(g) = arrived {
                colab.release(g).await;
            }
            if *stop.borrow() {
                return Chosen::Cancelled;
            }
            continue;
        }
        let Some(given) = arrived else {
            // another GPU of the account is on: looked at again soon, to say so
            let pause = if closed > 0 { Duration::from_secs(8) } else { rest(rounds) };
            shown.change(|s| s.again = now() + pause.as_millis() as i64);
            tokio::select! {
                _ = cancelled(&mut stop) => return Chosen::Cancelled,
                p = asked_for(&mut picks) => wanted = Some(p),
                _ = tokio::time::sleep(pause) => {}
            }
            continue;
        };
        // it is on: the user decides
        let gpu = given.accelerator.to_uppercase();
        shown.change(|s| {
            s.arrived = gpu.clone();
            s.size = if gpu == "A100" { given.shape.clone() } else { String::new() };
            s.until = now() + TO_DECIDE.as_millis() as i64;
        });
        let said = tokio::select! {
            _ = cancelled(&mut stop) => None,
            p = picks.recv() => p,
            _ = tokio::time::sleep(TO_DECIDE) => Some(Pick::Use),
        };
        match said {
            Some(Pick::Use) => return Chosen::Gpu(given),
            None => {
                colab.release(given).await;
                return Chosen::Cancelled;
            }
            Some(other) => {
                colab.release(given).await;
                left.push(gpu.clone());
                shown.tile(&gpu, "left");
                if let Pick::Ask(g) = other {
                    wanted = Some(g);
                }
            }
        }
        shown.change(|s| {
            s.arrived.clear();
            s.until = 0;
        });
    }
}

/// What Colab answered and what the GPUs cost, on this device.
const FILE: &str = "gpu_asks.json";
const DAYS: i64 = 7;
/// Units per hour measured in December 2026; replaced by what the account pays, as soon as it is seen.
const RATES: &[(&str, f64, f64)] = &[("T4", 2.17, 2.17), ("L4", 2.73, 2.73), ("A100", 9.59, 13.10)];

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Asks {
    /// When, which one, was it given
    asks: Vec<(i64, String, bool)>,
    /// GPU → size → units per hour
    rates: std::collections::BTreeMap<String, std::collections::BTreeMap<String, f64>>,
}

static ASKS: Mutex<()> = Mutex::new(());

fn read(dir: &std::path::Path) -> Asks {
    std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn note(dir: &std::path::Path, f: impl FnOnce(&mut Asks)) {
    let _one = ASKS.lock().unwrap_or_else(|e| e.into_inner());
    let mut a = read(dir);
    f(&mut a);
    a.asks.retain(|x| x.0 > now() - DAYS * 86_400_000);
    let _ = std::fs::create_dir_all(dir);
    let _ = crate::storage::atomic_write_str(&dir.join(FILE), &serde_json::to_string(&a).unwrap_or_default(), false);
}

pub fn note_answer(dir: &std::path::Path, gpu: &str, given: bool) {
    note(dir, |a| a.asks.push((now(), gpu.to_uppercase(), given)));
}

pub fn note_rate(dir: &std::path::Path, gpu: &str, size: &str, rate: f64) {
    let (gpu, size) = (gpu.to_uppercase(), size.to_string());
    if rate > 0.0 && read(dir).rates.get(&gpu).and_then(|r| r.get(&size)) != Some(&rate) {
        note(dir, |a| {
            a.rates.entry(gpu).or_default().insert(size, rate);
        });
    }
}

/// (times given, times asked in the last days, units per hour from, to); zeros when not known.
pub fn known(dir: &std::path::Path, gpu: &str) -> (u32, u32, f64, f64) {
    let a = read(dir);
    let gpu = gpu.to_uppercase();
    let mine = a.asks.iter().filter(|x| x.1 == gpu && x.0 > now() - DAYS * 86_400_000);
    let (given, all) = mine.fold((0, 0), |(g, n), x| (g + x.2 as u32, n + 1));
    let seen: Vec<f64> = a.rates.get(&gpu).map(|r| r.values().copied().collect()).unwrap_or_default();
    let (lo, hi) = match seen.is_empty() {
        true => RATES.iter().find(|r| r.0 == gpu).map(|r| (r.1, r.2)).unwrap_or_default(),
        false => (seen.iter().copied().fold(f64::MAX, f64::min), seen.iter().copied().fold(0.0, f64::max)),
    };
    (given, all, lo, hi)
}

/// The next GPU the user asks for by name. Answers about one that has arrived mean nothing before it arrives.
async fn asked_for(picks: &mut mpsc::UnboundedReceiver<Pick>) -> String {
    loop {
        match picks.recv().await {
            Some(Pick::Ask(g)) => return g,
            Some(_) => {}
            None => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Colab with the times of the real one. `free`: what it has and after how many seconds it gives it.
    #[derive(Clone)]
    struct Fake {
        free: Arc<Mutex<Vec<(&'static str, u64)>>>,
        limit: usize,
        on: Arc<Mutex<Vec<String>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    fn colab(free: &[(&'static str, u64)], limit: usize) -> Fake {
        Fake { free: Arc::new(Mutex::new(free.to_vec())), limit, on: Default::default(), asked: Default::default() }
    }

    fn no(code: u16) -> ColabError {
        ColabError { code, message: format!("HTTP {code}") }
    }

    impl Colab for Fake {
        async fn ask(&self, gpu: String, hm: bool) -> Result<ColabAssignment, ColabError> {
            let name = format!("{gpu}{}", if gpu == "A100" && hm { " 80" } else { "" });
            self.asked.lock().unwrap().push(name.clone());
            if self.on.lock().unwrap().len() >= self.limit {
                tokio::time::sleep(Duration::from_secs(1)).await;
                return Err(no(412));
            }
            let when = self.free.lock().unwrap().iter().find(|f| f.0 == name).map(|f| f.1);
            tokio::time::sleep(Duration::from_secs(when.unwrap_or(31))).await;
            let mut on = self.on.lock().unwrap();
            match when {
                None => Err(no(503)),
                Some(_) if on.len() >= self.limit => Err(no(412)),
                Some(_) => {
                    on.push(name.clone());
                    Ok(ColabAssignment { endpoint: name, accelerator: gpu, shape: String::new(), proxy_url: String::new(), proxy_token: String::new() })
                }
            }
        }
        async fn release(&self, gpu: ColabAssignment) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.on.lock().unwrap().retain(|e| *e != gpu.endpoint);
        }
    }

    const PLAN: [&str; 4] = ["G4", "A100", "L4", "T4"];
    fn list(gpus: &[&str]) -> Vec<String> {
        gpus.iter().map(|g| g.to_string()).collect()
    }
    fn got(name: &str, secs: u64) -> (Option<String>, u64) {
        (Some(name.into()), secs)
    }

    impl Fake {
        /// Nothing stays on but `kept`, not even what Colab gives late.
        async fn only(&self, kept: &Option<String>) {
            tokio::time::sleep(Duration::from_secs(600)).await;
            assert_eq!(*self.on.lock().unwrap(), kept.clone().into_iter().collect::<Vec<_>>(), "nothing else stays on");
        }
        /// "Auto parallelo": (what is kept, seconds it took)
        async fn pick(&self, gpus: &[&str]) -> (Option<String>, u64) {
            let t = tokio::time::Instant::now();
            let (_tx, stop) = watch::channel(false);
            let kept = ask_together(&list(gpus), self, &stop).await.best.map(|b| b.endpoint);
            let secs = t.elapsed().as_secs();
            self.only(&kept).await;
            (kept, secs)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_t4_does_not_win_because_it_is_the_fastest() {
        // one GPU at a time, as the account allows; the L4 needs half a minute, the T4 three seconds
        assert_eq!(colab(&[("L4", 28), ("T4", 3)], 1).pick(&PLAN).await, got("L4", 31));
        assert_eq!(colab(&[("A100", 30), ("T4", 3)], 1).pick(&PLAN).await.0.as_deref(), Some("A100"));
        // all the others are taken: the T4, half a minute later and not two minutes
        assert_eq!(colab(&[("T4", 3)], 1).pick(&PLAN).await, got("T4", 34));
    }

    #[tokio::test(start_paused = true)]
    async fn the_strongest_is_kept_and_the_others_go_off() {
        assert_eq!(colab(&[("L4", 3), ("A100", 20), ("A100 80", 25)], 4).pick(&PLAN).await.0.as_deref(), Some("A100 80"));
        assert_eq!(colab(&[("G4", 3), ("L4", 9), ("A100", 12)], 4).pick(&PLAN).await, got("G4", 3));
        // the first one given closes the door to the others: it is kept
        assert_eq!(colab(&[("L4", 3), ("A100", 20)], 1).pick(&PLAN).await.0.as_deref(), Some("L4"));
        // a stronger one that never answers is not waited for ever
        assert_eq!(colab(&[("L4", 3), ("G4", 500)], 4).pick(&PLAN).await.1, 38);
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_gpus_that_are_accepted() {
        let c = colab(&[("T4", 3)], 1);
        assert_eq!(c.pick(&["A100", "L4"]).await.0, None);
        assert_eq!(*c.asked.lock().unwrap(), ["A100 80", "A100", "L4"]);
        assert_eq!(colab(&[("L4", 28), ("T4", 3)], 1).pick(&["A100", "L4"]).await.0.as_deref(), Some("L4"));
        assert_eq!(colab(&[("T4", 3)], 1).pick(&["T4"]).await, got("T4", 3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancel_ends_it_at_once() {
        let c = colab(&[("T4", 3), ("L4", 20)], 1);
        let (tx, stop) = watch::channel(false);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let _ = tx.send(true);
            std::future::pending::<()>().await;
        });
        let t = tokio::time::Instant::now();
        assert!(ask_together(&list(&PLAN), &c, &stop).await.best.is_none());
        assert_eq!(t.elapsed().as_secs(), 5);
        c.only(&None).await; // the L4 that came afterwards is off
        assert!(!c.asked.lock().unwrap().contains(&"T4".to_string()));
        // another GPU of the account is on: everybody says 412, quickly
        let (_tx, stop) = watch::channel(false);
        let r = ask_together(&list(&PLAN), &colab(&[("T4", 3), ("L4", 3)], 0), &stop).await;
        assert!(r.best.is_none() && r.refused.iter().all(|x| x.1.code == 412));
    }

    /// "Scelgo io" on `c`: what the user does and when (seconds after what is written in the first field appears).
    struct Search {
        c: Fake,
        picks: mpsc::UnboundedSender<Pick>,
        stop: watch::Sender<bool>,
        seen: mpsc::UnboundedReceiver<GpuSearch>,
        run: tokio::task::JoinHandle<Chosen>,
        start: tokio::time::Instant,
    }

    impl Search {
        fn new(c: Fake, gpus: &[&str]) -> Self {
            let (picks, p) = mpsc::unbounded_channel();
            let (stop, s) = watch::channel(false);
            let (out, seen) = mpsc::unbounded_channel();
            let (c2, g) = (c.clone(), list(gpus));
            let run = tokio::spawn(async move { choose(&g, &c2, p, &s, out).await });
            Self { c, picks, stop, seen, run, start: tokio::time::Instant::now() }
        }
        /// The first state in which `ok` is true
        async fn until(&mut self, ok: impl Fn(&GpuSearch) -> bool) -> GpuSearch {
            loop {
                let s = tokio::time::timeout(Duration::from_secs(3000), self.seen.recv()).await.expect("it never happened").expect("ended");
                if ok(&s) {
                    return s;
                }
            }
        }
        async fn end(self) -> (Option<String>, u64) {
            let kept = match self.run.await.unwrap() {
                Chosen::Gpu(g) => Some(g.endpoint),
                Chosen::Cancelled => None,
                Chosen::Full => Some("full".into()),
                Chosen::Blocked => Some("blocked".into()),
            };
            let secs = self.start.elapsed().as_secs();
            self.c.only(&kept).await;
            (kept, secs)
        }
    }
    fn state(s: &GpuSearch, gpu: &str) -> String {
        s.tiles.iter().find(|t| t.gpu == gpu).map(|t| if t.asking > 0 { "asking".into() } else { t.state.clone() }).unwrap_or_default()
    }

    #[tokio::test(start_paused = true)]
    async fn the_t4_can_be_taken_at_any_time_while_the_others_are_taken() {
        let mut s = Search::new(colab(&[("T4", 3)], 1), &PLAN);
        let x = s.until(|s| state(s, "L4") == "asking").await;
        assert_eq!((state(&x, "T4").as_str(), x.round), ("free", 1));
        let x = s.until(|s| s.again > 0).await;
        assert!(["G4", "A100", "L4"].iter().all(|g| state(&x, g) == "busy"), "{x:?}");
        s.until(|s| s.round == 3).await;
        s.picks.send(Pick::Use).unwrap(); // nothing has arrived: it means nothing
        s.picks.send(Pick::Ask("T4".into())).unwrap();
        let (kept, secs) = s.end().await;
        assert_eq!(kept.as_deref(), Some("T4"));
        assert!((120..135).contains(&secs), "{secs}"); // two rounds, then at once
    }

    #[tokio::test(start_paused = true)]
    async fn the_one_that_arrives_waits_two_minutes() {
        let mut s = Search::new(colab(&[("L4", 28), ("T4", 3)], 1), &PLAN);
        assert_eq!(s.until(|s| !s.arrived.is_empty()).await.arrived, "L4");
        s.picks.send(Pick::Use).unwrap();
        assert_eq!(s.end().await, got("L4", 28));
        // no answer: it is used, not lost
        assert_eq!(Search::new(colab(&[("L4", 28)], 1), &PLAN).end().await, got("L4", 148));
    }

    #[tokio::test(start_paused = true)]
    async fn one_let_go_is_not_asked_for_again_but_can_be_taken_back() {
        let c = colab(&[("L4", 3), ("T4", 3)], 1);
        let mut s = Search::new(c.clone(), &PLAN);
        s.until(|s| s.arrived == "L4").await;
        s.picks.send(Pick::Skip).unwrap();
        let x = s.until(|s| s.round == 3).await;
        assert_eq!((state(&x, "L4").as_str(), x.arrived.as_str()), ("left", ""));
        assert_eq!(c.asked.lock().unwrap().iter().filter(|a| *a == "L4").count(), 1);
        c.free.lock().unwrap().push(("A100", 20)); // now there is an A100
        let x = s.until(|s| s.arrived == "A100").await;
        assert_eq!(state(&x, "L4"), "left");
        s.picks.send(Pick::Ask("L4".into())).unwrap(); // the user prefers the L4 after all
        assert_eq!(s.end().await.0.as_deref(), Some("L4"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_t4_instead_of_the_one_that_arrived() {
        let mut s = Search::new(colab(&[("L4", 3), ("T4", 3)], 1), &PLAN);
        s.until(|s| s.arrived == "L4").await;
        s.picks.send(Pick::Ask("T4".into())).unwrap();
        assert_eq!(s.end().await.0.as_deref(), Some("T4"));
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_stays_on_after_a_cancel() {
        for when in ["asking", "arrived", "pause"] {
            let mut s = Search::new(colab(&[("L4", if when == "asking" { 25 } else { 3 }), ("T4", 3)], 1), if when == "pause" { &["A100", "T4"] } else { &PLAN });
            match when {
                "asking" => s.until(|s| state(s, "L4") == "asking").await,
                "arrived" => s.until(|s| s.arrived == "L4").await,
                _ => s.until(|s| s.again > 0).await,
            };
            s.stop.send(true).unwrap();
            assert_eq!(s.end().await.0, None, "{when}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_rests_grow_and_a_blocked_account_is_left_alone() {
        assert_eq!([1, 2, 3, 7, 8, 200].map(|n| rest(n).as_secs()), [20, 40, 60, 240, 300, 300]);
        // in an hour of search the strong GPUs are asked for about fifteen times, not eighty
        let c = colab(&[("T4", 3)], 1);
        let s = Search::new(c.clone(), &PLAN);
        tokio::time::sleep(Duration::from_secs(3600)).await;
        let asked = c.asked.lock().unwrap().iter().filter(|a| *a == "L4").count();
        assert!((12..20).contains(&asked), "{asked}");
        s.stop.send(true).unwrap();
        assert_eq!(s.end().await.0, None);
        #[derive(Clone)]
        struct No(Arc<Mutex<u32>>);
        impl Colab for No {
            async fn ask(&self, _: String, _: bool) -> Result<ColabAssignment, ColabError> { *self.0.lock().unwrap() += 1; Err(no(BLOCKED)) }
            async fn release(&self, _: ColabAssignment) {}
        }
        let (n, (_t, stop), (_p, picks), (out, _o)) = (No(Default::default()), watch::channel(false), mpsc::unbounded_channel(), mpsc::unbounded_channel());
        assert!(matches!(choose(&list(&PLAN), &n, picks, &stop, out).await, Chosen::Blocked) && *n.0.lock().unwrap() <= 4);
    }

    #[tokio::test(start_paused = true)]
    async fn another_gpu_of_the_account_is_on() {
        let s = Search::new(colab(&[("L4", 3), ("T4", 3)], 0), &PLAN);
        assert!(matches!(tokio::time::timeout(Duration::from_secs(60), s.run).await.unwrap().unwrap(), Chosen::Full));
    }

    /// What Colab answered in the last days, and what each GPU costs
    #[test]
    fn answers_and_costs_are_remembered() {
        let d = std::env::temp_dir().join(format!("daemon-gpu-{}", uuid::Uuid::new_v4().simple()));
        assert_eq!(known(&d, "L4"), (0, 0, 2.73, 2.73));
        for given in [true, false, false] {
            note_answer(&d, "L4", given);
        }
        note_rate(&d, "A100", "Standard", 9.59);
        note_rate(&d, "A100", "High-RAM", 13.1);
        note_rate(&d, "G4", "High-RAM", 8.0);
        assert_eq!(known(&d, "L4"), (1, 3, 2.73, 2.73));
        assert_eq!(known(&d, "A100"), (0, 0, 9.59, 13.1));
        assert_eq!(known(&d, "G4"), (0, 0, 8.0, 8.0));
        assert_eq!(known(&d, "B200"), (0, 0, 0.0, 0.0));
        let old = std::fs::read_to_string(d.join(FILE)).unwrap().replace(&now().to_string()[..5], "10000");
        std::fs::write(d.join(FILE), old).unwrap();
        note_answer(&d, "L4", true);
        assert_eq!(known(&d, "L4").1, 1, "only the last days");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test(start_paused = true)]
    async fn with_only_the_t4_accepted_there_is_nothing_to_wait_for() {
        assert_eq!(Search::new(colab(&[("T4", 3)], 1), &["T4"]).end().await, got("T4", 3));
    }
}
