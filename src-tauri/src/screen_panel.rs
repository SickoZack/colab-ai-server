//! The screen of the agent in the panel beside the chat: who looks at it sees what the agent sees, and can use it too.
//! Only Linux has one for now (screen.rs); elsewhere there is none to show.
use serde_json::Value;

/// The screens that are on: chat, size, title of the window in front.
#[tauri::command]
pub async fn agent_screens() -> Vec<Value> {
    #[cfg(target_os = "linux")]
    return tauri::async_runtime::spawn_blocking(crate::screen::all).await.unwrap_or_default();
    #[cfg(not(target_os = "linux"))]
    vec![]
}

/// The picture of now, or nothing when it is the one already there (see `Screen::frame`).
#[tauri::command]
pub async fn agent_screen_frame(chat: String, have: u32) -> Result<tauri::ipc::Response, String> {
    #[cfg(target_os = "linux")]
    {
        let s = crate::screen::of(&chat).ok_or("closed")?;
        tauri::async_runtime::spawn_blocking(move || s.frame(have)).await.map_err(|e| e.to_string())?.map(tauri::ipc::Response::new)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (chat, have);
        Err("closed".into())
    }
}

/// The mouse and the keyboard of the user over the picture.
#[tauri::command]
pub async fn agent_screen_do(chat: String, what: Value) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let s = crate::screen::of(&chat).ok_or("closed")?;
        tauri::async_runtime::spawn_blocking(move || s.hands(&what)).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (chat, what);
        Ok(())
    }
}

/// Closes it, with the programs that are in it.
#[tauri::command]
pub async fn agent_screen_close(chat: String) {
    #[cfg(target_os = "linux")]
    if let Some(s) = crate::screen::of(&chat) { s.shut().await; }
    #[cfg(not(target_os = "linux"))]
    let _ = chat;
}
