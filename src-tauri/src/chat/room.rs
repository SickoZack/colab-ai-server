//! The memory the conversations at work share. llama.cpp keeps them all in one as big as the context: each of them can
//! fill it alone, two long ones together cannot, and when it overflows the server drops every request at work. So a
//! request takes its part before it leaves, and waits while there is not enough.
use super::*;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How many tokens a server holds, and the free ones.
type Room = (usize, Arc<Semaphore>);
static ROOMS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Room>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// What llama-server says when the conversations at work filled its memory together. One that is too long by itself
/// gets another message (`is_context_overflow`).
pub(super) fn is_crowded(err: &str) -> bool {
    err.contains("Context size has been exceeded")
}

/// Held while the request runs.
pub(super) struct Part(#[allow(dead_code)] Option<OwnedSemaphorePermit>);

/// None = nothing to share: an API, an engine that gives each conversation its own memory, one conversation at a time.
fn room_for(endpoint: &str, body: &Value, whole: bool) -> Option<(Arc<Semaphore>, u32)> {
    let key = format!("{}|{}", endpoint.trim_end_matches("/v1/chat/completions"), body["model"].as_str()?);
    let (slots, shared) = *SLOTS.lock().unwrap_or_else(|e| e.into_inner()).get(&key)?;
    let size = *CTX_SIZES.lock().unwrap_or_else(|e| e.into_inner()).get(&key)? as usize;
    if !shared || slots < 2 || size == 0 {
        return None;
    }
    let read = crate::compact::approx_tokens(body["messages"].as_array()?) + crate::compact::tokens_of(&body["tools"]);
    // what it will write is not known: an ordinary answer, and the reasoning it may do
    let think = match body["reasoning_budget_tokens"].as_i64().unwrap_or(0) { n if n < 0 => 16_384, n => n as usize };
    let write = body["max_tokens"].as_u64().map(|n| n as usize).unwrap_or(((size / 8).clamp(1024, 8192) + think).min(size / 3));
    let part = if whole { size } else { (read + write).min(size) };
    let mut rooms = ROOMS.lock().unwrap_or_else(|e| e.into_inner());
    let room = rooms.entry(key).or_insert_with(|| (0, Arc::new(Semaphore::new(0))));
    if room.0 != size {
        *room = (size, Arc::new(Semaphore::new(size))); // first time, or the model came back with another context
    }
    Some((room.1.clone(), part as u32))
}

impl LlmChatClient {
    /// Takes the part a request needs (`whole` = all the memory for itself), first come first served. `say` runs when
    /// there is some waiting to do. None = stopped by the user.
    pub(super) async fn take_room(&self, endpoint: &str, body: &Value, whole: bool, rx: &watch::Receiver<bool>, say: impl FnOnce()) -> Option<Part> {
        let Some((free, part)) = room_for(endpoint, body, whole) else { return Some(Part(None)) };
        let turn = free.acquire_many_owned(part);
        tokio::pin!(turn);
        tokio::select! {
            p = &mut turn => return Some(Part(p.ok())),
            _ = tokio::time::sleep(Duration::from_millis(800)) => say(),
        }
        tokio::select! {
            p = &mut turn => Some(Part(p.ok())),
            _ = self.until_stopped(rx) => None,
        }
    }
}
