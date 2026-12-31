use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{watch, Mutex};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use url::Url;
use uuid::Uuid;

pub struct ColabJupyterClient {
    http: Client,
    cancel_txs: Arc<Mutex<Vec<watch::Sender<bool>>>>,
    /// proxy_url -> id of the secondary kernel used for discovery/heartbeat, so those quick
    /// probes never queue behind a long-running launcher cell in the main kernel.
    side_kernels: Arc<Mutex<HashMap<String, String>>>,
}

impl ColabJupyterClient {
    pub fn new() -> Self {
        let http = crate::http_client_builder()
            .connect_timeout(std::time::Duration::from_secs(25))
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .expect("reqwest client");
        Self {
            http,
            cancel_txs: Arc::new(Mutex::new(Vec::new())),
            side_kernels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn cancel_active(&self) {
        let mut guard = self.cancel_txs.lock().await;
        for tx in guard.drain(..) {
            let _ = tx.send(true);
        }
    }

    /// Sends Jupyter `POST /api/kernels/{id}/interrupt` to stop any running cell
    /// (e.g. an old heartbeat or cancelled remote_start.py) so the next `execute_python`
    /// starts immediately instead of queueing forever behind a busy kernel.
    pub async fn interrupt_kernel(&self, proxy_url: &str, proxy_token: &str) {
        let base = proxy_url.trim_end_matches('/');
        let kernels_url = format!("{base}/api/kernels");
        let Ok(resp) = self
            .http
            .get(&kernels_url)
            .header("X-Colab-Client-Agent", "colab-cli")
            .header("X-Colab-Runtime-Proxy-Token", proxy_token)
            .header("Authorization", format!("token {proxy_token}"))
            .send()
            .await
        else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let Ok(text) = resp.text().await else {
            return;
        };
        let Ok(arr) = serde_json::from_str::<Vec<Value>>(&text) else {
            return;
        };
        let side_id = self.side_kernels.lock().await.get(base).cloned();
        for k in arr {
            if let Some(id) = k.get("id").and_then(|v| v.as_str()) {
                if !id.is_empty() && Some(id) != side_id.as_deref() {
                    let int_url = format!("{base}/api/kernels/{id}/interrupt");
                    let _ = self
                        .http
                        .post(&int_url)
                        .header("X-Colab-Client-Agent", "colab-cli")
                        .header("X-Colab-Runtime-Proxy-Token", proxy_token)
                        .header("Authorization", format!("token {proxy_token}"))
                        .header(reqwest::header::CONTENT_LENGTH, "0")
                        .body("")
                        .send()
                        .await;
                }
            }
        }
    }

    async fn list_kernel_ids(&self, proxy_url: &str, proxy_token: &str) -> Option<Vec<String>> {
        let base = proxy_url.trim_end_matches('/');
        let resp = self
            .http
            .get(format!("{base}/api/kernels"))
            .header("X-Colab-Client-Agent", "colab-cli")
            .header("X-Colab-Runtime-Proxy-Token", proxy_token)
            .header("Authorization", format!("token {proxy_token}"))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let arr = serde_json::from_str::<Vec<Value>>(&resp.text().await.ok()?).ok()?;
        Some(
            arr.iter()
                .filter_map(|v| v.get("id").and_then(|x| x.as_str()))
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect(),
        )
    }

    async fn get_or_create_kernel_id(
        &self,
        proxy_url: &str,
        proxy_token: &str,
        side: bool,
    ) -> Result<String, String> {
        let base = proxy_url.trim_end_matches('/');
        let kernels_url = format!("{base}/api/kernels");
        let known_side = self.side_kernels.lock().await.get(base).cloned();

        // Kernels are listed in creation order: the first one is always the MAIN kernel (launchers),
        // the second one (if any) is reused as SIDE kernel, even across app restarts.
        if let Some(ids) = self.list_kernel_ids(proxy_url, proxy_token).await {
            if side {
                let sid = known_side
                    .filter(|k| ids.contains(k) && ids.first() != Some(k))
                    .or_else(|| ids.get(1).cloned());
                if let Some(sid) = sid {
                    let mut guard = self.side_kernels.lock().await;
                    if guard.len() > 8 {
                        guard.clear();
                    }
                    guard.insert(base.to_string(), sid.clone());
                    return Ok(sid);
                }
                if ids.is_empty() {
                    // No main kernel yet: create it first so the side kernel is never kernel #1
                    let _ = Box::pin(self.get_or_create_kernel_id(proxy_url, proxy_token, false)).await;
                }
            } else if let Some(id) = ids.first() {
                return Ok(id.clone());
            }
        }

        let kernel_body = r#"{"name":"python3"}"#;
        let resp = self
            .http
            .post(&kernels_url)
            .header("X-Colab-Client-Agent", "colab-cli")
            .header("X-Colab-Runtime-Proxy-Token", proxy_token)
            .header("Authorization", format!("token {proxy_token}"))
            .header("Content-Type", "application/json")
            .header(reqwest::header::CONTENT_LENGTH, kernel_body.len().to_string())
            .body(kernel_body)
            .send()
            .await
            .map_err(|e| format!("Avvio kernel Jupyter fallito: {e}"))?;

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let preview: String = text.chars().take(240).collect();
            return Err(format!(
                "Avvio kernel Jupyter fallito HTTP {}: {preview}",
                status.as_u16()
            ));
        }
        let j: Value =
            serde_json::from_str(&text).map_err(|e| format!("JSON kernel non valido: {e}"))?;
        let id = j
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            return Err(format!("ID kernel mancante: {text}"));
        }
        if side {
            self.side_kernels.lock().await.insert(base.to_string(), id.clone());
        }
        Ok(id)
    }

