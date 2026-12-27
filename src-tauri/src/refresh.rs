//! How many times a second the window is drawn. On Linux two things keep a fast screen near 60, and here both are told the truth.
//! WebKit has the habit of staying near 60 by itself (a screen of 144 gets 72): the functions that change it are looked for while
//! the app runs, a WebKit too old for them (before 2.42) keeps its habit. And GTK 3 learns the rate of the screen from the answers
//! to the frames it sends: when the window is drawn by the GPU it asks for none, and goes by 60 whatever the screen.

/// `full` = as fast as the screen. WebKit looks at it when the window opens: said while the page loads it is good at once, later
/// for the next time. False = this system decides by itself, nothing has changed.
#[tauri::command]
pub async fn set_refresh(full: bool, webview: tauri::Webview) -> bool {
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = webview.with_webview(move |pv| {
            use webkit2gtk::{glib::object::ObjectType, WebViewExt};
            let view = pv.inner();
            linux::follow_screen(&view, full);
            let done = view.settings().is_some_and(|s| linux::near_sixty(s.as_ptr().cast(), !full));
            let _ = tx.send(done);
        });
        sent.is_ok() && rx.await.unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    { let _ = (full, webview); false }
}

#[cfg(target_os = "linux")]
mod linux {
    use gtk::{gdk, glib::{translate::ToGlibPtr, WeakRef}, prelude::*};
    use std::{cell::{Cell, RefCell}, ffi::{c_char, c_int, c_void, CStr}};
    type Ptr = *mut c_void;

    thread_local! {
        static FULL: Cell<bool> = const { Cell::new(false) };
        /// The clocks that are told already: one for each window
        static CLOCKS: RefCell<Vec<WeakRef<gdk::FrameClock>>> = const { RefCell::new(Vec::new()) };
    }

    /// From now on the clock of this window goes at the rate of the screen it is on, or again as GTK wants.
    pub fn follow_screen(view: &webkit2gtk::WebView, full: bool) {
        FULL.set(full);
        match view.frame_clock() { Some(c) => attend(&c, view), None => { view.connect_realize(|v| if let Some(c) = v.frame_clock() { attend(&c, v) }); } }
    }
    fn attend(clock: &gdk::FrameClock, view: &webkit2gtk::WebView) {
        let new = CLOCKS.with_borrow_mut(|l| { l.retain(|c| c.upgrade().is_some()); let new = !l.iter().any(|c| c.upgrade().as_ref() == Some(clock)); if new { l.push(clock.downgrade()); } new });
        if !new { return; }
        let view = view.downgrade();
        clock.connect_after_paint(move |c| {
            if !FULL.get() { return; }
            let rate = view.upgrade().and_then(|v| v.window()).and_then(|w| w.display().monitor_at_window(&w)).map_or(0, |m| m.refresh_rate());
            if let (Some(frame), true) = (c.current_timings(), rate > 0) { tell(&frame, 1_000_000_000 / i64::from(rate)); }
        });
    }
    /// Writes in the frame just drawn how long a frame lasts, in microseconds. GTK has a function to read it and none to write it,
    /// so the place is found and checked with that one: if anything is not as expected, all is left as it was.
    fn tell(frame: &gdk::FrameTimings, every: i64) {
        let start: *mut gdk::ffi::GdkFrameTimings = frame.to_glib_none().0;
        let field = start.cast::<i64>();
        // SAFETY: from GTK 3.8 on this is a block of at least eight numbers of 64 bits, the second and the fourth of which are the
        // ones compared here. It belongs to the clock that is calling, on the main thread. The length of the frame is the eighth, or
        // the seventh before 3.24.2x; only a place that is empty is written, and it is emptied again if it was not the right one
        unsafe {
            if field.add(1).read() != frame.frame_counter() || field.add(3).read() != frame.frame_time() || frame.refresh_interval().is_some() { return; }
            for at in [7, 6] {
                let place = field.add(at);
                if place.read() != 0 { continue; }
                place.write(every);
                if frame.refresh_interval().is_some_and(|n| n.get() == every as u64) { return; }
                place.write(0);
            }
        }
    }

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
