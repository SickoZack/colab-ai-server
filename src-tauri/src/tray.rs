//! The icon near the clock, and what closing the window does.
//!
//! With the choice on, the X only puts the window away: the app goes on (its bot, its downloads, the chats that are being
//! answered) and the icon is the way back to it, or out of it for good. With the choice off, the X closes everything and there
//! is no icon. It is of this computer only: another one of the same user may want the opposite.
#![cfg_attr(target_os = "android", allow(dead_code))] // a phone has neither the icon nor the X
use crate::AppController;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{atomic::Ordering, Arc};
use tauri::{AppHandle, Emitter, Manager, State};

const FILE: &str = "window.json";

fn read(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}
fn write(dir: &Path, k: &str, v: Value) -> Result<(), String> {
    let mut all = read(dir);
    all[k] = v;
    crate::storage::atomic_write_str(&dir.join(FILE), &all.to_string(), true).map_err(|e| e.to_string())
}

/// Closing the window leaves the app at work. Never chosen: yes where the bot lives, which would stop with it.
pub fn stays(dir: &Path) -> bool {
    !cfg!(target_os = "android") && read(dir)["stays"].as_bool().unwrap_or_else(|| crate::bot::hands::lives_here(dir))
}

/// The words of the icon, in the language of the app.
fn words(dir: &Path) -> (&'static str, &'static str) {
    match crate::sync::home::language(dir).as_str() {
        "it" => ("Apri Prometio", "Esci del tutto"),
        "es" => ("Abrir Prometio", "Salir del todo"),
        "ru" => ("Открыть Prometio", "Выйти полностью"),
        "zh" => ("打开 Prometio", "完全退出"),
        "ja" => ("Prometio を開く", "完全に終了"),
        _ => ("Open Prometio", "Quit completely"),
    }
}
fn told(dir: &Path, icon: bool) -> (&'static str, &'static str) {
    match (crate::sync::home::language(dir).as_str(), icon) {
        ("it", true) => ("Prometio resta attivo", "Lo trovi vicino all'orologio: da lì riapri la finestra o esci del tutto. Si cambia nelle Impostazioni, in Aspetto."),
        ("it", false) => ("Prometio resta attivo", "Apri di nuovo Prometio per rivedere la finestra. Si cambia nelle Impostazioni, in Aspetto."),
        ("es", true) => ("Prometio sigue activo", "Está junto al reloj: desde ahí vuelves a abrir la ventana o sales del todo. Se cambia en Ajustes, en Apariencia."),
        ("es", false) => ("Prometio sigue activo", "Abre Prometio otra vez para volver a ver la ventana. Se cambia en Ajustes, en Apariencia."),
        ("ru", true) => ("Prometio продолжает работать", "Он рядом с часами: оттуда можно открыть окно или выйти. Меняется в настройках, раздел «Внешний вид»."),
        ("ru", false) => ("Prometio продолжает работать", "Откройте Prometio снова, чтобы вернуть окно. Меняется в настройках, раздел «Внешний вид»."),
        ("zh", true) => ("Prometio 仍在运行", "它在时钟旁边：可以从那里重新打开窗口或完全退出。可在设置的“外观”中更改。"),
        ("zh", false) => ("Prometio 仍在运行", "再次打开 Prometio 即可看到窗口。可在设置的“外观”中更改。"),
        ("ja", true) => ("Prometio は動作中です", "時計の横にあります。そこからウィンドウを開くか、完全に終了できます。設定の「外観」で変更できます。"),
        ("ja", false) => ("Prometio は動作中です", "もう一度 Prometio を開くとウィンドウが戻ります。設定の「外観」で変更できます。"),
        (_, true) => ("Prometio is still running", "It is near the clock: open the window again or quit from there. You can change this in Settings, under Appearance."),
        (_, false) => ("Prometio is still running", "Open Prometio again to see its window. You can change this in Settings, under Appearance."),
    }
}

/// The window again, in front of the others.
pub fn show(app: &AppHandle) {
    let Some(w) = app.get_window("main") else { return };
    #[cfg(desktop)]
    {
        let _ = w.show();
        let _ = w.unminimize();
    }
    let _ = w.set_focus();
}

