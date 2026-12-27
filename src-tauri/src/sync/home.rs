//! One folder of the user's Drive for everything of the app: "Daemon", and inside it the data (chats, settings, the small files
//! the devices talk through) and the gallery. The versions before left them loose among the things of the user: they are moved
//! in. What is moved keeps its number, so who looks for it by name or by number finds it all the same, an older version on
//! another device too: nothing is copied and nothing is deleted. The folders are known by a mark that only the app sees: the
//! user can call them as they like and put them where they like.

use super::{apply_drive_auth, drive, http};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const FOLDER: &str = "application/vnd.google-apps.folder";
/// Nothing came of it (no network, no space): asked again after this.
const LATER: Duration = Duration::from_secs(60);
/// An app that stays open looks again for what an older version may have left outside.
const AGAIN: Duration = Duration::from_secs(24 * 3600);

/// The folders, by number.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Home { pub id: String, pub data: String, pub gallery: String }

struct Known { home: Option<Home>, missed: Option<Instant>, tidied: Option<Instant> }
static KNOWN: Mutex<Known> = Mutex::new(Known { home: None, missed: None, tidied: None });
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn known_now() -> MutexGuard<'static, Known> { KNOWN.lock().unwrap_or_else(|e| e.into_inner()) }

/// Where the files of the app go, when it is already known.
pub(crate) fn known() -> Option<Home> { known_now().home.clone() }

/// Another account, or a folder that is not there any more: it is looked for again.
pub(crate) fn forget() { *known_now() = Known { home: None, missed: None, tidied: None }; }

/// The folders, found or made the first time they are needed. None = not now: the files go where they can, and are moved in later.
pub(crate) async fn ready(token: &str, qp: Option<&str>, dir: &Path) -> Option<Home> {
    let look = |k: &Known| (k.home.clone(), k.missed.is_some_and(|t| t.elapsed() < LATER), k.tidied.is_some_and(|t| t.elapsed() > AGAIN));
    let (home, missed, old) = look(&known_now());
    if missed { return None; }
    if home.is_some() && !old { return home; }
    let _one = ONE.lock().await;
    let (home, missed, old) = look(&known_now());
    if missed || home.is_some() && !old { return home; }
    let w = Way::of(token, qp, dir);
    let (home, new) = match home { Some(h) => (h, false), None => match w.prepare().await {
        Ok(x) => x,
        Err(_) => { known_now().missed = Some(Instant::now()); return None; }
    } };
    *known_now() = Known { home: Some(home.clone()), missed: None, tidied: Some(Instant::now()) };
    let h = home.clone();
    tauri::async_runtime::spawn(async move {
        let _ = w.tidy(&h).await;
        // two devices that begin together do not see each other at once
        if new { tokio::time::sleep(Duration::from_secs(25)).await; let _ = w.tidy(&h).await; }
    });
    Some(home)
}

/// The same, without waiting: the first time it takes some seconds, and what is written meanwhile is moved in afterwards.
pub(crate) fn soon(token: &str, qp: Option<&str>, dir: &Path) {
    if known().is_some() || ONE.try_lock().is_err() { return; }
    let (token, qp, dir) = (token.to_string(), qp.map(String::from), dir.to_path_buf());
    tauri::async_runtime::spawn(async move { ready(&token, qp.as_deref(), &dir).await; });
}

/// How Drive is asked, and the names of the things: the tests have their own.
pub(crate) struct Way {
    at: String, token: String, qp: Option<String>,
    /// The mark of a folder: "home", "data" or "gallery"
    mark: String,
    /// How long before a thing just made is seen by everybody
    settle: Duration,
    home: String, data: String, gallery: String,
    about: String,
    /// What the versions before left outside
    old_gallery: String, file: String, prefix: String,
}

fn text(f: &Value, k: &str) -> String { f[k].as_str().unwrap_or("").to_string() }
fn parents(f: &Value) -> Vec<&str> { f["parents"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).collect() }

/// The names in the language of the user, for who opens Drive.
fn names(lang: &str) -> (&'static str, &'static str) {
    match lang { "it" => ("Dati", "Galleria"), "es" => ("Datos", "Galería"), "ru" => ("Данные", "Галерея"), "zh" => ("数据", "图库"), "ja" => ("データ", "ギャラリー"), _ => ("Data", "Gallery") }
}