    /// Runs `script_body` in the MAIN kernel (model launchers).
    pub async fn execute_python<F>(
        &self,
        proxy_url: &str,
        proxy_token: &str,
        script_body: &str,
        env_vars: &HashMap<String, String>,
        timeout_sec: u64,
        on_line: F,
    ) -> Result<bool, String>
    where
        F: FnMut(String) + Send,
    {
        self.execute_python_in(proxy_url, proxy_token, script_body, env_vars, timeout_sec, false, on_line)
            .await
    }

    /// Runs a quick probe (discovery, heartbeat) in a dedicated SIDE kernel, so it answers even
    /// while a launcher is busy downloading models in the main kernel.
    pub async fn execute_python_side<F>(
        &self,
        proxy_url: &str,
        proxy_token: &str,
        script_body: &str,
        env_vars: &HashMap<String, String>,
        timeout_sec: u64,
        on_line: F,
    ) -> Result<bool, String>
    where
        F: FnMut(String) + Send,
    {
        self.execute_python_in(proxy_url, proxy_token, script_body, env_vars, timeout_sec, true, on_line)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_python_in<F>(
        &self,
        proxy_url: &str,
        proxy_token: &str,
        script_body: &str,
        env_vars: &HashMap<String, String>,
        timeout_sec: u64,
        side: bool,
        mut on_line: F,
    ) -> Result<bool, String>
    where
        F: FnMut(String) + Send,
    {
        let kernel_id = self.get_or_create_kernel_id(proxy_url, proxy_token, side).await?;
        let session_id = Uuid::new_v4().to_string();
        let msg_id = Uuid::new_v4().to_string();

        let ws_base = if let Some(rest) = proxy_url.trim_end_matches('/').strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = proxy_url.trim_end_matches('/').strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            proxy_url.trim_end_matches('/').to_string()
        };

        let mut ws_url = Url::parse(&format!("{ws_base}/api/kernels/{kernel_id}/channels"))
            .map_err(|e| format!("URL WebSocket non valido: {e}"))?;
        ws_url
            .query_pairs_mut()
            .append_pair("session_id", &session_id)
            .append_pair("token", proxy_token)
            .append_pair("colab-runtime-proxy-token", proxy_token);

        let mut env_prefix = String::from("import json as _j, os\nos.makedirs('/content', exist_ok=True)\nos.chdir('/content')\n");
        if !env_vars.is_empty() {
            let env_json = serde_json::to_string(env_vars).unwrap_or_else(|_| "{}".into());
            let env_lit = serde_json::to_string(&env_json).unwrap_or_else(|_| "\"{}\"".into());
            env_prefix.push_str(&format!("os.environ.update({{str(k): str(v) for k, v in _j.loads({env_lit}).items()}})\n"));
        }
        let full_code = format!("{env_prefix}{script_body}");

        let mut req = ws_url
            .as_str()
            .into_client_request()
            .map_err(|e| format!("Richiesta WS non valida: {e}"))?;
        req.headers_mut().insert(
            "X-Colab-Client-Agent",
            HeaderValue::from_static("colab-cli"),
        );
        if let Ok(hv) = HeaderValue::from_str(proxy_token) {
            req.headers_mut()
                .insert("X-Colab-Runtime-Proxy-Token", hv);
        }

        let (ws_stream, _) = tokio_tungstenite::connect_async(req)
            .await
            .map_err(|e| format!("Connessione WebSocket Colab fallita: {e}"))?;

        let (mut write, mut read) = ws_stream.split();

        let exec_payload = json!({
            "channel": "shell",
            "header": {
                "msg_id": msg_id,
                "username": "colab-rust",
                "session": session_id,
                "date": chrono::Utc::now().to_rfc3339(),
                "msg_type": "execute_request",
                "version": "5.3"
            },
            "parent_header": {},
            "metadata": {},
            "content": {
                "code": full_code,
                "silent": false,
                "store_history": false,
                "user_expressions": {},
                "allow_stdin": false,
                "stop_on_error": true
            }
        })
        .to_string();

        write
            .send(Message::Text(exec_payload.into()))
            .await
            .map_err(|e| format!("Invio execute_request fallito: {e}"))?;

        let (tx, mut rx) = watch::channel(false);
        {
            let mut guard = self.cancel_txs.lock().await;
            guard.retain(|s| !s.is_closed());
            guard.push(tx);
        }

        let mut line_buf = String::new();
        let mut succeeded = true;

        let deadline = tokio::time::sleep(std::time::Duration::from_secs(timeout_sec));
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                _ = &mut deadline => {
                    on_line("Timeout esecuzione remota su Colab.".into());
                    succeeded = false;
                    break;
                }
                _ = rx.changed() => {
                    if *rx.borrow() {
                        succeeded = false;
                        break;
                    }
                }
                maybe_msg = read.next() => {
                    match maybe_msg {
                        None => {
                            succeeded = false;
                            break;
                        }
                        Some(Err(e)) => {
                            on_line(format!("Connessione WebSocket Colab persa: {e}"));
                            succeeded = false;
                            break;
                        }
                        Some(Ok(Message::Text(txt))) => {
                            if let Ok(j) = serde_json::from_str::<Value>(&txt) {
                                let parent_id = j
                                    .get("parent_header")
                                    .and_then(|p| p.get("msg_id"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if parent_id != msg_id {
                                    continue;
                                }
                                let msg_type = j.get("msg_type").and_then(|v| v.as_str()).unwrap_or("");
                                let content = j.get("content");
                                match msg_type {
                                    "stream" => {
                                        if let Some(chunk) = content.and_then(|c| c.get("text")).and_then(|v| v.as_str()) {
                                            line_buf.push_str(chunk);
                                            while let Some(idx) = line_buf.find('\n') {
                                                let line = line_buf[..idx].trim_end_matches('\r').to_string();
                                                line_buf.drain(..=idx);
                                                on_line(line);
                                            }
                                        }
                                    }
                                    "error" => {
                                        succeeded = false;
                                        let ename = content.and_then(|c| c.get("ename")).and_then(|v| v.as_str()).unwrap_or("Error");
                                        let evalue = content.and_then(|c| c.get("evalue")).and_then(|v| v.as_str()).unwrap_or("");
                                        on_line(format!("ERRORE REMOTO: {ename}: {evalue}"));
                                    }
                                    "execute_reply" => {
                                        let status = content.and_then(|c| c.get("status")).and_then(|v| v.as_str()).unwrap_or("");
                                        // the "error" message with the same text usually came first
                                        if status == "error" && succeeded {
                                            succeeded = false;
                                            let ename = content.and_then(|c| c.get("ename")).and_then(|v| v.as_str()).unwrap_or("Error");
                                            let evalue = content.and_then(|c| c.get("evalue")).and_then(|v| v.as_str()).unwrap_or("");
                                            if !evalue.is_empty() {
                                                on_line(format!("{ename}: {evalue}"));
                                            }
                                        }
                                        if !line_buf.is_empty() {
                                            on_line(line_buf.trim_end_matches('\r').to_string());
                                            line_buf.clear();
                                        }
                                        break;
                                    }
                                    "status" => {
                                        let exec_state = content.and_then(|c| c.get("execution_state")).and_then(|v| v.as_str()).unwrap_or("");
                                        if exec_state == "dead" {
                                            succeeded = false;
                                            on_line("Kernel Colab terminato inattesamente (possibile OOM).".into());
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some(Ok(Message::Ping(p))) => {
                            let _ = write.send(Message::Pong(p)).await;
                        }
                        Some(Ok(Message::Close(_))) => {
                            succeeded = false;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        let _ = write.send(Message::Close(None)).await;
        {
            let mut guard = self.cancel_txs.lock().await;
            guard.retain(|s| !s.is_closed());
        }
        Ok(succeeded)
    }
}

impl Default for ColabJupyterClient {
    fn default() -> Self {
        Self::new()
    }
}
