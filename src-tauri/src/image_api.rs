//! For the chat when a picture model is chosen: the message becomes the prompt. Uses the chat model when it makes pictures, else
//! the model chosen for the pictures. How it is asked is found by `makers`.

use crate::AppController;
use serde_json::{json, Value};

#[tauri::command]
pub async fn api_image_generate(prompt: String, width: Option<u32>, height: Option<u32>, ctrl: tauri::State<'_, std::sync::Arc<AppController>>) -> Result<Value, String> {
    let target = crate::providers::chat_image_target().or_else(|| crate::providers::media_target(false)).ok_or("Nessun modello per le immagini: sceglilo nella pagina Immagini.")?;
    let (names, who) = crate::makers::studio::for_chat(&ctrl, &target, false, prompt.trim(), &[], width.zip(height), 0).await?;
    Ok(json!({ "names": names, "model": who }))
}