pub(crate) fn language(dir: &Path) -> String {
    let saved = crate::storage::read_list(&dir.join("prefs.json")).iter().find(|p| p["id"] == "lang").and_then(|p| p["lang"].as_str().map(String::from));
    saved.or_else(|| std::env::var("LANG").ok()).unwrap_or_default().chars().take(2).collect()
}

impl Way {
    fn of(token: &str, qp: Option<&str>, dir: &Path) -> Way {
        let lang = language(dir);
        let (data, gallery) = names(&lang);
        let about = if lang == "it" { "Chat, impostazioni e galleria dell'app Daemon. Se la cestini, i tuoi dispositivi perdono la copia che hanno in comune." } else { "Chats, settings and gallery of the Daemon app. If you bin it, your devices lose the copy they share." };
        Way { at: drive(), token: token.into(), qp: qp.map(String::from), mark: "daemon".into(), settle: Duration::from_secs(3), home: "Daemon".into(), data: data.into(), gallery: gallery.into(), about: about.into(), old_gallery: "Daemon - Galleria".into(), file: super::FILE_NAME.into(), prefix: "daemon-".into() }
    }

    /// The things of the app that answer to `q`, the first made first.
    async fn list(&self, q: &str) -> Result<Vec<Value>, String> {
        let (mut out, mut page) = (vec![], String::new());
        for _ in 0..50 {
            let mut ask = vec![("q", format!("({q}) and trashed=false")), ("spaces", "drive".into()), ("fields", "nextPageToken,files(id,name,mimeType,parents,createdTime,appProperties)".into()), ("orderBy", "createdTime".into()), ("pageSize", "100".into())];
            if !page.is_empty() { ask.push(("pageToken", page)); }
            let r = apply_drive_auth(http().get(format!("{}/drive/v3/files", self.at)).query(&ask), &self.token, self.qp.as_deref()).send().await.map_err(|e| e.to_string())?;
            if !r.status().is_success() { return Err(format!("Drive ha risposto {}", r.status())); }
            let v: Value = r.json().await.map_err(|e| e.to_string())?;
            out.extend(v["files"].as_array().cloned().unwrap_or_default());
            page = text(&v, "nextPageToken");
            if page.is_empty() { break; }
        }
        Ok(out)
    }

    async fn make(&self, name: &str, what: &str, parent: Option<&str>) -> Result<String, String> {
        let mut body = json!({ "name": name, "mimeType": FOLDER, "appProperties": { self.mark.clone(): what } });
        match parent { Some(p) => body["parents"] = json!([p]), None => { body["description"] = json!(self.about); body["folderColorRgb"] = json!("#ff7537"); } }
        let r = apply_drive_auth(http().post(format!("{}/drive/v3/files", self.at)).query(&[("fields", "id")]).json(&body), &self.token, self.qp.as_deref()).send().await.map_err(|e| e.to_string())?;
        if !r.status().is_success() { return Err(format!("Cartella su Drive non creata ({})", r.status())); }
        Some(text(&r.json::<Value>().await.map_err(|e| e.to_string())?, "id")).filter(|i| !i.is_empty()).ok_or("Cartella su Drive senza id".into())
    }

    async fn change(&self, id: &str, ask: &[(&str, String)], body: Value) -> bool {
        apply_drive_auth(http().patch(format!("{}/drive/v3/files/{id}", self.at)).query(&[("fields", "id")]).query(ask).json(&body), &self.token, self.qp.as_deref()).send().await.is_ok_and(|r| r.status().is_success())
    }

    /// Into a folder, out of the one where it was. True = it has moved.
    async fn put_in(&self, f: &Value, folder: &str, body: Value) -> bool {
        let (id, from) = (text(f, "id"), parents(f));
        if id.is_empty() || id == folder || from == [folder] { return false; }
        let mut ask = vec![("addParents", folder.to_string())];
        if !from.is_empty() { ask.push(("removeParents", from.join(","))); }
        self.change(&id, &ask, body).await
    }

