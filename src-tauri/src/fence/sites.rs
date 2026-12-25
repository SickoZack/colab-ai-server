//! The sites a command of the agent reaches without asking, and what the user has said yes to in a chat.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

/// Where who writes programs takes packages, code, models and tools.
const KNOWN: &[&str] = &[
    // packages
    "npmjs.org", "npmjs.com", "yarnpkg.com", "jsr.io", "deno.land", "deno.com", "bun.sh", "nodejs.org", "pypi.org", "pythonhosted.org", "python.org", "anaconda.org", "anaconda.com", "astral.sh",
    "crates.io", "rust-lang.org", "rustup.rs", "golang.org", "go.dev", "rubygems.org", "ruby-lang.org", "packagist.org", "getcomposer.org", "nuget.org", "maven.org", "repo.maven.apache.org",
    "gradle.org", "maven.google.com", "dl.google.com", "jitpack.io", "pub.dev", "dart.dev", "flutter.dev", "hex.pm", "hackage.haskell.org", "cran.r-project.org", "julialang.org", "cpan.org", "luarocks.org",
    // code, models, pieces of pages
    "github.com", "githubusercontent.com", "ghcr.io", "gitlab.com", "bitbucket.org", "codeberg.org", "huggingface.co", "hf.co", "pytorch.org",
    "jsdelivr.net", "unpkg.com", "cdnjs.cloudflare.com", "esm.sh", "fonts.googleapis.com", "fonts.gstatic.com",
    // tools that packages download when they are installed
    "playwright.dev", "playwright.azureedge.net", "playwright.download.prss.microsoft.com", "storage.googleapis.com", "electronjs.org", "binaries.prisma.sh", "binaries.sonarsource.com",
];

/// The user wants no questions about sites.
static ALL: AtomicBool = AtomicBool::new(false);
pub fn set_all(on: bool) {
    ALL.store(on, Ordering::Relaxed);
}
pub fn all() -> bool {
    ALL.load(Ordering::Relaxed)
}

/// `host` is `given`, or a part of it ("api.x.y" of "x.y").
pub fn covers(given: &str, host: &str) -> bool {
    given == host || given.contains('.') && host.parse::<std::net::IpAddr>().is_err() && host.strip_suffix(given).is_some_and(|r| r.ends_with('.'))
}

pub fn known(host: &str) -> bool {
    KNOWN.iter().any(|k| covers(k, host))
}

/// A device of the house or of the office, by its address or its name.
pub fn near(host: &str) -> bool {
    let h = if host.contains(':') { format!("[{}]", host.split('%').next().unwrap_or(host)) } else { host.to_string() };
    crate::guard::home_network(&format!("http://{h}/")).is_some()
}

/// What the user has said yes to, for each chat: a site, an address, "localhost:3080", a folder to read.
static GRANTS: LazyLock<Mutex<HashMap<String, HashSet<String>>>> = LazyLock::new(Default::default);

pub fn grant(chat: &str, what: &str) {
    GRANTS.lock().unwrap_or_else(|e| e.into_inner()).entry(chat.to_string()).or_default().insert(what.trim().to_lowercase());
}

pub fn forget(chat: &str, what: &str) {
    if let Some(l) = GRANTS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(chat) { l.remove(&what.trim().to_lowercase()); }
}

pub fn granted(chat: &str, what: &str) -> bool {
    let what = &what.trim().to_lowercase(); // as it was written by `grant`: "Download" is a folder with a capital
    GRANTS.lock().unwrap_or_else(|e| e.into_inner()).get(chat).is_some_and(|l| l.iter().any(|g| covers(g, what)))
}

