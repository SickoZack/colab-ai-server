//! The pages written by the model (```visual blocks, the preview of a web page) run their scripts in a frame that has
//! nothing of the app. They also have an address of their own, `visual:`, because the app's page refuses any script that
//! is not its own (the CSP in tauri.linux.conf.json, tauri.windows.conf.json and tauri.android.conf.json) and a frame
//! filled by the app would inherit that.
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Mutex;
use tauri::http::{header, Request, Response, StatusCode};

const MAX_BYTES: usize = 40 << 20;

/// The last pages shown, with their id.
static PAGES: Mutex<VecDeque<(String, String)>> = Mutex::new(VecDeque::new());

/// Keeps a page and gives its id: the same page has always the same one.
#[tauri::command]
pub fn visual_page(html: String) -> String {
    let id: String = Sha256::digest(html.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    let mut l = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    l.retain(|p| p.0 != id);
    l.push_back((id.clone(), html));
    while l.len() > 1 && l.iter().map(|p| p.1.len()).sum::<usize>() > MAX_BYTES {
        l.pop_front();
    }
    id
}

pub fn serve(req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let id = req.uri().path().trim_matches('/');
    let page = PAGES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|p| p.0 == id).map(|p| p.1.clone());
    let (code, body) = page.map(|p| (StatusCode::OK, p)).unwrap_or((StatusCode::NOT_FOUND, String::new()));
    let mut r = Response::new(Cow::from(body.into_bytes()));
    *r.status_mut() = code;
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, header::HeaderValue::from_static("text/html; charset=utf-8"));
    // without the app also if it were opened outside of its frame
    h.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static("sandbox allow-scripts"));
    h.insert(
        header::HeaderName::from_static("permissions-policy"),
        header::HeaderValue::from_static("microphone=(), camera=(), geolocation=(), display-capture=()"),
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(path: &str) -> (u16, String) {
        let r = serve(&Request::builder().uri(format!("visual://localhost/{path}")).body(vec![]).unwrap());
        assert_eq!(r.headers()[header::CONTENT_SECURITY_POLICY], "sandbox allow-scripts");
        (r.status().as_u16(), String::from_utf8(r.into_body().into_owned()).unwrap())
    }

    #[test]
    fn each_page_has_its_address_and_the_oldest_go() {
        let (a, b) = (visual_page("<p>è una</p>".into()), visual_page("<p>due</p>".into()));
        assert_eq!((get(&a), get(&b)), ((200, "<p>è una</p>".into()), (200, "<p>due</p>".into())));
        assert_eq!(visual_page("<p>è una</p>".into()), a, "drawn again, the same address");
        assert_eq!(get("altro").0, 404);
        let big = visual_page("x".repeat(MAX_BYTES));
        assert_eq!((get(&a).0, get(&b).0, get(&big).0), (404, 404, 200));
    }
}