    fn marked(&self) -> String {
        ["home", "data", "gallery"].map(|w| format!("appProperties has {{ key='{}' and value='{w}' }}", self.mark)).join(" or ")
    }
    fn is(&self, f: &Value, what: &str) -> bool { f["appProperties"][&self.mark] == what }

    /// The folder with this mark: inside `home`, or wherever the user has put it. The first one made, for every device.
    async fn there(&self, what: &str, home: &str) -> Result<Option<String>, String> {
        let l = self.list(&format!("mimeType='{FOLDER}' and appProperties has {{ key='{}' and value='{what}' }}", self.mark)).await?;
        Ok(l.iter().find(|f| parents(f).contains(&home)).or(l.first()).map(|f| text(f, "id")))
    }

    /// Makes a folder that was not there. Another device may be doing the same in this moment: it waits, looks again, and
    /// if the other was first its own goes in the bin, before anybody has put anything in it.
    async fn begin(&self, name: &str, what: &str, home: Option<&str>) -> Result<String, String> {
        let mine = self.make(name, what, home).await?;
        tokio::time::sleep(self.settle).await;
        match self.there(what, home.unwrap_or("")).await? {
            Some(first) if first != mine => { self.change(&mine, &[], json!({ "trashed": true })).await; Ok(first) }
            _ => Ok(mine),
        }
    }

    /// Finds the folders, or makes them. True = the first one was made now.
    async fn prepare(&self) -> Result<(Home, bool), String> {
        let there = self.there("home", "").await?;
        let new = there.is_none();
        let id = match there { Some(i) => i, None => self.begin(&self.home, "home", None).await? };
        let data = match self.there("data", &id).await? { Some(d) => d, None => self.begin(&self.data, "data", Some(&id)).await? };
        let gallery = match self.there("gallery", &id).await? {
            Some(g) => g,
            None => {
                // the one of before becomes the new one, with all that it has inside
                let old = self.list(&format!("mimeType='{FOLDER}' and name='{}'", self.old_gallery)).await?;
                match old.first() {
                    Some(f) if self.put_in(f, &id, json!({ "name": self.gallery, "appProperties": { self.mark.clone(): "gallery" } })).await => text(f, "id"),
                    _ => self.begin(&self.gallery, "gallery", Some(&id)).await?,
                }
            }
        };
        Ok((Home { id, data, gallery }, new))
    }

    /// Is this file of the app, by its name? The permission of the app is shared with other programs of Colab: what it can
    /// see is not all its own.
    fn ours(&self, name: &str) -> bool {
        name == self.file || name.strip_prefix(&self.prefix).is_some_and(|r| r == "bot" || ["bot-", "live-", "do-"].iter().any(|p| r.starts_with(p)))
    }

