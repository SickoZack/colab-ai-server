//! Ads and trackers blocked in the agent's browser: pages load faster and the agent reads less junk.
//! List: StevenBlack/hosts (MIT, github.com/StevenBlack/hosts), downloaded at runtime and refreshed weekly.
//! Linux: a WebKitGTK content filter (compiled once, cached on disk). Android: the browser's WebViewClient
//! refuses requests to these hosts (MainActivity.kt). On/off is a synced preference ("adblock").

use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

static DATA_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
const LIST_URL: &str = "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts";
const PREF_ID: &str = "adblock";

pub fn init(data_dir: &std::path::Path) {
    let _ = DATA_DIR.set(data_dir.to_path_buf());
}

pub fn list_path() -> Option<std::path::PathBuf> {
    DATA_DIR.get().map(|d| d.join("adblock_hosts.txt"))
}

fn prefs_path() -> Option<std::path::PathBuf> {
    DATA_DIR.get().map(|d| d.join("prefs.json"))
}

fn read_prefs() -> Vec<Value> {
    prefs_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// On unless the user turned it off.
pub fn enabled() -> bool {
    read_prefs().iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(PREF_ID)).and_then(|e| e.get("enabled").and_then(|v| v.as_bool())).unwrap_or(true)
}

/// "0.0.0.0 ads.example.com # comment" → "ads.example.com" (localhost entries and junk skipped).
pub fn parse_hosts(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let l = l.split('#').next().unwrap_or("").trim();
            let mut it = l.split_whitespace();
            let ip = it.next()?;
            let host = it.next()?.to_ascii_lowercase();
            ((ip == "0.0.0.0" || ip == "127.0.0.1") && host.contains('.') && !matches!(host.as_str(), "0.0.0.0" | "localhost" | "localhost.localdomain" | "local" | "broadcasthost")
                && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_'))
            .then_some(host)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The saved list (one host per line).
pub fn domains() -> Vec<String> {
    list_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| t.lines().map(String::from).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

/// Downloads the list when missing or older than a week. Errors are kept quiet: the old list stays.
pub async fn refresh_if_old() {
    let Some(path) = list_path() else { return };
    let fresh = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|e| e < Duration::from_secs(7 * 86400)).unwrap_or(false);
    if fresh {
        return;
    }
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let Some(http) = CLIENT.get_or_init(|| crate::http_client_builder().timeout(Duration::from_secs(60)).build().ok()) else { return };
    let Ok(resp) = http.get(LIST_URL).send().await else { return };
    if !resp.status().is_success() {
        return;
    }
    let Ok(text) = resp.text().await else { return };
    let hosts = parse_hosts(&text);
    if hosts.len() > 1000 {
        let _ = crate::storage::atomic_write_str(&path, &hosts.join("\n"), false);
    }
}

/// true when `host` or one of its parent domains is in the (sorted) list.
pub fn is_blocked(sorted: &[String], host: &str) -> bool {
    let mut h = host.trim_end_matches('.').to_ascii_lowercase();
    loop {
        if sorted.binary_search(&h).is_ok() {
            return true;
        }
        match h.find('.') {
            Some(i) if h[i + 1..].contains('.') => h = h[i + 1..].to_string(),
            _ => return false,
        }
    }
}

/// WebKit content-blocker rules (Safari format): block every load from these hosts and their subdomains.
pub fn webkit_rules(hosts: &[String]) -> String {
    let rules: Vec<Value> = hosts
        .iter()
        .map(|h| json!({ "trigger": { "url-filter": format!("^[a-z]+://([^/]*\\.)?{}[:/]", regex_escape(h)) }, "action": { "type": "block" } }))
        .collect();
    Value::Array(rules).to_string()
}

fn regex_escape(s: &str) -> String {
    s.chars().flat_map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { vec![c] } else { vec!['\\', c] }).collect()
}

#[tauri::command]
pub async fn adblock_state() -> Result<Value, String> {
    let path = list_path().map(|p| p.display().to_string()).unwrap_or_default();
    Ok(json!({ "enabled": enabled(), "count": domains().len(), "path": path }))
}

#[tauri::command]
pub async fn adblock_set(enabled: bool) -> Result<Value, String> {
    crate::providers::put_pref(json!({ "id": PREF_ID, "enabled": enabled }))?;
    adblock_state().await
}

/// Windows: every request of the agent browser is checked against the list (same hosts as on Linux).
#[cfg(windows)]
pub fn apply_webview2(pv: &tauri::webview::PlatformWebview) -> windows::core::Result<()> {
    use webview2_com::{take_pwstr, Microsoft::Web::WebView2::Win32::*, WebResourceRequestedEventHandler};
    use windows::core::{HSTRING, PWSTR};
    let hosts = if enabled() { domains() } else { vec![] };
    if hosts.is_empty() {
        return Ok(());
    }
    let env = pv.environment();
    unsafe {
        let core = pv.controller().CoreWebView2()?;
        core.AddWebResourceRequestedFilter(&HSTRING::from("http*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            args.Request()?.Uri(&mut uri)?;
            let host = url::Url::parse(&take_pwstr(uri)).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
            if is_blocked(&hosts, &host) {
                let resp = env.CreateWebResourceResponse(None, 403, &HSTRING::from("Blocked"), &HSTRING::new())?;
                args.SetResponse(&resp)?;
            }
            Ok(())
        }));
        let mut token = Default::default();
        core.add_WebResourceRequested(&handler, &mut token)?;
    }
    Ok(())
}

