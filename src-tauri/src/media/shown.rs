//! The files of the gallery as the page shows them. They have an address of their own, `gallery:`, so a picture is read
//! straight from the disk and a film a piece at a time while it plays. As text inside a message of the page
//! (media_local_read) a picture in 4K was twenty million letters.
//!
//! `<word>/<name>` is the file, `<word>/small/<name>` its small copy. The word is another one at every start, and only the
//! page of the app is told: a page written by a model runs in the same window, and could try the addresses too.
use crate::AppController;
use std::sync::{Arc, OnceLock};
use tauri::http::{header, HeaderValue, Request, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

/// A film is given in pieces of this size at most: who plays it asks for the next one.
const PIECE: u64 = 2 << 20;

fn word() -> &'static str {
    static W: OnceLock<String> = OnceLock::new();
    W.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}

#[tauri::command]
pub fn gallery_word(webview: tauri::Webview) -> Result<String, String> {
    if webview.label() == "main" { Ok(word().into()) } else { Err("Non qui.".into()) }
}

pub fn serve<R: Runtime>(ctx: UriSchemeContext<'_, R>, req: Request<Vec<u8>>, out: UriSchemeResponder) {
    let ctrl = ctx.app_handle().try_state::<Arc<AppController>>().map(|c| Arc::clone(&c));
    let (Some(ctrl), true) = (ctrl, ctx.webview_label() == "main") else { return out.respond(nothing()) };
    tauri::async_runtime::spawn(async move {
        let Some((name, small)) = asked(req.uri().path()) else { return out.respond(nothing()) };
        let Ok(file) = super::file_of(&ctrl, &name, small).await else { return out.respond(nothing()) };
        let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(String::from);
        let kind = if file.extension().is_some_and(|e| e == "jpg") { "image/jpeg" } else { kind_of(&name) };
        let r = tokio::task::spawn_blocking(move || read(&file, kind, range.as_deref())).await;
        out.respond(r.ok().and_then(Result::ok).unwrap_or_else(nothing));
    });
}

fn nothing() -> Response<Vec<u8>> {
    let mut r = Response::new(vec![]);
    *r.status_mut() = StatusCode::NOT_FOUND;
    r
}

/// The file an address asks for, and whether its small copy is enough.
fn asked(path: &str) -> Option<(String, bool)> {
    let path = decoded(path)?;
    let mut l = path.trim_start_matches('/').split('/');
    if l.next()? != word() { return None; }
    let (a, b) = (l.next()?, l.next());
    if l.next().is_some() { return None; }
    let (name, small) = match b { Some(n) if a == "small" => (n, true), None => (a, false), _ => return None };
    (super::safe_name(name).ok()? == name).then(|| (name.to_string(), small))
}

fn decoded(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn kind_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        _ => "image/png",
    }
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n`, within a file of `len` bytes: the first and the last byte to give.
fn piece(range: &str, len: u64) -> Option<(u64, u64)> {
    let (a, b) = range.strip_prefix("bytes=")?.split(',').next()?.trim().split_once('-')?;
    let (from, to) = match (a.trim(), b.trim()) {
        ("", n) => (len.saturating_sub(n.parse().ok()?), len.checked_sub(1)?),
        (a, "") => (a.parse().ok()?, len.checked_sub(1)?),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.min(len.checked_sub(1)?)),
    };
    (from <= to && from < len).then(|| (from, to.min(from + PIECE - 1)))
}

fn read(file: &std::path::Path, kind: &'static str, range: Option<&str>) -> std::io::Result<Response<Vec<u8>>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(file)?;
    let len = f.metadata()?.len();
    let part = range.map(|r| piece(r, len));
    let mut r = Response::new(vec![]);
    let own = |s: String| HeaderValue::from_str(&s).unwrap_or(HeaderValue::from_static(""));
    match part {
        Some(None) => {
            *r.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            r.headers_mut().insert(header::CONTENT_RANGE, own(format!("bytes */{len}")));
        }
        Some(Some((from, to))) => {
            f.seek(SeekFrom::Start(from))?;
            f.take(to - from + 1).read_to_end(r.body_mut())?;
            *r.status_mut() = StatusCode::PARTIAL_CONTENT;
            r.headers_mut().insert(header::CONTENT_RANGE, own(format!("bytes {from}-{to}/{len}")));
        }
        None => { f.read_to_end(r.body_mut())?; }
    }
    let size = own(r.body().len().to_string());
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(header::CONTENT_LENGTH, size);
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*")); // the page reads it too (a copy, a film)
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store")); // no second copy in the memory of the window
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_who_knows_the_word_gets_a_file_of_the_gallery() {
        let w = word();
        assert_eq!(asked(&format!("/{w}/a b.png")), Some(("a b.png".into(), false)));
        assert_eq!(asked(&format!("/{w}%2Fsmall%2Fgatto%20%C3%A8.mp4")), Some(("gatto è.mp4".into(), true)), "as the page writes it");
        for p in ["/a.png", "/altra/a.png", "/", "", "/small/a.png"] { assert_eq!(asked(p), None, "{p}"); }
        for p in ["../prefs.json", "%2E%2E%2Fprefs.json", "small/../../prefs.json", "small%2F..%2Fx", ".nascosto", "a/b.png", "small/a/b.png", "", "small/", "%zz", "..\\x"] {
            let got = asked(&format!("/{w}/{p}"));
            assert!(got.is_none(), "{p} → {got:?}");
        }
        assert_eq!(asked(&format!("/{w}/small/../a.png")), None);
    }

    #[test]
    fn a_film_is_given_a_piece_at_a_time() {
        let d = std::env::temp_dir().join(format!("daemon-shown-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("x.mp4");
        let data: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&f, &data).unwrap();
        let get = |r: Option<&str>| { let r = read(&f, "video/mp4", r).unwrap(); (r.status().as_u16(), r.headers().get(header::CONTENT_RANGE).map(|v| v.to_str().unwrap().to_string()), r.into_body()) };
        assert_eq!(get(None), (200, None, data.clone()));
        let (code, says, body) = get(Some("bytes=0-"));
        assert_eq!((code, says.as_deref(), body.len() as u64), (206, Some("bytes 0-2097151/5000000"), PIECE));
        assert_eq!(get(Some("bytes=10-19")), (206, Some("bytes 10-19/5000000".into()), data[10..20].to_vec()));
        assert_eq!(get(Some("bytes=-5")), (206, Some("bytes 4999995-4999999/5000000".into()), data[4_999_995..].to_vec()));
        assert_eq!(get(Some("bytes=4999990-9999999")).2, data[4_999_990..].to_vec());
        for bad in ["bytes=5000000-", "bytes=9-3", "pezzi=1-2", "bytes=x-"] { assert_eq!(get(Some(bad)), (416, Some("bytes */5000000".into()), vec![]), "{bad}"); }
        // all the pieces together are the film
        let (mut all, mut at) = (vec![], 0);
        while at < data.len() { let p = get(Some(&format!("bytes={at}-"))).2; at += p.len(); all.extend(p); }
        assert!(all == data);
        std::fs::write(&f, b"").unwrap();
        assert_eq!((get(Some("bytes=0-")).0, get(None).0), (416, 200), "an empty file");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