    /// Moves in what is loose in the first page of the Drive. How many things have moved.
    async fn tidy(&self, h: &Home) -> Result<usize, String> {
        let mut n = 0;
        for f in self.list(&format!("'root' in parents and (name='{}' or name contains '{}')", self.file, self.prefix)).await? {
            if f["mimeType"] != FOLDER && self.ours(&text(&f, "name")) && self.put_in(&f, &h.data, json!({})).await { n += 1; }
        }
        // folders made twice, by two devices that began together, or by an older version that came later
        let twins = self.list(&format!("mimeType='{FOLDER}' and ({} or name='{}')", self.marked(), self.old_gallery)).await?;
        for f in twins.iter().filter(|f| ![&h.id, &h.data, &h.gallery].contains(&&text(f, "id"))) {
            let to = if self.is(f, "data") { &h.data } else if self.is(f, "home") { &h.id } else { &h.gallery };
            for x in self.list(&format!("'{}' in parents", text(f, "id"))).await? {
                if x["appProperties"][&self.mark].is_null() && self.put_in(&x, to, json!({})).await { n += 1; }
            }
            // never in the bin: another device may be writing in it now, and what the user has put there cannot be seen from here
            self.put_in(f, &h.id, json!({})).await;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pretend::{service, Asked, Reply};
    use std::sync::Arc;

    /// What the search of Drive answers: `a and b`, `a or b`, brackets, the few tests the app uses.
    fn is_in(q: &str, f: &Value, all: &[Value]) -> bool {
        fn cut<'a>(q: &'a str, word: &str) -> Vec<&'a str> {
            let (mut deep, mut quoted, mut from, mut out) = (0, false, 0, vec![]);
            let mut i = 0;
            while i < q.len() {
                match q.as_bytes()[i] { b'\'' => quoted = !quoted, b'(' | b'{' if !quoted => deep += 1, b')' | b'}' if !quoted => deep -= 1, _ => {} }
                if deep == 0 && !quoted && q[i..].starts_with(word) { out.push(&q[from..i]); i += word.len(); from = i; continue; }
                i += 1;
            }
            out.push(&q[from..]);
            out
        }
        let q = q.trim();
        for (word, any) in [(" or ", true), (" and ", false)] {
            let l = cut(q, word);
            if l.len() > 1 { return if any { l.iter().any(|x| is_in(x, f, all)) } else { l.iter().all(|x| is_in(x, f, all)) }; }
        }
        if let Some(x) = q.strip_prefix('(').and_then(|x| x.strip_suffix(')')) { return is_in(x, f, all); }
        let w: Vec<&str> = q.split('\'').collect();
        match w[0].trim() {
            "trashed=false" => !gone(f, all),
            "mimeType=" => f["mimeType"] == w[1],
            "name=" => f["name"] == w[1],
            "name contains" => text(f, "name").starts_with(w[1]),
            "" => parents(f).contains(&if w[1] == "root" { "ROOT" } else { w[1] }),
            "appProperties has { key=" => f["appProperties"][w[1]] == w[3],
            x => panic!("Drive does not know: {x} in {q}"),
        }
    }
    fn gone(f: &Value, all: &[Value]) -> bool { f["trashed"] == true || parents(f).iter().any(|p| all.iter().find(|x| x["id"] == *p).is_some_and(|x| gone(x, all))) }

    type Files = Arc<Mutex<Vec<Value>>>;
    async fn pretend(files: &Files) -> crate::pretend::Service {
        let files = files.clone();
        service(move |q: &Asked, _| {
            let mut l = files.lock().unwrap();
            let ask: std::collections::HashMap<String, String> = url::form_urlencoded::parse(q.query.as_bytes()).into_owned().collect();
            let id = q.path.rsplit('/').next().unwrap_or("").to_string();
            match (q.method.as_str(), id.as_str()) {
                ("GET", "files") => {
                    let mut found: Vec<Value> = l.iter().filter(|f| is_in(&ask["q"], f, &l)).cloned().collect();
                    found.sort_by_key(|f| text(f, "createdTime"));
                    // two at a time: the rest is on the next page
                    let from: usize = ask.get("pageToken").and_then(|p| p.parse().ok()).unwrap_or(0);
                    let mut v = json!({ "files": found.iter().skip(from).take(2).collect::<Vec<_>>() });
                    if found.len() > from + 2 { v["nextPageToken"] = json!((from + 2).to_string()); }
                    v.into()
                }
                ("POST", "files") => {
                    let mut f = q.json();
                    f["id"] = json!(format!("new{}", l.len()));
                    f["createdTime"] = json!(chrono::Utc::now().to_rfc3339());
                    if f["parents"].is_null() { f["parents"] = json!(["ROOT"]); }
                    l.push(f.clone());
                    f.into()
                }
                ("PATCH", "stuck") => Reply(503, "application/json", b"{}".to_vec()),
                ("PATCH", _) => {
                    let Some(f) = l.iter_mut().find(|f| f["id"] == id.as_str()) else { return Reply(404, "application/json", b"{}".to_vec()) };
                    let mut p: Vec<String> = parents(f).iter().map(|p| p.to_string()).collect();
                    for x in ask.get("removeParents").into_iter().flat_map(|x| x.split(',')) { p.retain(|p| p != x); }
                    for x in ask.get("addParents").into_iter().flat_map(|x| x.split(',')) { p.push(x.into()); }
                    assert!(p.len() == 1, "one place at a time: {p:?}");
                    f["parents"] = json!(p);
                    for (k, v) in q.json().as_object().into_iter().flatten() { if k == "appProperties" { for (a, b) in v.as_object().unwrap() { f[k][a] = b.clone(); } } else { f[k] = v.clone(); } }
                    f.clone().into()
                }
                x => panic!("nobody asks this: {x:?}"),
            }
        }).await
    }
    fn way(at: &str) -> Way { Way { at: at.into(), data: "Data".into(), gallery: "Gallery".into(), settle: Duration::from_millis(60), ..Way::of("t", None, Path::new("/nowhere")) } }
    fn thing(id: &str, name: &str, folder: bool, parent: &str, made: &str) -> Value { json!({ "id": id, "name": name, "mimeType": if folder { FOLDER } else { "application/json" }, "parents": [parent], "createdTime": made }) }
    /// "Daemon/Data/daemon-bot" for each thing that is not in the bin.
    fn tree(files: &Files) -> Vec<String> {
        let l = files.lock().unwrap();
        let mut out: Vec<String> = l.iter().filter(|f| !gone(f, &l)).map(|f| { let (mut way, mut at) = (text(f, "name"), text(f, "parents")); let mut p = parents(f).first().map(|p| p.to_string()); while let Some(x) = p.as_ref().and_then(|p| l.iter().find(|f| f["id"] == p.as_str())) { way = format!("{}/{way}", text(x, "name")); p = parents(x).first().map(|p| p.to_string()); } at.clear(); way }).collect();
        out.sort();
        out
    }