/// Linux: adds the compiled filter to the agent browser's WebKit view (compiled the first time, ~seconds).
#[cfg(target_os = "linux")]
pub fn apply_webkit(view: &webkit2gtk::WebView) {
    use webkit2gtk::glib::translate::ToGlibPtr;
    use webkit2gtk::WebViewExt;
    let Some(ucm) = view.user_content_manager() else { return };
    let ucm_ptr: *mut webkit2gtk::ffi::WebKitUserContentManager = ucm.to_glib_full();
    unsafe { webkit2gtk::ffi::webkit_user_content_manager_remove_all_filters(ucm_ptr) };
    let hosts = domains();
    if !enabled() || hosts.is_empty() {
        unsafe { webkit2gtk::glib::gobject_ffi::g_object_unref(ucm_ptr as *mut _) };
        return;
    }
    let Some(dir) = DATA_DIR.get().map(|d| d.join("adblock_webkit")) else {
        unsafe { webkit2gtk::glib::gobject_ffi::g_object_unref(ucm_ptr as *mut _) };
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    // a new list gets a new identifier (and a new compile); the old compiled one is replaced on disk
    let id = format!("hosts-{}", hosts.len());
    struct Job { ucm: *mut webkit2gtk::ffi::WebKitUserContentManager, hosts: Vec<String>, id: String }
    unsafe extern "C" fn saved(store: *mut webkit2gtk::glib::gobject_ffi::GObject, res: *mut webkit2gtk::gio::ffi::GAsyncResult, data: webkit2gtk::glib::ffi::gpointer) {
        let job: Box<Job> = Box::from_raw(data as *mut Job);
        let mut err = std::ptr::null_mut();
        let f = webkit2gtk::ffi::webkit_user_content_filter_store_save_finish(store as *mut _, res, &mut err);
        if !f.is_null() {
            webkit2gtk::ffi::webkit_user_content_manager_add_filter(job.ucm, f);
            webkit2gtk::ffi::webkit_user_content_filter_unref(f);
        } else if !err.is_null() {
            webkit2gtk::glib::ffi::g_error_free(err);
        }
        webkit2gtk::glib::gobject_ffi::g_object_unref(job.ucm as *mut _);
        webkit2gtk::glib::gobject_ffi::g_object_unref(store as *mut _);
    }
    unsafe extern "C" fn loaded(store: *mut webkit2gtk::glib::gobject_ffi::GObject, res: *mut webkit2gtk::gio::ffi::GAsyncResult, data: webkit2gtk::glib::ffi::gpointer) {
        let job: Box<Job> = Box::from_raw(data as *mut Job);
        let mut err = std::ptr::null_mut();
        let f = webkit2gtk::ffi::webkit_user_content_filter_store_load_finish(store as *mut _, res, &mut err);
        if !f.is_null() {
            webkit2gtk::ffi::webkit_user_content_manager_add_filter(job.ucm, f);
            webkit2gtk::ffi::webkit_user_content_filter_unref(f);
            webkit2gtk::glib::gobject_ffi::g_object_unref(job.ucm as *mut _);
            webkit2gtk::glib::gobject_ffi::g_object_unref(store as *mut _);
            return;
        }
        if !err.is_null() {
            webkit2gtk::glib::ffi::g_error_free(err);
        }
        // not compiled yet: compile it now (the store keeps it for the next starts)
        let rules = webkit_rules(&job.hosts);
        let bytes = webkit2gtk::glib::ffi::g_bytes_new(rules.as_ptr() as *const _, rules.len());
        let cid = std::ffi::CString::new(job.id.clone()).unwrap_or_default();
        let raw = Box::into_raw(job);
        webkit2gtk::ffi::webkit_user_content_filter_store_save(store as *mut _, cid.as_ptr(), bytes, std::ptr::null_mut(), Some(saved), raw as *mut _);
        webkit2gtk::glib::ffi::g_bytes_unref(bytes);
    }
    let cdir = std::ffi::CString::new(dir.display().to_string()).unwrap_or_default();
    let cid = std::ffi::CString::new(id.clone()).unwrap_or_default();
    unsafe {
        let store = webkit2gtk::ffi::webkit_user_content_filter_store_new(cdir.as_ptr());
        let job = Box::into_raw(Box::new(Job { ucm: ucm_ptr, hosts, id }));
        webkit2gtk::ffi::webkit_user_content_filter_store_load(store, cid.as_ptr(), std::ptr::null_mut(), Some(loaded), job as *mut _);
    }
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("adblock::host", |s| { is_blocked(&["ads.com".to_string()], s); regex_escape(s); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hosts_files_are_read_and_matched() {
        let list = parse_hosts("# comment\n127.0.0.1 localhost\n0.0.0.0 0.0.0.0\n0.0.0.0 ads.example.com # x\n0.0.0.0 Tracker.NET\n::1 ip6-localhost\n");
        assert_eq!(list, vec!["ads.example.com", "tracker.net"]);
        assert!(is_blocked(&list, "ads.example.com"));
        assert!(is_blocked(&list, "cdn.tracker.net"));
        assert!(!is_blocked(&list, "example.com"));
        assert!(!is_blocked(&list, "net"));
        assert!(webkit_rules(&list).contains("ads\\\\.example\\\\.com"));
    }
}
