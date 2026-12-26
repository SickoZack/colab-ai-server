//! How many times a second the window is drawn. On fast screens WebKit stays near 60 by itself: a screen of 144 gets 72. Here
//! it is told to follow the screen, or to go back to its habit. The functions are looked for while the app runs: a WebKit too
//! old for them (before 2.42) keeps its habit, and the app starts all the same.

/// `full` = as fast as the screen. WebKit looks at it when the window opens: said while the page loads it is good at once, later
/// for the next time. False = this system decides by itself, nothing has changed.
#[tauri::command]
pub async fn set_refresh(full: bool, webview: tauri::Webview) -> bool {
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = webview.with_webview(move |pv| {
            use webkit2gtk::{glib::object::ObjectType, WebViewExt};
            let done = pv.inner().settings().is_some_and(|s| linux::near_sixty(s.as_ptr().cast(), !full));
            let _ = tx.send(done);
        });
        sent.is_ok() && rx.await.unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    { let _ = (full, webview); false }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::{c_char, c_int, c_void, CStr};
    type Ptr = *mut c_void;

    fn found(name: &CStr) -> Option<Ptr> {
        // SAFETY: only a name is looked for among the libraries already loaded
        Some(unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) }).filter(|p| !p.is_null())
    }

    /// The habit of WebKit of staying near 60, on or off for the page with these settings.
    pub fn near_sixty(settings: Ptr, on: bool) -> bool {
        let l = [c"webkit_settings_get_all_features", c"webkit_feature_list_get_length", c"webkit_feature_list_get", c"webkit_feature_get_identifier", c"webkit_settings_set_feature_enabled", c"webkit_feature_list_unref"].map(found);
        let [Some(all), Some(length), Some(get), Some(name), Some(set), Some(unref)] = l else { return false };
        // SAFETY: the six functions have these shapes in WebKitGTK since 2.42 (WebKitFeature.h, WebKitSettings.h); this runs on the
        // main thread, with the settings of a page that is there; the list is given back at the end
        unsafe {
            let all: extern "C" fn() -> Ptr = std::mem::transmute(all);
            let length: extern "C" fn(Ptr) -> usize = std::mem::transmute(length);
            let get: extern "C" fn(Ptr, usize) -> Ptr = std::mem::transmute(get);
            let name: extern "C" fn(Ptr) -> *const c_char = std::mem::transmute(name);
            let set: extern "C" fn(Ptr, Ptr, c_int) = std::mem::transmute(set);
            let unref: extern "C" fn(Ptr) = std::mem::transmute(unref);
            let list = all();
            if list.is_null() { return false; }
            let mut done = false;
            for i in 0..length(list) {
                let (f, n) = { let f = get(list, i); (f, if f.is_null() { std::ptr::null() } else { name(f) }) };
                if !n.is_null() && CStr::from_ptr(n).to_bytes().starts_with(b"PreferPageRenderingUpdatesNear60FPS") { set(settings, f, on.into()); done = true; break; }
            }
            unref(list);
            done
        }
    }
}