    #[tokio::test]
    async fn everything_goes_in_one_folder_and_keeps_its_number() {
        let old = "2026-12-01T10:00:00Z";
        let files: Files = Arc::new(Mutex::new(vec![
            thing("chats", "colab-ai-chats.json", false, "ROOT", old), thing("bot", "daemon-bot", false, "ROOT", old), thing("live", "daemon-live-abc", false, "ROOT", old), thing("do", "daemon-do-abc", false, "ROOT", old), thing("bot1", "daemon-bot-xyz", false, "ROOT", old),
            thing("gal", "Daemon - Galleria", true, "ROOT", old), thing("p1", "fox.png", false, "gal", old), thing("p2", "sea.mp4", false, "gal", old),
            // not of the app, or put away by the user: nobody touches them
            thing("nb", "daemon-notebook.ipynb", false, "ROOT", old), thing("mine", "Documents", true, "ROOT", old), thing("kept", "daemon-bot-old", false, "mine", old),
        ]));
        let s = pretend(&files).await;
        let w = way(&s.url);
        let (h, new) = w.prepare().await.unwrap();
        assert!(new && h.gallery == "gal", "the gallery of before is the new one");
        assert_eq!(w.tidy(&h).await.unwrap(), 5);
        assert_eq!(tree(&files), ["Daemon", "Daemon/Data", "Daemon/Data/colab-ai-chats.json", "Daemon/Data/daemon-bot", "Daemon/Data/daemon-bot-xyz", "Daemon/Data/daemon-do-abc", "Daemon/Data/daemon-live-abc", "Daemon/Gallery", "Daemon/Gallery/fox.png", "Daemon/Gallery/sea.mp4", "Documents", "Documents/daemon-bot-old", "daemon-notebook.ipynb"]);
        // the second time there is nothing to do, and nothing is made twice
        let before = files.lock().unwrap().clone();
        assert_eq!((w.prepare().await.unwrap(), w.tidy(&h).await.unwrap()), ((h.clone(), false), 0));
        assert_eq!(*files.lock().unwrap(), before);
        // the user gives the folders other names and another place: they are the same ones
        { let mut l = files.lock().unwrap(); let i = l.iter().position(|f| f["id"] == h.id.as_str()).unwrap(); l[i]["name"] = json!("AI"); l[i]["parents"] = json!(["mine"]); }
        assert_eq!((w.prepare().await.unwrap(), w.tidy(&h).await.unwrap()), ((h, false), 0));
    }