fn gpu_on(ctrl: &AppController) -> bool {
    ctrl.gpu_active_flag.load(Ordering::SeqCst) || ctrl.media_slot().is_some_and(|m| m.gpu_active_flag.load(Ordering::SeqCst))
}

/// "Esci del tutto". A GPU that is on costs credits also without the app: it asks first, as the X does.
fn quit(app: &AppHandle) {
    let asks = app.try_state::<Arc<AppController>>().is_some_and(|c| gpu_on(&c));
    if !asks { return app.exit(0); }
    show(app);
    let _ = app.emit("confirm-close", json!({ "quit": true }));
}

/// The window is put away. The first time it says where the app has gone; without an icon, once every time it is opened.
pub fn put_away(app: &AppHandle, dir: &Path) {
    follow(app, dir);
    if let Some(w) = app.get_window("main") { let _ = w.hide(); }
    let icon = icon::there(app);
    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if TOLD.swap(true, Ordering::SeqCst) || (icon && read(dir)["told"] == true) { return; }
    let (title, body) = told(dir, icon);
    crate::storage::notify_desktop(title, body);
    if icon { let _ = write(dir, "told", json!(true)); }
}

/// The icon is there when the app may go on without its window, and only then.
pub fn follow(app: &AppHandle, dir: &Path) {
    if stays(dir) { icon::put(app, dir) } else { icon::take(app) }
}

async fn view(dir: &Path) -> Value {
    let icon = tokio::task::spawn_blocking(icon::possible).await.unwrap_or(false);
    json!({ "can": !cfg!(target_os = "android"), "stays": stays(dir), "icon": icon, "bot": crate::bot::hands::lives_here(dir) })
}

#[tauri::command]
pub async fn window_close(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    follow(&app, &ctrl.data_dir); // the words of its menu are in the language of now
    Ok(view(&ctrl.data_dir).await)
}

#[tauri::command]
pub async fn window_close_set(stays: bool, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    choose(&app, &ctrl.data_dir, stays)?;
    Ok(view(&ctrl.data_dir).await)
}
pub fn choose(app: &AppHandle, dir: &Path, on: bool) -> Result<(), String> {
    write(dir, "stays", json!(on))?;
    follow(app, dir);
    let _ = app.emit("bot-changed", ()); // the page of the bot says it too
    Ok(())
}

// ------------------------------------------------------------------------------------------------ Linux
/// The panel of the desktop is spoken to on the bus, with the words all of them know (StatusNotifierItem, and dbusmenu for the
/// menu): no library to be installed, and a click opens the window instead of the menu. GNOME needs an extension for it.
#[cfg(target_os = "linux")]
mod icon {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use zbus::blocking::{connection::Builder, fdo::DBusProxy, Connection};
    use zbus::zvariant::{ObjectPath, OwnedValue, Structure, Value as V};

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    static ON: Mutex<Option<Connection>> = Mutex::new(None);
    type Pixels = Vec<(i32, i32, Vec<u8>)>;

    fn pixels() -> Pixels {
        [tauri::include_image!("icons/32x32.png"), tauri::include_image!("icons/64x64.png")].iter()
            .map(|i| (i.width() as i32, i.height() as i32, i.rgba().as_chunks::<4>().0.iter().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect())).collect()
    }

    struct Item { app: AppHandle, token: Mutex<String> }
    impl Item {
        fn open(&self) {
            let token = std::mem::take(&mut *self.token.lock().unwrap_or_else(|e| e.into_inner()));
            let app = self.app.clone();
            let _ = self.app.run_on_main_thread(move || {
                use gtk::prelude::GtkWindowExt;
                // the pass of the panel: without it some desktops leave the window behind the others
                if let Some(w) = app.get_window("main").filter(|_| !token.is_empty()).and_then(|w| w.gtk_window().ok()) { w.set_startup_id(&token); }
                show(&app);
            });
        }
    }
    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl Item {
        #[zbus(property)] fn category(&self) -> &str { "ApplicationStatus" }
        #[zbus(property)] fn id(&self) -> &str { "daemon" }
        #[zbus(property)] fn title(&self) -> &str { "Prometio" }
        #[zbus(property)] fn status(&self) -> &str { "Active" }
        #[zbus(property)] fn window_id(&self) -> i32 { 0 }
        #[zbus(property)] fn icon_name(&self) -> &str { "" }
        #[zbus(property)] fn icon_pixmap(&self) -> Pixels { pixels() }
        #[zbus(property)] fn tool_tip(&self) -> (String, Pixels, String, String) { (String::new(), vec![], "Prometio".into(), String::new()) }
        #[zbus(property)] fn item_is_menu(&self) -> bool { false }
        #[zbus(property)] fn menu(&self) -> ObjectPath<'_> { ObjectPath::from_static_str_unchecked("/MenuBar") }
        fn activate(&self, _x: i32, _y: i32) { self.open(); }
        fn secondary_activate(&self, _x: i32, _y: i32) { self.open(); }
        fn context_menu(&self, _x: i32, _y: i32) {}
        fn scroll(&self, _delta: i32, _orientation: &str) {}
        fn provide_xdg_activation_token(&self, token: String) { *self.token.lock().unwrap_or_else(|e| e.into_inner()) = token; }
    }

