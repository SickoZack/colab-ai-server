use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::RngCore;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;
use url::Url;

// Google's public OAuth client of the Cloud SDK (gcloud "installed app" flow, the same one Colab's
// tools use). It is published by Google and is not a secret of this project or of its users.
const CLIENT_ID: &str =
    "764086051850-6qr4p6gpi6hn506pt8ejuq83di341hur.apps.googleusercontent.com";
const CLIENT_SECRET: &str = "d-FL95Q19q7MQmFpd7hHD0Ty";
const AUTH_URI: &str = "https://accounts.google.com/o/oauth2/auth";
const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const REDIRECT_URI: &str = "https://sdk.cloud.google.com/applicationdefaultauthcode.html";
const SCOPES: &str = "openid https://www.googleapis.com/auth/userinfo.profile https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/colaboratory https://www.googleapis.com/auth/drive.file";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredAuth {
    access_token: String,
    refresh_token: String,
    expires_at_ms: i64,
    pending_code_verifier: String,
    civitai_token: String,
    /// Hugging Face token (read access is enough): downloads the prebuilt llama.cpp from the private repo
    #[serde(default)]
    hf_token: String,
    /// Optional Brave Search API key: reliable web search for the chat (otherwise free public sources)
    #[serde(default)]
    search_api_key: String,
}

pub struct ColabAuth {
    store_path: PathBuf,
    http: Client,
    state: Arc<Mutex<StoredAuth>>,
}

impl ColabAuth {
    /// Where the data of the app is.
    pub fn dir(&self) -> PathBuf {
        self.store_path.parent().map(PathBuf::from).unwrap_or_default()
    }

    pub fn new(data_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let store_path = data_dir.join("auth_store.json");
        let loaded = crate::storage::read_json_with_backup::<StoredAuth>(&store_path)
            .unwrap_or_default();

        let http = crate::http_client_builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("reqwest client");

        Self {
            store_path,
            http,
            state: Arc::new(Mutex::new(loaded)),
        }
    }

    fn persist_sync(&self, data: &StoredAuth) {
        if let Ok(json) = serde_json::to_string_pretty(data) {
            let _ = crate::storage::atomic_write_str(&self.store_path, &json, true);
        }
    }