    #[tokio::test]
    async fn two_devices_that_begin_together_end_with_one_folder() {
        let files: Files = Default::default();
        let s = pretend(&files).await;
        let w = way(&s.url);
        let (a, _) = w.prepare().await.unwrap();
        // the other one has not seen it: a folder of its own, with a file in each part
        let b = Home { id: w.make("Daemon", "home", None).await.unwrap(), ..Default::default() };
        let b = Home { data: w.make("Data", "data", Some(&b.id)).await.unwrap(), gallery: w.make("Gallery", "gallery", Some(&b.id)).await.unwrap(), ..b };
        { let mut l = files.lock().unwrap(); l.push(thing("x", "daemon-bot", false, &b.data, "2026-12-01T10:00:00Z")); l.push(thing("y", "fox.png", false, &b.gallery, "2026-12-01T10:00:00Z")); }
        assert_eq!(w.prepare().await.unwrap().0, a, "the first one made is the good one, for everybody");
        assert_eq!(w.tidy(&a).await.unwrap(), 2);
        // the other device may still be writing in its own: nothing of it goes in the bin
        assert_eq!(tree(&files), ["Daemon", "Daemon/Daemon", "Daemon/Data", "Daemon/Data", "Daemon/Data/daemon-bot", "Daemon/Gallery", "Daemon/Gallery", "Daemon/Gallery/fox.png"]);
        files.lock().unwrap().retain(|f| ![&b.id, &b.data, &b.gallery].contains(&&text(f, "id")));
        // a thing that does not want to move (no network for a moment): its folder is not thrown away
        let b = w.make("Data", "data", Some(&a.id)).await.unwrap();
        files.lock().unwrap().push(thing("stuck", "daemon-live-1", false, &b, "2026-12-01T10:00:00Z"));
        w.tidy(&a).await.unwrap();
        assert!(tree(&files).contains(&"Daemon/Data/daemon-live-1".to_string()) && files.lock().unwrap().iter().any(|f| f["id"] == "stuck" && f["parents"] == json!([b])));
        files.lock().unwrap().retain(|f| f["id"] != "stuck" && f["id"] != b.as_str());
        // a folder of before that comes later is put with the rest, not in the bin: the user may have something in it
        files.lock().unwrap().extend([thing("late", "Daemon - Galleria", true, "ROOT", "2026-12-02T10:00:00Z"), thing("z", "sea.mp4", false, "late", "2026-12-02T10:00:00Z")]);
        assert_eq!(w.tidy(&a).await.unwrap(), 1);
        assert_eq!(tree(&files), ["Daemon", "Daemon/Daemon - Galleria", "Daemon/Data", "Daemon/Data/daemon-bot", "Daemon/Gallery", "Daemon/Gallery/fox.png", "Daemon/Gallery/sea.mp4"]);
    }

    #[tokio::test]
    async fn at_the_same_moment_everybody_takes_the_first_one() {
        let files: Files = Default::default();
        let s = pretend(&files).await;
        let l = futures_util::future::join_all((0..4).map(|_| { let w = way(&s.url); async move { w.prepare().await.unwrap().0 } })).await;
        assert!(l.iter().all(|h| *h == l[0]), "{l:?}");
        assert_eq!(tree(&files), ["Daemon", "Daemon/Data", "Daemon/Gallery"]);
    }

    #[tokio::test]
    async fn a_folder_in_the_bin_is_made_again() {
        let files: Files = Default::default();
        let s = pretend(&files).await;
        let w = way(&s.url);
        let (a, _) = w.prepare().await.unwrap();
        w.change(&a.id, &[], json!({ "trashed": true })).await;
        let (b, new) = w.prepare().await.unwrap();
        assert!(new && b.id != a.id && b.data != a.data && b.gallery != a.gallery, "{a:?} {b:?}");
    }

