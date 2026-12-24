//! The answers being written: one for each chat, as many together as the model in use can serve. The others wait in
//! line and start by themselves.
use crate::chat::{ChatStreamState, LlmChatClient};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Chats answered together by an API model. The providers do not say how many they accept; as many as the biggest GPU.
pub const API_PLACES: usize = 4;

/// A chat at work, for the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunInfo {
    pub chat: String,
    /// The answer being written; empty: the chat is being compacted
    pub message: String,
    /// In line: the model has no place for it yet
    pub waiting: bool,
}

pub struct Run {
    pub chat: String,
    pub message: String,
    /// Its own: Stop, added messages and "Rispondi subito" act on this answer only
    pub client: LlmChatClient,
    /// What is on screen, for a page that was asleep
    pub state: Mutex<ChatStreamState>,
    /// The model that answers, and how many chats it serves together
    model: String,
    places: usize,
    working: AtomicBool,
    /// Where the model answers, once it works
    url: Mutex<String>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
}

impl Run {
    pub fn working(&self) -> bool {
        self.working.load(Ordering::SeqCst)
    }
    pub fn places(&self) -> usize {
        self.places
    }
    pub fn set_url(&self, url: &str) {
        *lock(&self.url) = url.to_string();
    }
    /// The task that does the work, to drop it if it does not end.
    pub fn set_task(&self, t: tokio::task::AbortHandle) {
        *lock(&self.task) = Some(t);
    }
}