    pub fn generate_pkce_pair() -> (String, String) {
        let mut buf = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut buf);
        let verifier = URL_SAFE_NO_PAD.encode(buf);
        let challenge = pkce_s256_challenge(&verifier);
        (verifier, challenge)
    }

    pub async fn is_signed_in(&self) -> bool {
        if crate::sync::pretend_drive().is_some() { return true; }
        let st = self.state.lock().await;
        !st.refresh_token.is_empty() || !st.access_token.is_empty()
    }

    pub async fn get_civitai_token(&self) -> String {
        self.state.lock().await.civitai_token.clone()
    }

    pub async fn get_search_api_key(&self) -> String {
        self.state.lock().await.search_api_key.clone()
    }

    pub async fn set_search_api_key(&self, key: String) {
        let mut st = self.state.lock().await;
        st.search_api_key = key.trim().to_string();
        self.persist_sync(&st);
    }

    pub async fn set_civitai_token(&self, token: String) {
        let mut st = self.state.lock().await;
        st.civitai_token = token.trim().to_string();
        self.persist_sync(&st);
    }

    /// Token saved in the app; on desktop falls back to the one saved by `hf auth login`.
    pub async fn get_hf_token(&self) -> String {
        let own = self.state.lock().await.hf_token.clone();
        if !own.is_empty() {
            return own;
        }
        #[cfg(not(target_os = "android"))]
        if let Some(home) = std::env::var_os("HOME") {
            let p = std::path::Path::new(&home).join(".cache/huggingface/token");
            if let Ok(t) = std::fs::read_to_string(p) {
                return t.trim().to_string();
            }
        }
        String::new()
    }

    pub async fn set_hf_token(&self, token: String) {
        let mut st = self.state.lock().await;
        st.hf_token = token.trim().to_string();
        self.persist_sync(&st);
    }

    pub async fn sign_out(&self) {
        crate::sync::home::forget(); // the next account has a Drive of its own
        let mut st = self.state.lock().await;
        st.access_token.clear();
        st.refresh_token.clear();
        st.expires_at_ms = 0;
        st.pending_code_verifier.clear();
        self.persist_sync(&st);
    }

    /// Generates the exact Google OAuth2 + PKCE S256 authorization URL used by google-colab-cli.
    pub async fn build_auth_url(&self) -> String {
        let (verifier, challenge) = Self::generate_pkce_pair();
        let mut state_buf = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut state_buf);
        let state_str = URL_SAFE_NO_PAD.encode(state_buf);

        {
            let mut st = self.state.lock().await;
            st.pending_code_verifier = verifier;
            self.persist_sync(&st);
        }

        let mut url = Url::parse(AUTH_URI).expect("valid auth uri");
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", CLIENT_ID)
            .append_pair("redirect_uri", REDIRECT_URI)
            .append_pair("scope", SCOPES)
            .append_pair("state", &state_str)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent")
            .append_pair("token_usage", "remote");
        url.to_string()
    }

    pub async fn exchange_auth_code(&self, raw_code: &str) -> Result<(), String> {
        let code_owned = extract_auth_code(raw_code);
        let code = code_owned.as_str();
        if code.is_empty() {
            return Err("Codice vuoto.".into());
        }
        let verifier = {
            let st = self.state.lock().await;
            st.pending_code_verifier.clone()
        };

        let mut params = vec![
            ("code", code.to_string()),
            ("client_id", CLIENT_ID.to_string()),
            ("client_secret", CLIENT_SECRET.to_string()),
            ("redirect_uri", REDIRECT_URI.to_string()),
            ("grant_type", "authorization_code".to_string()),
        ];
        if !verifier.is_empty() {
            params.push(("code_verifier", verifier));
        }

        let resp = self
            .http
            .post(TOKEN_URI)
            .form(&params)
            .send()
            .await
            .map_err(|e| format!("Errore rete OAuth: {e}"))?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("OAuth HTTP {}: {}", status.as_u16(), body.chars().take(240).collect::<String>()));
        }

        let json: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("JSON OAuth non valido: {e}"))?;
        let access = json
            .get("access_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if access.is_empty() {
            return Err("Risposta OAuth senza access_token.".into());
        }
        let refresh = json
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let expires_in = json
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3500);
        let now_ms = chrono::Utc::now().timestamp_millis();

        let mut st = self.state.lock().await;
        st.access_token = access;
        if !refresh.is_empty() {
            st.refresh_token = refresh;
        }
        st.expires_at_ms = now_ms + expires_in * 1000;
        st.pending_code_verifier.clear();
        self.persist_sync(&st);
        Ok(())
    }

    pub async fn get_valid_access_token(&self) -> Result<String, String> {
        self.get_access_token_inner(false).await
    }

    pub async fn force_refresh_access_token(&self) -> Result<String, String> {
        self.get_access_token_inner(true).await
    }

    async fn get_access_token_inner(&self, force_refresh: bool) -> Result<String, String> {
        if crate::sync::pretend_drive().is_some() { return Ok("test".into()); }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (access, refresh, expires_at) = {
            let st = self.state.lock().await;
            (
                st.access_token.clone(),
                st.refresh_token.clone(),
                st.expires_at_ms,
            )
        };

        if !force_refresh && !access.is_empty() && now_ms < expires_at - 120_000 {
            return Ok(access);
        }
        if refresh.is_empty() {
            if !force_refresh && !access.is_empty() {
                return Ok(access);
            }
            return Err("Login Google richiesto.".into());
        }

        let params = [
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("refresh_token", refresh.as_str()),
            ("grant_type", "refresh_token"),
        ];
        let resp = self
            .http
            .post(TOKEN_URI)
            .form(&params)
            .send()
            .await
            .map_err(|e| format!("Errore rete refresh token: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("Refresh OAuth fallito HTTP {}", resp.status().as_u16()));
        }
        let body = resp.text().await.unwrap_or_default();
        let json: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("JSON refresh non valido: {e}"))?;
        let new_access = json
            .get("access_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if new_access.is_empty() {
            return Err("Refresh senza access_token.".into());
        }
        let expires_in = json
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3500);

        let mut st = self.state.lock().await;
        st.access_token = new_access.clone();
        st.expires_at_ms = chrono::Utc::now().timestamp_millis() + expires_in * 1000;
        self.persist_sync(&st);
        Ok(new_access)
    }
}

/// Accepts either the bare authorization code or the whole redirect URL pasted from the browser
/// (`...applicationdefaultauthcode.html?code=4/0A...&scope=...`).
pub fn extract_auth_code(raw: &str) -> String {
    let t = raw.trim().trim_matches('"').trim();
    if t.contains("code=") {
        let query = t.split_once('?').map(|(_, q)| q).unwrap_or(t);
        for pair in query.split(['&', '#']) {
            if let Some(v) = pair.strip_prefix("code=") {
                return url::form_urlencoded::parse(format!("c={v}").as_bytes())
                    .next()
                    .map(|(_, val)| val.into_owned())
                    .unwrap_or_else(|| v.to_string());
            }
        }
    }
    t.to_string()
}

pub fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}