    #[test]
    fn only_the_things_of_the_app_are_touched() {
        let w = way("");
        for (name, ours) in [("colab-ai-chats.json", true), ("daemon-bot", true), ("daemon-live-1", true), ("daemon-do-1", true), ("daemon-bot-1", true), ("daemon-notes.txt", false), ("daemon-", false), ("daemon-bottle", false), ("Colab Notebooks", false), ("chats.json", false)] { assert_eq!(w.ours(name), ours, "{name}"); }
        assert_eq!([names("it").0, names("en").1, names("zz").0], ["Dati", "Gallery", "Data"]);
    }
    /// With the real Drive of who runs it: what the app has there is only looked at; the moving is tried with a folder and two
    /// files that have names and a mark of their own, removed at the end.
    /// `cargo test --lib sync::home::tests::on_the_real_drive -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "network, the Drive of the user"]
    async fn on_the_real_drive() {
        let dir = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/com.colabaiserver.rust");
        let token = crate::auth::ColabAuth::new(dir.clone()).get_valid_access_token().await.unwrap();
        let qp = std::fs::read_to_string(dir.join("drive_quota_project.txt")).unwrap().trim().to_string();
        let w = Way::of(&token, Some(&qp), &dir);
        let l = w.list("mimeType!='x'").await.unwrap();
        let name = |id: &str| l.iter().find(|f| f["id"] == id).map(|f| text(f, "name")).unwrap_or("(fuori)".into());
        let mut seen: std::collections::BTreeMap<String, usize> = Default::default();
        for f in &l { *seen.entry(format!("{}/{}", parents(f).first().map(|p| name(p)).unwrap_or_default(), if w.ours(&text(f, "name")) || f["mimeType"] == FOLDER { text(f, "name") } else { format!("*.{}", text(f, "name").rsplit('.').next().unwrap_or("")) })).or_default() += 1; }
        println!("dell'app: {} cose\n{seen:#?}", l.len());
        println!("in prima pagina, da spostare: {:?}", w.list(&format!("'root' in parents and (name='{}' or name contains '{}')", w.file, w.prefix)).await.unwrap().iter().filter(|f| w.ours(&text(f, "name"))).count());
        // the moving, with things made for it
        let tag = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let w = Way { mark: format!("prova{tag}"), home: format!("Daemon prova {tag}"), old_gallery: format!("Galleria prova {tag}"), file: format!("prova-{tag}.json"), prefix: format!("prova{tag}-"), ..w };
        let file = crate::sync::upload(&token, Some(&qp), None, &w.file, &json!({ "n": 7 })).await.unwrap();
        let live = crate::sync::upload(&token, Some(&qp), None, &format!("{}live-1", w.prefix), &json!({ "n": 8 })).await.unwrap();
        let r = apply_drive_auth(http().post(format!("{}/drive/v3/files", w.at)).query(&[("fields", "id")]).json(&json!({ "name": w.old_gallery, "mimeType": FOLDER })), &token, Some(&qp)).send().await.unwrap();
        let old = text(&r.json::<Value>().await.unwrap(), "id");
        let stamp = |l: &[crate::sync::Found]| l.iter().map(|f| f.changed.clone()).collect::<Vec<_>>();
        tokio::time::sleep(Duration::from_secs(4)).await;
        let before = stamp(&crate::sync::find(&token, Some(&qp), &format!("name='{}'", w.file)).await.unwrap());
        let t = Instant::now();
        let (h, new) = w.prepare().await.unwrap();
        println!("cartelle in {} ms: nuova {new}, galleria di prima {}", t.elapsed().as_millis(), h.gallery == old);
        let n = w.tidy(&h).await.unwrap();
        println!("spostate {n} cose, in tutto {} ms", t.elapsed().as_millis());
        tokio::time::sleep(Duration::from_secs(4)).await;
        let inside = w.list(&format!("'{}' in parents or '{}' in parents", h.id, h.data)).await.unwrap();
        println!("dentro: {:?}", inside.iter().map(|f| (text(f, "name"), text(f, "id") == file || text(f, "id") == live || text(f, "id") == old)).collect::<Vec<_>>());
        println!("letto dopo lo spostamento: {} · stessa data: {}", crate::sync::download(&token, Some(&qp), &file).await.unwrap(), stamp(&crate::sync::find(&token, Some(&qp), &format!("name='{}'", w.file)).await.unwrap()) == before);
        println!("di nuovo: {:?}, da spostare {}", w.prepare().await.unwrap() == (h.clone(), false), w.tidy(&h).await.unwrap());
        // only what was made here
        for id in [&file, &live, &h.data, &h.gallery, &h.id] { println!("tolto {}", crate::sync::remove(&token, Some(&qp), id).await); }
        assert_eq!((n, inside.len()), (2, 4));
    }
}