    struct Menu { app: AppHandle, dir: PathBuf }
    const OPEN: i32 = 1;
    const QUIT: i32 = 3;
    impl Menu {
        fn props(&self, id: i32) -> HashMap<String, V<'static>> {
            let (open, quit) = words(&self.dir);
            let l: Vec<(&str, V)> = match id { 0 => vec![("children-display", V::from("submenu"))], OPEN => vec![("label", V::from(open))], 2 => vec![("type", V::from("separator"))], QUIT => vec![("label", V::from(quit))], _ => vec![] };
            l.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
        }
        fn press(&self, id: i32) {
            let app = self.app.clone();
            match id { OPEN => { let _ = self.app.run_on_main_thread(move || show(&app)); } QUIT => { let _ = self.app.run_on_main_thread(move || quit(&app)); } _ => {} }
        }
    }
    #[zbus::interface(name = "com.canonical.dbusmenu")]
    impl Menu {
        #[zbus(property)] fn version(&self) -> u32 { 3 }
        #[zbus(property)] fn status(&self) -> &str { "normal" }
        #[zbus(property)] fn text_direction(&self) -> &str { "ltr" }
        #[zbus(property)] fn icon_theme_path(&self) -> Vec<String> { vec![] }
        #[allow(clippy::type_complexity)]
        fn get_layout(&self, parent_id: i32, _depth: i32, _names: Vec<String>) -> (u32, (i32, HashMap<String, V<'static>>, Vec<V<'static>>)) {
            let below = if parent_id == 0 { [OPEN, 2, QUIT].iter().map(|&i| V::from(Structure::from((i, self.props(i), Vec::<V<'static>>::new())))).collect() } else { vec![] };
            (1, (parent_id, self.props(parent_id), below))
        }
        fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, HashMap<String, V<'static>>)> {
            let ids = if ids.is_empty() { vec![0, OPEN, 2, QUIT] } else { ids };
            ids.into_iter().map(|i| (i, self.props(i))).collect()
        }
        fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<OwnedValue> {
            let v = self.props(id).remove(name).ok_or_else(|| zbus::fdo::Error::InvalidArgs(name.into()))?;
            OwnedValue::try_from(v).map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
        }
        fn event(&self, id: i32, event_id: &str, _data: V<'_>, _time: u32) { if event_id == "clicked" { self.press(id); } }
        fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> { for (id, what, ..) in events { if what == "clicked" { self.press(id); } } vec![] }
        fn about_to_show(&self, _id: i32) -> bool { true } // the language may have changed
        fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) { (ids, vec![]) }
    }

    fn register(c: &Connection) -> bool {
        let Some(name) = c.unique_name().map(|n| n.to_string()) else { return false };
        c.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some(WATCHER), "RegisterStatusNotifierItem", &(name,)).is_ok()
    }
    fn begin(app: &AppHandle, dir: &Path) -> zbus::Result<Connection> {
        let c = Builder::session()?
            .serve_at("/StatusNotifierItem", Item { app: app.clone(), token: Mutex::new(String::new()) })?
            .serve_at("/MenuBar", Menu { app: app.clone(), dir: dir.into() })?
            .build()?;
        register(&c);
        // the panel may start after the app, or start again
        let watch = c.clone();
        std::thread::Builder::new().name("icon".into()).spawn(move || {
            let Ok(bus) = DBusProxy::new(&watch) else { return };
            let Ok(changes) = bus.receive_name_owner_changed_with_args(&[(0, WATCHER)]) else { return };
            for ch in changes { if ch.args().is_ok_and(|a| a.new_owner().is_some()) { register(&watch); } }
        }).map_err(|e| zbus::Error::Failure(e.to_string()))?;
        Ok(c)
    }

    pub fn put(app: &AppHandle, dir: &Path) {
        let mut on = ON.lock().unwrap_or_else(|e| e.into_inner());
        if on.is_some() || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() { return; }
        match begin(app, dir) { Ok(c) => *on = Some(c), Err(e) => crate::storage::log_event("WARN", "app", &format!("icona vicino all'orologio: {e}")) }
    }
    pub fn take(_app: &AppHandle) {
        if let Some(c) = ON.lock().unwrap_or_else(|e| e.into_inner()).take() { let _ = c.close(); }
    }
    /// Is there a panel that shows it?
    pub fn possible() -> bool {
        fn look() -> zbus::Result<bool> {
            let c = Connection::session()?;
            let v = c.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some("org.freedesktop.DBus.Properties"), "Get", &(WATCHER, "IsStatusNotifierHostRegistered"))?;
            let v: OwnedValue = v.body().deserialize()?;
            Ok(bool::try_from(v).unwrap_or(false))
        }
        look().unwrap_or(false)
    }
    pub fn there(_: &AppHandle) -> bool { ON.lock().unwrap_or_else(|e| e.into_inner()).is_some() && possible() }
}

// ------------------------------------------------------------------------------------------------ Windows
#[cfg(windows)]
mod icon {
    use super::*;
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    const ID: &str = "daemon";

    fn menu(app: &AppHandle, dir: &Path) -> tauri::Result<Menu<tauri::Wry>> {
        let (open, quit) = words(dir);
        Menu::with_items(app, &[&MenuItem::with_id(app, "open", open, true, None::<&str>)?, &PredefinedMenuItem::separator(app)?, &MenuItem::with_id(app, "quit", quit, true, None::<&str>)?])
    }
    fn begin(app: &AppHandle, dir: &Path) -> tauri::Result<()> {
        TrayIconBuilder::with_id(ID).icon(tauri::include_image!("icons/32x32.png")).tooltip("Prometio").menu(&menu(app, dir)?).show_menu_on_left_click(false)
            .on_menu_event(|app, e| match e.id().as_ref() { "open" => show(app), "quit" => quit(app), _ => {} })
            .on_tray_icon_event(|icon, e| if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { show(icon.app_handle()) })
            .build(app).map(|_| ())
    }
    pub fn put(app: &AppHandle, dir: &Path) {
        // the language may have changed
        if let Some(t) = app.tray_by_id(ID) { if let Ok(m) = menu(app, dir) { let _ = t.set_menu(Some(m)); } return; }
        if let Err(e) = begin(app, dir) { crate::storage::log_event("WARN", "app", &format!("icona vicino all'orologio: {e}")); }
    }
    pub fn take(app: &AppHandle) { let _ = app.remove_tray_by_id(ID); }
    pub fn possible() -> bool { true }
    /// Windows may have refused it: then nobody is sent to look for it
    pub fn there(app: &AppHandle) -> bool { app.tray_by_id(ID).is_some() }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod icon {
    use super::*;
    pub fn put(_: &AppHandle, _: &Path) {}
    pub fn take(_: &AppHandle) {}
    pub fn possible() -> bool { false }
    pub fn there(_: &AppHandle) -> bool { false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_never_chose_keeps_what_there_was_and_a_choice_counts() {
        let dir = std::env::temp_dir().join(format!("daemon-window-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!stays(&dir), "without a bot the X closes the app, as always");
        write(&dir, "stays", json!(true)).unwrap();
        assert!(stays(&dir));
        write(&dir, "told", json!(true)).unwrap();
        assert!(stays(&dir) && read(&dir)["told"] == true, "one thing does not take the other away");
        write(&dir, "stays", json!(false)).unwrap();
        assert!(!stays(&dir));
        std::fs::write(dir.join(FILE), "{ broken").unwrap();
        assert!(!stays(&dir), "a file that cannot be read is as if there were none");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