/// The sites a command names: whole addresses, `git@site:…`, and the bare ones given to who downloads.
pub fn named_in(cmd: &str) -> Vec<String> {
    static URL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r#"(?i)\b[a-z][a-z0-9+.-]*://(?:[^\s/@'"]*@)?(\[[0-9a-f:.]+\]|[^\s/:'"?#\\)>]+)|\b[a-z0-9_-]+@([a-z0-9.-]+\.[a-z]{2,}):"#).unwrap());
    static BARE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^((?:[a-z0-9-]+\.)+[a-z]{2,}|\d{1,3}(?:\.\d{1,3}){3})(?::\d+)?(?:[/?].*)?$").unwrap());
    let mut out: Vec<String> = URL.captures_iter(cmd).filter_map(|c| c.get(1).or(c.get(2))).map(|m| m.as_str().trim_matches(['[', ']']).to_string()).collect();
    for seg in cmd.split([';', '|', '&', '\n']) {
        let mut w = seg.split_whitespace();
        if matches!(w.next().and_then(|p| p.rsplit('/').next()), Some("curl" | "wget" | "xh" | "http" | "https" | "aria2c")) {
            // "x.json" is a file to write
            const FILES: &[&str] = &["json", "html", "htm", "js", "css", "txt", "csv", "xml", "zip", "gz", "tgz", "xz", "bz2", "tar", "py", "md", "pdf", "png", "jpg", "sh", "yaml", "yml", "bin", "iso", "log", "deb"];
            let file = |a: &str| !a.contains(['/', ':']) && a.rsplit('.').next().is_some_and(|e| FILES.contains(&e.to_lowercase().as_str()));
            out.extend(w.map(|a| a.trim_matches(['"', '\''])).filter(|a| !a.starts_with('-') && !file(a)).filter_map(|a| BARE.captures(a)).map(|c| c[1].to_string()));
        }
    }
    let mut out: Vec<String> = out.into_iter().map(|h| h.trim_end_matches('.').to_lowercase()).filter(|h| !h.is_empty() && !h.contains(['$', '{', '*', '%'])).collect();
    out.sort();
    out.dedup();
    out
}

/// The ports of this computer that a text names: "http://localhost:3080/x".
pub fn ports_here(text: &str) -> Vec<u16> {
    static HERE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(?:\blocalhost|\b127\.\d{1,3}\.\d{1,3}\.\d{1,3}|\b0\.0\.0\.0|\[::1?\]):(\d{2,5})\b").unwrap());
    let mut l: Vec<u16> = HERE.captures_iter(text).filter_map(|c| c[1].parse().ok()).collect();
    l.sort();
    l.dedup();
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_and_its_parts() {
        assert!(known("registry.npmjs.org") && known("github.com") && covers("x.y", "a.b.x.y"));
        assert!(!known("npmjs.org.evil.test") && !known("evilgithub.com") && !known("github.io") && !covers("8.8", "8.8.8.8") && !covers("y", "x.y"));
        assert!(near("192.168.1.1") && near("fritz.box") && near("fe80::1") && near("printer") && !near("1.1.1.1") && !near("example.com") && !near("localhost"));
        let c = format!("sites-{}", uuid::Uuid::new_v4());
        assert!(!granted(&c, "api.x.y"));
        grant(&c, "X.y ");
        assert!(granted(&c, "api.x.y") && granted(&c, "x.y") && !granted("another chat", "x.y"));
        grant(&c, "read:/storage/emulated/0/Download");
        assert!(granted(&c, "read:/storage/emulated/0/Download") && !granted(&c, "read:/storage/emulated/0/DCIM"));
    }

    #[test]
    fn what_a_command_names() {
        for (c, want) in [
            ("curl -sSL https://api.weather.test/v1?q=a -o x.json", &["api.weather.test"][..]),
            ("git clone git@github.com:a/b.git && pip install -i https://user:pw@pkg.test:8443/simple x", &["github.com", "pkg.test"]),
            ("wget Example.org/a.zip; curl 192.168.1.1/admin", &["192.168.1.1", "example.org"]),
            ("python3 main.py a.py", &[]), ("cat notes.txt | grep x.y", &[]), ("curl https://$HOST/x", &[]), ("curl 'http://[fe80::1]:80/'", &["fe80::1"]),
        ] {
            assert_eq!(named_in(c), want, "{c}");
        }
        assert_eq!(ports_here("curl http://localhost:3080/a; nc 127.0.0.1:22; x [::1]:8080 http://example.com:9000"), [22, 3080, 8080]);
    }
}
