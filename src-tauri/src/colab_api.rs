use crate::auth::ColabAuth;
use crate::catalog::{ColabAssignment, HardwareMetrics, UsageInfo, api_key};
use reqwest::Client;
use serde_json::Value;
use std::future::Future;
use std::sync::Arc;
use url::Url;
use uuid::Uuid;

const COLAB_DOMAIN: &str = "https://colab.research.google.com";
const XSSI_PREFIX: &str = ")]}'\n";
/// Colab gives nothing more to this account: too many requests in a row (December 2026). Asking again makes it worse.
pub const BLOCKED: u16 = 423;

#[derive(Debug, Clone)]
pub struct ColabError {
    pub code: u16,
    pub message: String,
}

impl std::fmt::Display for ColabError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

pub fn strip_xssi(raw: &str) -> &str {
    raw.strip_prefix(XSSI_PREFIX).unwrap_or(raw)
}

pub fn uuid_to_web_safe_base64(uuid: Uuid) -> String {
    let transformed = uuid.to_string().replace('-', "_");
    let pad = 44usize.saturating_sub(transformed.len());
    format!("{transformed}{}", ".".repeat(pad))
}

pub fn parse_metrics_json(j: &Value) -> HardwareMetrics {
    let gen_obj = j.get("gen");
    HardwareMetrics {
        vram_used_mb: j.get("vram_used_mb").and_then(|v| v.as_i64()),
        vram_total_mb: j.get("vram_total_mb").and_then(|v| v.as_i64()),
        gpu_util: j.get("gpu_util").and_then(|v| v.as_i64()),
        gpu_temp_c: j.get("gpu_temp_c").and_then(|v| v.as_i64()),
        cpu_pct: j.get("cpu_pct").and_then(|v| v.as_f64()),
        ram_used_gb: j.get("ram_used_gb").and_then(|v| v.as_f64()),
        ram_total_gb: j.get("ram_total_gb").and_then(|v| v.as_f64()),
        disk_used_gb: j.get("disk_used_gb").and_then(|v| v.as_f64()),
        disk_read_mbs: j.get("disk_read_mbs").and_then(|v| v.as_f64()),
        disk_write_mbs: j.get("disk_write_mbs").and_then(|v| v.as_f64()),
        disk_busy_pct: j.get("disk_busy_pct").and_then(|v| v.as_f64()),
        disk_total_gb: j.get("disk_total_gb").and_then(|v| v.as_f64()),
        disk_pct: j.get("disk_pct").and_then(|v| v.as_f64()),
        gen_active: gen_obj
            .and_then(|g| g.get("active"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        gen_pct: gen_obj
            .and_then(|g| g.get("pct"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
        gen_stage: gen_obj
            .and_then(|g| g.get("stage"))
            .and_then(|v| v.as_str())
            .unwrap_or("In attesa")
            .to_string(),
        gen_eta_sec: gen_obj
            .and_then(|g| g.get("eta_s"))
            .and_then(|v| v.as_i64()),
    }
}

/// L4 and G4 only exist in a single shape on Google Colab; passing `shape=hm` causes HTTP 400.
pub fn should_send_high_mem_param(accelerator: &str, high_mem: bool) -> bool {
    if !high_mem {
        return false;
    }
    !matches!(accelerator.to_uppercase().as_str(), "L4" | "G4" | "V5E1" | "V6E1")
}

/// One consistent RAM label for an assignment. L4/G4 VMs only exist with high host RAM (53+ GB)
/// even though Colab reports machineShape=0 for them.
pub fn shape_label(accelerator: &str, machine_shape: Option<i64>, requested_hm: bool) -> String {
    if matches!(accelerator.to_uppercase().as_str(), "L4" | "G4") {
        return "High-RAM".into();
    }
    match machine_shape {
        Some(1) => "High-RAM".into(),
        Some(_) => "Standard".into(),
        None if requested_hm => "High-RAM".into(),
        None => "Standard".into(),
    }
}

pub fn explain_assign_failure(post_json: &Value) -> String {
    if let Some(outcome) = post_json.get("outcome").and_then(|v| v.as_i64()) {
        return match outcome {
            1 => "Quota/crediti Colab insufficienti per questa GPU (outcome=1)".into(),
            2 => "GPU momentaneamente esaurita su Colab (outcome=2)".into(),
            4 => "Limite sessioni attive raggiunto sul tuo account (outcome=4)".into(),
            5 => "Google ha bloccato l'account per troppe richieste (outcome=5)".into(),
            other => format!("GPU non assegnata da Colab (outcome={other})"),
        };
    }
    let preview: String = post_json.to_string().chars().take(180).collect();
    format!("GPU non disponibile al momento ({preview})")
}

pub struct ColabApiClient {
    auth: Arc<ColabAuth>,
    http: Client,
    /// Asked first; the addresses in this file are the ones of before
    public: crate::colab_public::PublicApi,
}

/// What went wrong, in one line: Google answers with a whole web page, which says nothing to the user.
/// The "HTTP code" stays in the text: the search for a GPU looks for it.
fn http_error_text(code: u16, assign: bool, body: &str) -> String {
    match code {
        BLOCKED => return "Google ha bloccato l'account per troppe richieste".into(),
        503 if assign => return "nessuna GPU di questo tipo libera su Colab in questo momento, HTTP 503".into(),
        412 if assign => return "l'account ha già il massimo di GPU accese, HTTP 412".into(),
        _ => {}
    }
    let body = body.trim();
    let detail: String = if body.starts_with('<') { String::new() } else { body.chars().take(200).collect() };
    let reason = reqwest::StatusCode::from_u16(code).ok().and_then(|s| s.canonical_reason()).unwrap_or("");
    format!("HTTP {code} {reason}{}{detail}", if detail.is_empty() { "" } else { ": " }).trim().to_string()
}

impl ColabApiClient {
    pub fn new(auth: Arc<ColabAuth>) -> Self {
        let http = crate::http_client_builder()
            .http1_only()
            .connect_timeout(std::time::Duration::from_secs(25))
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .expect("reqwest client");
        let public = crate::colab_public::PublicApi::new(http.clone(), auth.dir());
        Self { auth, http, public }
    }

    /// Makes Colab's public API ready for this account. `turn_on`: when it is off everywhere, it is switched on in a project of
    /// the user. False = only the address of before can be used.
    pub fn auth(&self) -> &ColabAuth {
        &self.auth
    }

    pub async fn open_public(&self, turn_on: bool) -> bool {
        if crate::sync::pretend_drive().is_some() { return false; }
        match self.auth.get_valid_access_token().await {
            Ok(token) => self.public.open(&token, turn_on).await,
            Err(_) => false,
        }
    }

    pub fn public_ready(&self) -> bool {
        self.public.is_open()
    }

    async fn authorized_request(
        &self,
        url: &str,
        is_post: bool,
        xsrf_token: Option<&str>,
    ) -> Result<String, ColabError> {
        if crate::sync::pretend_drive().is_some() {
            return Err(ColabError { code: 401, message: "Prova: nessuna richiesta a Colab.".into() });
        }
        let mut token = self.auth.get_valid_access_token().await.map_err(|e| ColabError {
            code: 401,
            message: e,
        })?;

        for attempt in 0..2 {
            let mut req = if is_post {
                self.http
                    .post(url)
                    .header(reqwest::header::CONTENT_LENGTH, "0")
                    .body(Vec::<u8>::new())
            } else {
                self.http.get(url)
            };
            req = req
                .header("Authorization", format!("Bearer {token}"))
                .header("Accept", "application/json")
                .header("X-Colab-Client-Agent", "colab-cli");

            if let Some(xsrf) = xsrf_token {
                req = req.header("X-Goog-Colab-Token", xsrf);
            }

            let resp = req.send().await.map_err(|e| ColabError {
                code: if e.is_timeout() { 504 } else { 0 },
                message: format!("Errore rete Colab: {e}"),
            })?;

            let status = resp.status();
            if status.as_u16() == 401 && attempt == 0 {
                if let Ok(fresh) = self.auth.force_refresh_access_token().await {
                    token = fresh;
                    continue;
                }
            }
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                // a blocked account gets the 503 of who finds no GPU, with this written inside
                let blocked = url.contains("/tun/m/assign") && serde_json::from_str::<Value>(strip_xssi(&body)).is_ok_and(|v| v["outcome"] == 5);
                let code = if blocked { BLOCKED } else { status.as_u16() };
                return Err(ColabError { code, message: http_error_text(code, url.contains("/tun/m/assign"), &body) });
            }
            return Ok(strip_xssi(&body).to_string());
        }
        Err(ColabError {
            code: 401,
            message: "Autenticazione Google scaduta: ripeti il Login Google.".into(),
        })
    }

    pub async fn get_usage(&self) -> Result<UsageInfo, ColabError> {
        let url = format!("{COLAB_DOMAIN}/tun/m/ccu-info?authuser=0");
        let body = self.authorized_request(&url, false, None).await?;
        let j: Value = serde_json::from_str(&body).map_err(|e| ColabError {
            code: 0,
            message: format!("JSON ccu-info non valido: {e}"),
        })?;
        let eligible_gpus = j
            .get("eligibleGpus")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let ineligible_gpus = j
            .get("ineligibleGpus")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(UsageInfo {
            balance: j.get("currentBalance").and_then(|v| v.as_f64()),
            rate: j.get("consumptionRateHourly").and_then(|v| v.as_f64()),
            active_assignments: j.get("assignmentsCount").and_then(|v| v.as_i64()),
            eligible_gpus,
            ineligible_gpus,
        })
    }

    /// The GPUs of the account that are on. A machine without a GPU is another matter: a notebook of the user, or the computer
    /// of the bot.
    pub async fn list_assignments(&self) -> Result<Vec<ColabAssignment>, ColabError> {
        let mut l = self.list_machines().await?;
        l.retain(|a| !a.accelerator.eq_ignore_ascii_case(crate::colab_public::NO_GPU));
        Ok(l)
    }

    /// Everything that is on.
    pub async fn list_machines(&self) -> Result<Vec<ColabAssignment>, ColabError> {
        let url = format!("{COLAB_DOMAIN}/tun/m/assignments?authuser=0");
        let body = match self.authorized_request(&url, false, None).await {
            Ok(b) => b,
            // the address of before has been closed
            Err(e) if matches!(e.code, 403 | 404 | 410) && self.public.is_open() => {
                let token = self.auth.get_valid_access_token().await.map_err(|m| ColabError { code: 401, message: m })?;
                return self.public.list(&token).await.map_err(|_| e);
            }
            Err(e) => return Err(e),
        };
        if body.trim().is_empty() {
            return Ok(Vec::new());
        }
        let j: Value = serde_json::from_str(&body).map_err(|e| ColabError {
            code: 0,
            message: format!("JSON assignments non valido: {e}"),
        })?;
        let Some(arr) = j.get("assignments").and_then(|v| v.as_array()) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for item in arr {
            let Some(rpi) = item.get("runtimeProxyInfo") else {
                continue;
            };
            let shape_int = item.get("machineShape").and_then(|v| v.as_i64());
            let acc_str = item.get("accelerator").and_then(|v| v.as_str()).unwrap_or("GPU");
            out.push(ColabAssignment {
                endpoint: item
                    .get("endpoint")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                accelerator: item
                    .get("accelerator")
                    .and_then(|v| v.as_str())
                    .unwrap_or("GPU")
                    .to_string(),
                shape: shape_label(acc_str, Some(shape_int.unwrap_or(0)), false),
                proxy_url: rpi
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                proxy_token: rpi
                    .get("token")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            });
        }
        Ok(out)
    }

    /// Only the first step of an assignment (the GET that returns the XSRF token): nothing is turned on.
    /// Tells whether Colab answers at all for this accelerator, and how fast.
    pub async fn assign_preflight(&self, accelerator: &str, high_mem: bool) -> Result<String, ColabError> {
        let nbh = uuid_to_web_safe_base64(Uuid::new_v4());
        let mut url = Url::parse(&format!("{COLAB_DOMAIN}/tun/m/assign")).unwrap();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("nbh", &nbh).append_pair("variant", "GPU").append_pair("accelerator", accelerator).append_pair("authuser", "0");
            if should_send_high_mem_param(accelerator, high_mem) {
                pairs.append_pair("shape", "hm");
            }
        }
        let body = self.authorized_request(url.as_str(), false, None).await?;
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let mut keys: Vec<String> = v.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
        keys.retain(|k| k != "token");
        Ok(format!("token XSRF: {} · altri campi: {:?}", v.get("token").map(|_| "sì").unwrap_or("no"), keys))
    }

    /// Asks for a GPU. `gone` ends when nobody waits for it any more: a request that can be withdrawn is withdrawn; for the
    /// others the answer still comes, and who called must release the GPU.
    pub async fn assign_gpu(&self, accelerator: &str, high_mem: bool, gone: impl Future<Output = ()>) -> Result<ColabAssignment, ColabError> {
        use crate::colab_public::Asked;
        if self.public.is_open() && crate::sync::pretend_drive().is_none() {
            let token = self.auth.get_valid_access_token().await.map_err(|m| ColabError { code: 401, message: m })?;
            match self.public.ask(&token, accelerator, should_send_high_mem_param(accelerator, high_mem), gone).await {
                Asked::Given(a) => return Ok(a),
                Asked::Refused(e) => return Err(e),
                Asked::NotHere => {}
            }
        }
        self.assign_by_tunnel(accelerator, high_mem).await
    }

    /// A small Linux machine without a GPU (bot/machine.rs).
    pub async fn assign_cpu(&self) -> Result<ColabAssignment, ColabError> {
        use crate::colab_public::{Asked, NO_GPU};
        let no = |code: u16, m: &str| ColabError { code, message: m.into() };
        if crate::sync::pretend_drive().is_some() || !self.open_public(true).await { return Err(no(0, "l'interfaccia di Colab non è disponibile per questo account")); }
        let token = self.auth.get_valid_access_token().await.map_err(|m| ColabError { code: 401, message: m })?;
        match self.public.ask(&token, NO_GPU, false, std::future::pending()).await {
            Asked::Given(a) => Ok(a),
            Asked::Refused(e) => Err(e),
            Asked::NotHere => Err(no(0, "l'interfaccia di Colab non è disponibile per questo account")),
        }
    }

    async fn assign_by_tunnel(&self, accelerator: &str, high_mem: bool) -> Result<ColabAssignment, ColabError> {
        let send_hm = should_send_high_mem_param(accelerator, high_mem);
        let nbh = uuid_to_web_safe_base64(Uuid::new_v4());
        let mut url = Url::parse(&format!("{COLAB_DOMAIN}/tun/m/assign")).unwrap();
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("nbh", &nbh)
                .append_pair("variant", "GPU")
                .append_pair("accelerator", accelerator)
                .append_pair("authuser", "0");
            if send_hm {
                pairs.append_pair("shape", "hm");
            }
        }
        let url_str = url.to_string();
        let shape_label = shape_label(accelerator, None, send_hm);
        let shape_label = shape_label.as_str();

        let get_body = self.authorized_request(&url_str, false, None).await?;
        let get_json: Value = serde_json::from_str(&get_body).map_err(|e| ColabError {
            code: 0,
            message: format!("JSON /assign GET non valido: {e}"),
        })?;

        if let (Some(rpi), Some(endpoint)) = (
            get_json.get("runtimeProxyInfo"),
            get_json.get("endpoint").and_then(|v| v.as_str()),
        ) {
            return Ok(ColabAssignment {
                endpoint: endpoint.to_string(),
                accelerator: get_json
                    .get("accelerator")
                    .and_then(|v| v.as_str())
                    .unwrap_or(accelerator)
                    .to_string(),
                shape: shape_label.into(),
                proxy_url: rpi
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                proxy_token: rpi
                    .get("token")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            });
        }

        let xsrf = get_json
            .get("token")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if xsrf.is_empty() {
            let preview: String = get_body.chars().take(200).collect();
            return Err(ColabError {
                code: 0,
                message: format!("Token XSRF mancante nella risposta /assign: {preview}"),
            });
        }

        let post_res = self.authorized_request(&url_str, true, Some(xsrf)).await;
        let post_body = match post_res {
            Ok(b) => b,
            Err(err) if matches!(err.code, 502..=504) => {
                // Slow VM boot may outlive the POST; reconcile with GET on the same nbh just like colab-cli
                if let Ok(rec_body) = self.authorized_request(&url_str, false, None).await {
                    if let Ok(rec_json) = serde_json::from_str::<Value>(&rec_body) {
                        if let (Some(rpi), Some(endpoint)) = (
                            rec_json.get("runtimeProxyInfo"),
                            rec_json.get("endpoint").and_then(|v| v.as_str()),
                        ) {
                            return Ok(ColabAssignment {
                                endpoint: endpoint.to_string(),
                                accelerator: rec_json
                                    .get("accelerator")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(accelerator)
                                    .to_string(),
                                shape: shape_label.into(),
                                proxy_url: rpi
                                    .get("url")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                proxy_token: rpi
                                    .get("token")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                            });
                        }
                    }
                }
                return Err(err);
            }
            Err(err) => return Err(err),
        };

        let post_json: Value = serde_json::from_str(&post_body).map_err(|e| ColabError {
            code: 0,
            message: format!("JSON /assign POST non valido: {e}"),
        })?;
        let rpi = post_json.get("runtimeProxyInfo").ok_or_else(|| ColabError {
            code: 0,
            message: explain_assign_failure(&post_json),
        })?;
        Ok(ColabAssignment {
            endpoint: post_json
                .get("endpoint")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            accelerator: post_json
                .get("accelerator")
                .and_then(|v| v.as_str())
                .unwrap_or(accelerator)
                .to_string(),
            shape: shape_label.into(),
            proxy_url: rpi
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            proxy_token: rpi
                .get("token")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        })
    }

    pub async fn unassign(&self, endpoint: &str) -> Result<(), ColabError> {
        let url = format!("{COLAB_DOMAIN}/tun/m/unassign/{endpoint}?authuser=0");
        let get_body = match self.authorized_request(&url, false, None).await {
            Ok(b) => b,
            Err(e) if matches!(e.code, 403 | 404 | 410) && self.public.is_open() => {
                let token = self.auth.get_valid_access_token().await.map_err(|m| ColabError { code: 401, message: m })?;
                return if self.public.release(&token, endpoint).await { Ok(()) } else { Err(e) };
            }
            Err(e) => return Err(e),
        };
        let j: Value = serde_json::from_str(&get_body).unwrap_or(Value::Null);
        let xsrf = j.get("token").and_then(|v| v.as_str()).unwrap_or("");
        if !xsrf.is_empty() {
            let _ = self.authorized_request(&url, true, Some(xsrf)).await?;
        }
        Ok(())
    }

    pub async fn probe_tunnel_alive(&self, tunnel_url: &str, is_image: bool) -> bool {
        let base = tunnel_url.trim_end_matches('/');
        let probe = if is_image {
            format!("{base}/")
        } else {
            format!("{base}/health")
        };
        let req = if is_image {
            self.http.head(&probe)
        } else {
            self.http.get(&probe)
        };
        match req
            .header("User-Agent", "Mozilla/5.0")
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
        {
            Ok(resp) => resp.status().as_u16() < 500,
            Err(_) => false,
        }
    }

    pub async fn probe_llm_models(&self, tunnel_url: &str) -> bool {
        let url = format!("{}/v1/models", tunnel_url.trim_end_matches('/'));
        match self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {}", api_key()))
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
        {
            Ok(resp) => resp.status().as_u16() == 200,
            Err(_) => false,
        }
    }

    pub async fn fetch_comfy_metrics(&self, tunnel_url: &str) -> Option<HardwareMetrics> {
        let url = format!("{}/colab-stats", tunnel_url.trim_end_matches('/'));
        let resp = self
            .http
            .get(&url)
            .header("X-Api-Key", api_key())
            .header("User-Agent", "Mozilla/5.0")
            .timeout(std::time::Duration::from_secs(4))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let text = resp.text().await.ok()?;
        let j: Value = serde_json::from_str(&text).ok()?;
        Some(parse_metrics_json(&j))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_one_short_line() {
        let page = "<!DOCTYPE html><html lang=en><title>Error 503</title>";
        assert_eq!(http_error_text(500, false, page), "HTTP 500 Internal Server Error");
        assert!(http_error_text(412, true, page).contains("HTTP 412") && !http_error_text(503, true, page).contains('<'));
        assert_eq!(http_error_text(400, false, "{\"e\":1}"), "HTTP 400 Bad Request: {\"e\":1}");
        assert!(http_error_text(BLOCKED, true, "").contains("bloccato") && explain_assign_failure(&serde_json::json!({ "outcome": 5 })).contains("bloccato"));
    }
}
