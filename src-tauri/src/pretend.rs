//! Services that do not exist, for the tests: each one listens on a port of its own and answers as its closure says.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Default, Debug)]
pub struct Asked { pub method: String, pub path: String, /** What comes after the "?" */ pub query: String, pub headers: HashMap<String, String>, pub body: Vec<u8> }

impl Asked {
    pub fn json(&self) -> Value { serde_json::from_slice(&self.body).unwrap_or(Value::Null) }
    pub fn head(&self, name: &str) -> &str { self.headers.get(name).map(String::as_str).unwrap_or("") }
    /// "POST /v1/images"
    pub fn line(&self) -> String { format!("{} {}", self.method, self.path) }
}

pub struct Reply(pub u16, pub &'static str, pub Vec<u8>);
impl From<Value> for Reply { fn from(v: Value) -> Self { Reply(200, "application/json", v.to_string().into_bytes()) } }
impl From<(u16, Value)> for Reply { fn from((code, v): (u16, Value)) -> Self { Reply(code, "application/json", v.to_string().into_bytes()) } }

pub struct Service { pub url: String, pub seen: Arc<Mutex<Vec<Asked>>> }

/// `answer` gets the request and the address of the service.
pub async fn service(answer: impl Fn(&Asked, &str) -> Reply + Send + Sync + 'static) -> Service {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (seen, answer, me) = (Arc::new(Mutex::new(vec![])), Arc::new(answer), url.clone());
    let all = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (answer, all, me) = (answer.clone(), all.clone(), me.clone());
            tokio::spawn(async move {
                let mut raw = vec![];
                let mut piece = [0u8; 16384];
                let (head, start) = loop {
                    let n = s.read(&mut piece).await.unwrap_or(0);
                    if n == 0 { return; }
                    raw.extend_from_slice(&piece[..n]);
                    if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") { break (String::from_utf8_lossy(&raw[..i]).to_string(), i + 4); }
                };
                let mut lines = head.lines();
                let mut first = lines.next().unwrap_or("").split(' ');
                let (method, target) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                let headers: HashMap<String, String> = lines.filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.to_lowercase(), v.to_string())).collect();
                let size: usize = headers.get("content-length").and_then(|n| n.parse().ok()).unwrap_or(0);
                while raw.len() < start + size {
                    let n = s.read(&mut piece).await.unwrap_or(0);
                    if n == 0 { break; }
                    raw.extend_from_slice(&piece[..n]);
                }
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let asked = Asked { method, path: path.into(), query: query.into(), headers, body: raw[start..].to_vec() };
                let Reply(code, kind, body) = answer(&asked, &me);
                all.lock().unwrap().push(asked);
                let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await;
                let _ = s.write_all(&body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    Service { url, seen }
}
