//! Colab's public API (colaboratory.googleapis.com, since November 2026), the one Google wants programs to use. A GPU asked
//! for here goes on arriving by itself, as an "operation" that is followed to its end, and a refusal says why. The address
//! used before (`/tun/m/assign`, colab_api.rs) hangs up after 30 seconds, just when a strong GPU arrives, and will be closed.
//!
//! Google counts the requests on a Cloud project of the user where this service is switched on: free, without a card. It is
//! the one the synchronization already uses, when it can be.

use crate::catalog::ColabAssignment;
use crate::colab_api::{shape_label, ColabError, BLOCKED};
use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

pub const SERVICE: &str = "colaboratory.googleapis.com";
/// The project where it is on, once found
const FILE: &str = "colab_project.txt";
/// Colab gives up by itself after half a minute. An operation that never ends is withdrawn after this.
const PATIENCE: Duration = Duration::from_secs(150);

pub struct PublicApi {
    http: Client,
    host: String,
    dir: PathBuf,
    /// Not usable: not tried again before this moment
    closed: std::sync::Mutex<Option<std::time::Instant>>,
}

/// What came of a request for a GPU.
#[derive(Debug)]
pub enum Asked {
    Given(ColabAssignment),
    Refused(ColabError),
    /// This account cannot use the public API now: there is still the address of before
    NotHere,
}

/// What Google answers when it says no: the code of the page, its reason ("SERVICE_DISABLED") and its words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct No {
    pub http: u16,
    pub reason: String,
    pub text: String,
}

fn reason(error: &Value) -> String {
    error["details"].as_array().into_iter().flatten().find_map(|d| d["reason"].as_str()).unwrap_or("").to_string()
}

/// The end of an operation that failed, in the codes the search for a GPU already knows: 503 none free, 412 one is on already.
fn verdict(error: &Value) -> ColabError {
    let words = || error["message"].as_str().unwrap_or("").chars().take(160).collect::<String>();
    let (code, message) = match (reason(error).as_str(), error["code"].as_i64().unwrap_or(0)) {
        ("TOO_MANY_ACTIVE_RUNTIMES", _) => (412, "l'account ha già il massimo di GPU accese".into()),
        ("DENYLISTED", _) => (BLOCKED, "Google ha bloccato l'account per troppe richieste".into()),
        ("QUOTA_EXCEEDED_USAGE_TIME", _) => (402, "le unità di Colab sono finite".into()),
        // not enough machines, no answer in time, the service is down
        (_, 4 | 8 | 9 | 14) => (503, "nessuna GPU di questo tipo libera su Colab in questo momento".into()),
        (_, 3) => (400, format!("Colab non accetta questa richiesta: {}", words())),
        (_, 7) => (403, format!("il tuo piano Colab non la prevede: {}", words())),
        (_, 16) => (401, "Autenticazione Google scaduta: ripeti il Login Google.".into()),
        _ => (0, format!("Colab ha risposto con un errore: {}", words())),
    };
    ColabError { code, message }
}

/// The name of the machine, inside its address: "https://8080-gpu-l4-s-abc-b.asia-south1.prod.r.colab.dev".
fn endpoint_in(url: &str) -> String {
    let host = url.split("//").nth(1).unwrap_or(url).split(['.', '/', ':']).next().unwrap_or("");
    let from = host.split_once('-').filter(|(port, _)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit())).map_or(host, |(_, rest)| rest);
    from.rsplit_once('-').filter(|(_, end)| end.len() == 1).map_or(from, |(name, _)| name).to_string()
}

fn assignment(runtime: &Value) -> Option<ColabAssignment> {
    let (spec, link) = (&runtime["runtimeSpec"], &runtime["connectionInfo"]);
    let url = link["url"].as_str().filter(|u| !u.is_empty())?;
    let gpu = spec["accelerator"].as_str().unwrap_or("GPU");
    Some(ColabAssignment {
        endpoint: link["endpoint"].as_str().filter(|e| !e.is_empty()).map_or_else(|| endpoint_in(url), String::from),
        accelerator: gpu.to_string(),
        shape: shape_label(gpu, Some((spec["shape"] == "SHAPE_HIGHMEM") as i64), false),
        proxy_url: url.to_string(),
        proxy_token: link["token"].as_str().unwrap_or("").to_string(),
    })
}

/// The accelerator of a machine that has none.
pub const NO_GPU: &str = "NONE";

impl PublicApi {
    pub fn new(http: Client, dir: PathBuf) -> Self {
        Self { http, host: format!("https://{SERVICE}"), dir, closed: Default::default() }
    }