#[derive(Default)]
pub struct Runs {
    /// In order of arrival
    list: Mutex<Vec<Arc<Run>>>,
    /// The last answers that ended, for a page that was asleep then
    ended: Mutex<Vec<ChatStreamState>>,
    moved: tokio::sync::Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Runs {
    /// A new answer of `chat`: it works once `turn` says so.
    pub fn add(&self, chat: &str, message: &str, client: LlmChatClient, model: &str, places: usize) -> Arc<Run> {
        let run = Arc::new(Run {
            chat: chat.into(),
            message: message.into(),
            client,
            state: Mutex::new(ChatStreamState::start(message)),
            model: model.into(),
            places: places.max(1),
            working: AtomicBool::new(false),
            url: Default::default(),
            task: Default::default(),
        });
        lock(&self.list).push(run.clone());
        run
    }

    /// Gives a place to `run` if there is one, else says how many are in line before it.
    fn place(&self, run: &Arc<Run>) -> Option<usize> {
        let l = lock(&self.list);
        let same = || l.iter().filter(|r| r.model == run.model);
        let working = same().filter(|r| r.working()).count();
        let ahead = same().take_while(|r| !Arc::ptr_eq(r, run)).filter(|r| !r.working()).count();
        if working + ahead < run.places {
            run.working.store(true, Ordering::SeqCst);
            return None;
        }
        Some(ahead)
    }

    /// Waits for the turn of `run`: first come, first served. `waiting` hears how many are before it, every time it
    /// changes. False = stopped meanwhile.
    pub async fn turn(&self, run: &Arc<Run>, mut waiting: impl FnMut(usize)) -> bool {
        let mut told = None;
        loop {
            let moved = self.moved.notified();
            tokio::pin!(moved);
            moved.as_mut().enable();
            if run.client.is_stopped() {
                return false;
            }
            let Some(ahead) = self.place(run) else {
                self.moved.notify_waiters(); // the line has moved
                return true;
            };
            if told.replace(ahead) != Some(ahead) {
                waiting(ahead);
            }
            tokio::select! {
                _ = moved => {}
                _ = run.client.until_cancelled() => {}
            }
        }
    }

    /// The answer is over: its place goes to the next one in line.
    pub fn end(&self, run: &Arc<Run>) {
        lock(&self.list).retain(|r| !Arc::ptr_eq(r, run));
        if !run.message.is_empty() {
            let mut st = lock(&run.state).clone();
            st.done = true;
            let mut e = lock(&self.ended);
            if e.len() >= 8 {
                e.remove(0);
            }
            e.push(st);
        }
        self.moved.notify_waiters();
    }

    /// Stops what this chat is doing and waits for its end; after `patience` it is dropped (that closes its request, so
    /// the server frees the place) and returned, because it could not say by itself that it was over.
    pub async fn finish(&self, chat: &str, patience: Duration) -> Option<Arc<Run>> {
        let run = self.of(chat)?;
        run.client.cancel().await;
        let gone = async {
            loop {
                let moved = self.moved.notified();
                tokio::pin!(moved);
                moved.as_mut().enable();
                if !lock(&self.list).iter().any(|r| Arc::ptr_eq(r, &run)) {
                    return;
                }
                moved.await;
            }
        };
        if tokio::time::timeout(patience, gone).await.is_ok() {
            return None;
        }
        if let Some(t) = lock(&run.task).take() {
            t.abort();
        }
        self.end(&run);
        Some(run)
    }

    pub fn of(&self, chat: &str) -> Option<Arc<Run>> {
        lock(&self.list).iter().find(|r| r.chat == chat).cloned()
    }

    /// Without the ones being stopped: for the user they are already over.
    pub fn list(&self) -> Vec<RunInfo> {
        lock(&self.list).iter().filter(|r| !r.client.is_stopped()).map(|r| RunInfo { chat: r.chat.clone(), message: r.message.clone(), waiting: !r.working() }).collect()
    }

    /// The chats that must not be touched now.
    pub fn chats(&self) -> HashSet<String> {
        lock(&self.list).iter().map(|r| r.chat.clone()).collect()
    }

    /// Is an answer coming from this address?
    pub fn on(&self, url: &str) -> bool {
        !url.is_empty() && lock(&self.list).iter().any(|r| r.working() && *lock(&r.url) == url)
    }

    /// Everything written so far by the answers at work and by the last ones that ended.
    pub fn states(&self) -> Vec<ChatStreamState> {
        let mut all = lock(&self.ended).clone();
        all.extend(lock(&self.list).iter().filter(|r| !r.message.is_empty()).map(|r| lock(&r.state).clone()));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(r: &Runs, chat: &str, model: &str, places: usize) -> Arc<Run> {
        r.add(chat, &format!("a-{chat}"), LlmChatClient::new(), model, places)
    }
    /// `run` in line; what it hears goes in the list.
    fn wait_for(r: &Arc<Runs>, run: &Arc<Run>) -> (tokio::task::JoinHandle<bool>, Arc<Mutex<Vec<usize>>>) {
        let (r, run, heard) = (r.clone(), run.clone(), Arc::new(Mutex::new(vec![])));
        let h = heard.clone();
        (tokio::spawn(async move { r.turn(&run, |n| lock(&h).push(n)).await }), heard)
    }
    async fn a_moment() {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    #[tokio::test]
    async fn as_many_as_the_model_serves_and_the_others_in_line() {
        let r = Arc::new(Runs::default());
        let all: Vec<_> = ["a", "b", "c", "d"].map(|c| add(&r, c, "gpu", 2)).into_iter().collect();
        for x in &all[..2] {
            assert!(r.turn(x, |_| panic!("there is a place")).await);
        }
        let ((c, c_heard), (d, d_heard)) = (wait_for(&r, &all[2]), wait_for(&r, &all[3]));
        a_moment().await;
        assert_eq!((lock(&c_heard).clone(), lock(&d_heard).clone()), (vec![0], vec![1]));
        assert_eq!(r.list().iter().map(|i| (i.chat.as_str(), i.waiting)).collect::<Vec<_>>(), [("a", false), ("b", false), ("c", true), ("d", true)]);
        // another model has a line of its own
        assert!(r.turn(&add(&r, "api", "https://api", 4), |_| panic!("there is a place")).await);
        r.end(&all[1]);
        assert!(c.await.unwrap());
        a_moment().await;
        assert_eq!(lock(&d_heard).clone(), [1, 0], "it is the next one now");
        r.end(&all[0]);
        assert!(d.await.unwrap());
        assert_eq!(r.list().iter().filter(|i| i.waiting).count(), 0);
    }

    #[tokio::test]
    async fn stop_in_line_leaves_the_place_to_the_next_one() {
        let r = Arc::new(Runs::default());
        let all: Vec<_> = ["a", "b", "c"].map(|c| add(&r, c, "gpu", 1)).into_iter().collect();
        assert!(r.turn(&all[0], |_| ()).await);
        let ((b, _), (c, heard)) = (wait_for(&r, &all[1]), wait_for(&r, &all[2]));
        a_moment().await;
        all[1].client.cancel().await;
        assert!(!b.await.unwrap(), "stopped while it waited");
        assert!(!r.list().iter().any(|i| i.chat == "b"), "over, for who looks at it");
        r.end(&all[1]);
        a_moment().await;
        assert_eq!(lock(&heard).clone(), [1, 0]);
        r.end(&all[0]);
        assert!(c.await.unwrap());
    }

    #[tokio::test]
    async fn a_new_message_waits_for_the_end_of_the_old_answer() {
        let r = Arc::new(Runs::default());
        assert!(r.finish("a", Duration::from_secs(1)).await.is_none(), "nothing to finish");
        let old = add(&r, "a", "gpu", 2);
        let (r2, o2) = (r.clone(), old.clone());
        tokio::spawn(async move { o2.client.until_cancelled().await; r2.end(&o2); });
        assert!(r.finish("a", Duration::from_secs(5)).await.is_none(), "it ended by itself");
        assert!(r.of("a").is_none());
        // one that does not end is dropped, and its place is free
        let stuck = add(&r, "a", "gpu", 1);
        assert!(r.turn(&stuck, |_| ()).await);
        let t = tokio::spawn(std::future::pending::<()>());
        stuck.set_task(t.abort_handle());
        assert!(Arc::ptr_eq(&r.finish("a", Duration::from_millis(50)).await.unwrap(), &stuck));
        assert!(t.await.unwrap_err().is_cancelled());
        assert!(r.turn(&add(&r, "a", "gpu", 1), |_| panic!("the place is free")).await);
    }

    #[tokio::test]
    async fn the_page_can_catch_up_with_every_chat() {
        let r = Runs::default();
        let (a, b, c) = (add(&r, "a", "gpu", 3), add(&r, "b", "gpu", 3), r.add("c", "", LlmChatClient::new(), "gpu", 3));
        lock(&a.state).content = "finita".into();
        lock(&b.state).content = "a metà".into();
        for x in [&a, &b, &c] { assert!(r.turn(x, |_| ()).await); }
        b.set_url("https://gpu");
        assert!(r.on("https://gpu") && !r.on("https://altra") && !r.on(""));
        r.end(&a);
        let st: Vec<_> = r.states().into_iter().map(|s| (s.message_id, s.content, s.done)).collect();
        assert_eq!(st, [("a-a".into(), "finita".to_string(), true), ("a-b".into(), "a metà".into(), false)]);
        assert_eq!(r.chats(), HashSet::from(["b".into(), "c".into()]));
        for n in 0..12 { let x = add(&r, &format!("n{n}"), "gpu", 9); r.end(&x); }
        assert_eq!(r.states().len(), 9, "the last eight and the one at work");
    }
}