    fn project(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join(FILE)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    async fn call(&self, token: &str, project: &str, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value, No> {
        if crate::sync::pretend_drive().is_some() {
            return Err(No { text: "Prova: nessuna richiesta a Colab.".into(), ..Default::default() });
        }
        let mut r = self.http.request(method, format!("{}/{path}", self.host)).query(query).bearer_auth(token).header("x-goog-user-project", project);
        if let Some(b) = body { r = r.json(&b); }
        let r = r.send().await.map_err(|e| No { text: format!("Errore rete Colab: {e}"), ..Default::default() })?;
        let http = r.status();
        let v: Value = r.json().await.unwrap_or_default();
        if http.is_success() { return Ok(v); }
        Err(No { http: http.as_u16(), reason: reason(&v["error"]), text: v["error"]["message"].as_str().unwrap_or("").to_string() })
    }

    /// Does this project count the requests to Colab?
    async fn answers(&self, token: &str, project: &str) -> Result<(), No> {
        self.call(token, project, Method::GET, "v1beta/subscription", &[], None).await.map(|_| ())
    }

    /// Looks for a project where the service is on, and remembers it. `turn_on`: with none, it is switched on in one of the
    /// user's projects. True = the public API can be used.
    pub async fn open(&self, token: &str, turn_on: bool) -> bool {
        if self.project().is_some() { return true; }
        if self.closed.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t > std::time::Instant::now()) { return false; }
        let drive = std::fs::read_to_string(self.dir.join("drive_quota_project.txt")).unwrap_or_default().trim().to_string();
        let mut all: Vec<String> = Some(drive).filter(|p| !p.is_empty()).into_iter().collect();
        if !matches!(self.looked(token, &all).await, Some(true)) {
            for p in crate::sync::list_active_gcp_projects(token).await { if !all.contains(&p) { all.push(p); } }
            if self.looked(token, &all[..all.len().min(8)]).await != Some(true) {
                if !turn_on { return false; }
                for p in all.iter().take(3) {
                    if crate::sync::enable_google_api(token, p, SERVICE).await {
                        // some of Google's servers know it later than others
                        for _ in 0..15 {
                            if self.answers(token, p).await.is_ok() { self.remember(p); return true; }
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                }
                *self.closed.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + Duration::from_secs(1200));
                return false;
            }
        }
        true
    }

    async fn looked(&self, token: &str, projects: &[String]) -> Option<bool> {
        for p in projects {
            if self.answers(token, p).await.is_ok() { self.remember(p); return Some(true); }
        }
        None
    }

    fn remember(&self, project: &str) {
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join(FILE), project);
    }

    /// Is it known to work on this device?
    pub fn is_open(&self) -> bool {
        self.project().is_some()
    }

    /// One GPU, or a machine without one (`NO_GPU`). `gone` ends when nobody wants it any more: the request is withdrawn, and with it the GPU if it was arriving.
    pub async fn ask(&self, token: &str, gpu: &str, high_mem: bool, gone: impl Future<Output = ()>) -> Asked {
        let Some(project) = self.project() else { return Asked::NotHere };
        tokio::pin!(gone);
        let id = format!("r-{}", uuid::Uuid::new_v4());
        let variant = if gpu == NO_GPU { "VARIANT_CPU" } else { "VARIANT_GPU" };
        let spec = json!({ "runtimeSpec": { "variant": variant, "accelerator": gpu, "shape": if high_mem { "SHAPE_HIGHMEM" } else { "SHAPE_STANDARD" } } });
        let once = uuid::Uuid::new_v4().to_string(); // sent again, it is the same request and not another GPU
        let t0 = tokio::time::Instant::now();
        let mut op = None;
        let ids = [("runtimeId", id.as_str()), ("requestId", once.as_str())];
        for _ in 0..3 {
            let sent = self.call(token, &project, Method::POST, "v1beta/runtimes", &ids, Some(spec.clone()));
            let r = tokio::select! { biased; _ = &mut gone => { self.withdraw(token, &project, &id).await; return cancelled(); }, r = sent => r };
            match r {
                Ok(v) => { op = Some(v); break; }
                Err(e) if e.http == 0 || e.http >= 500 => tokio::time::sleep(Duration::from_secs(2)).await,
                Err(e) if e.http == 429 => return Asked::Refused(ColabError { code: 429, message: "troppe richieste a Colab: serve una pausa".into() }),
                Err(e) if e.http == 401 => return Asked::Refused(ColabError { code: 401, message: "Autenticazione Google scaduta: ripeti il Login Google.".into() }),
                Err(e) if matches!(e.http, 403 | 404) => {
                    // switched off meanwhile, or the project is no more: it is looked for again next time
                    let _ = std::fs::remove_file(self.dir.join(FILE));
                    return Asked::NotHere;
                }
                Err(e) => return Asked::Refused(ColabError { code: e.http, message: format!("HTTP {}: {}", e.http, e.text.chars().take(200).collect::<String>()) }),
            }
        }
        let Some(mut op) = op else {
            self.withdraw(token, &project, &id).await;
            return Asked::Refused(ColabError { code: 504, message: "Colab non risponde".into() });
        };
        while op["done"] != true {
            if t0.elapsed() > PATIENCE {
                self.withdraw(token, &project, &id).await;
                return Asked::Refused(ColabError { code: 503, message: "nessuna GPU di questo tipo libera su Colab in questo momento".into() });
            }
            let path = format!("v1/{}:wait", op["name"].as_str().unwrap_or(""));
            let next = self.call(token, &project, Method::GET, &path, &[("timeout", "20s")], None);
            match tokio::select! { biased; _ = &mut gone => { self.withdraw(token, &project, &id).await; return cancelled(); }, r = next => r } {
                Ok(v) => op = v,
                Err(e) if matches!(e.http, 400 | 401 | 403 | 404) => {
                    self.withdraw(token, &project, &id).await;
                    return Asked::Refused(ColabError { code: e.http, message: format!("HTTP {}: {}", e.http, e.text.chars().take(200).collect::<String>()) });
                }
                // the phone changed network: the GPU goes on arriving
                Err(_) => tokio::time::sleep(Duration::from_secs(2)).await,
            }
        }
        if op["error"]["code"].as_i64() == Some(6) {
            // it is there already: the first request had arrived
            op = json!({ "response": self.call(token, &project, Method::GET, &format!("v1beta/runtimes/{id}"), &[], None).await.unwrap_or_default() });
        }
        if op["error"].is_object() { return Asked::Refused(verdict(&op["error"])); }
        match assignment(&op["response"]) {
            Some(a) => Asked::Given(a),
            None => {
                self.withdraw(token, &project, &id).await;
                Asked::Refused(ColabError { code: 0, message: "Colab non ha detto dove si trova la GPU".into() })
            }
        }
    }

    async fn withdraw(&self, token: &str, project: &str, id: &str) {
        for _ in 0..4 {
            if self.call(token, project, Method::DELETE, &format!("v1beta/runtimes/{id}"), &[("allowMissing", "true")], None).await.is_ok() { return; }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    async fn runtimes(&self, token: &str) -> Result<(String, Vec<Value>), No> {
        let project = self.project().ok_or_else(No::default)?;
        let v = self.call(token, &project, Method::GET, "v1beta/runtimes", &[], None).await?;
        Ok((project, v["runtimes"].as_array().cloned().unwrap_or_default()))
    }

    pub async fn list(&self, token: &str) -> Result<Vec<ColabAssignment>, No> {
        Ok(self.runtimes(token).await?.1.iter().filter_map(assignment).collect())
    }

    /// Switches off the machine with this name. True = it is off.
    pub async fn release(&self, token: &str, endpoint: &str) -> bool {
        let Ok((project, all)) = self.runtimes(token).await else { return false };
        let Some(name) = all.iter().find(|r| assignment(r).is_some_and(|a| a.endpoint == endpoint)).and_then(|r| r["name"].as_str()) else { return true };
        self.call(token, &project, Method::DELETE, &format!("v1beta/{name}"), &[("allowMissing", "true")], None).await.is_ok()
    }
}

fn cancelled() -> Asked {
    Asked::Refused(ColabError { code: 499, message: "annullata".into() })
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![("colab_public::answers", |s| {
        endpoint_in(s);
        let v = serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({ "code": 9, "message": s, "details": [{ "reason": s }], "connectionInfo": { "url": s }, "runtimeSpec": { "accelerator": s } }));
        verdict(&v);
        assignment(&v);
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A Colab on this computer: `ends` = what the operation says each time it is asked.
    async fn fake(ends: Vec<Value>) -> (PublicApi, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (host, seen) = (format!("http://{}", l.local_addr().unwrap()), Arc::new(Mutex::new(Vec::<String>::new())));
        let (log, ends) = (Arc::clone(&seen), Arc::new(Mutex::new(ends)));
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let (log, ends) = (Arc::clone(&log), Arc::clone(&ends));
                tokio::spawn(async move {
                    let (mut buf, mut n) = (vec![0u8; 16384], 0);
                    while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") { match s.read(&mut buf[n..]).await { Ok(k) if k > 0 => n += k, _ => return } }
                    let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                    let what = line.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
                    log.lock().unwrap().push(what.split('?').next().unwrap().to_string());
                    let (code, body) = if what.starts_with("POST") { let first = ends.lock().unwrap().remove(0); (first["http"].as_u64().unwrap_or(200), first) }
                        else if what.contains(":wait") { let mut e = ends.lock().unwrap(); (200, if e.len() > 1 { e.remove(0) } else { e[0].clone() }) }
                        else { (200, json!({ "runtimes": [runtime("L4", "gpu-l4-s-a1b2")] })) };
                    let body = body.to_string();
                    let _ = s.write_all(format!("HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
                });
            }
        });
        let dir = std::env::temp_dir().join(format!("daemon-colab-{}", uuid::Uuid::new_v4().simple()));
        let api = PublicApi { host, ..PublicApi::new(Client::new(), dir) };
        api.remember("a-project");
        (api, seen)
    }
    fn runtime(gpu: &str, name: &str) -> Value {
        json!({ "name": "runtimes/r-1", "runtimeSpec": { "variant": "VARIANT_GPU", "accelerator": gpu, "shape": "SHAPE_STANDARD" }, "connectionInfo": { "token": "t", "url": format!("https://8080-{name}-b.asia-south1.prod.r.colab.dev") } })
    }
    fn going() -> Value { json!({ "name": "operations/1" }) }
    fn failed(code: i64, why: &str) -> Value { json!({ "name": "operations/1", "done": true, "error": { "code": code, "message": "m", "details": [{ "@type": "x", "reason": why }] } }) }

    #[tokio::test]
    async fn a_gpu_that_takes_its_time_arrives() {
        let (api, seen) = fake(vec![going(), going(), going(), json!({ "name": "operations/1", "done": true, "response": runtime("L4", "gpu-l4-s-a1b2") })]).await;
        let Asked::Given(a) = api.ask("t", "L4", false, std::future::pending()).await else { panic!("not given") };
        assert_eq!((a.endpoint.as_str(), a.accelerator.as_str(), a.shape.as_str(), a.proxy_token.as_str()), ("gpu-l4-s-a1b2", "L4", "High-RAM", "t"));
        assert!(!seen.lock().unwrap().iter().any(|l| l.starts_with("DELETE")), "it is not switched off");
        // the same name as the one the address of before gives it: it can be found and switched off
        assert_eq!(api.list("t").await.unwrap()[0].endpoint, "gpu-l4-s-a1b2");
        assert!(api.release("t", "gpu-l4-s-a1b2").await && seen.lock().unwrap().last().unwrap() == "DELETE /v1beta/runtimes/r-1");
        assert!(api.release("t", "gpu-another").await, "one that is not there is off");
    }

    #[tokio::test]
    async fn a_refusal_says_why() {
        for (end, code) in [(failed(9, "NO_RUNTIMES"), 503), (failed(9, "TOO_MANY_ACTIVE_RUNTIMES"), 412), (failed(9, "DENYLISTED"), BLOCKED), (failed(9, "QUOTA_EXCEEDED_USAGE_TIME"), 402), (failed(9, "SOMETHING_NEW"), 503), (failed(7, ""), 403), (failed(3, ""), 400)] {
            let (api, _) = fake(vec![going(), end.clone()]).await;
            let Asked::Refused(e) = api.ask("t", "G4", false, std::future::pending()).await else { panic!("{end}") };
            assert_eq!(e.code, code, "{end}");
        }
    }

    #[tokio::test]
    async fn nobody_wants_it_any_more() {
        let (api, seen) = fake(vec![going(), going()]).await;
        let Asked::Refused(e) = api.ask("t", "L4", false, tokio::time::sleep(Duration::from_millis(300))).await else { panic!() };
        assert_eq!(e.code, 499);
        assert!(seen.lock().unwrap().last().unwrap().starts_with("DELETE /v1beta/runtimes/r-"), "withdrawn");
    }

    #[tokio::test]
    async fn without_the_service_there_is_the_address_of_before() {
        let (api, _) = fake(vec![json!({ "http": 403, "error": { "details": [{ "reason": "SERVICE_DISABLED" }] } })]).await;
        assert!(matches!(api.ask("t", "L4", false, std::future::pending()).await, Asked::NotHere) && !api.is_open());
        assert!(matches!(api.ask("t", "L4", false, std::future::pending()).await, Asked::NotHere));
    }

    #[test]
    fn the_name_of_a_machine_is_in_its_address() {
        for (url, name) in [("https://8080-gpu-l4-s-asso1b0-2gs3-b.asia-south1.prod.r.colab.dev", "gpu-l4-s-asso1b0-2gs3"), ("https://8080-gpu-t4-hm-ut-ass1c0-1sxf.us-west1.prod.colab.dev/", "gpu-t4-hm-ut-ass1c0-1sxf"), ("", ""), ("x", "x")] {
            assert_eq!(endpoint_in(url), name, "{url}");
        }
    }
}
