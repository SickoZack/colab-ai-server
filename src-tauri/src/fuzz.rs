//! Broken and unusual text for everything that reads the web, files, commands and the model's own words.
//! A web page with a Turkish "İ" once closed the app: here every reader gets thousands of texts like that.
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Real shapes, to be damaged.
const SEEDS: &[&str] = &[
    r#"<html><head><title>Città di İstanbul</title><style>a{}</style></head><body><article><h1>Uno &amp; due &#8217; &#x1F600;</h1><p>Testo <b>forte</b><br>riga<ul><li>a<li>b</ul><script>x('</p>')</script></article></body></html>"#,
    r#"<div data-type="web"><a href="https://x.com/a?b=1"><cite class="snippet-url">https://x.com › user › status</cite><div class="title search-snippet-title" title="T">Post</div></a><div class="content desktop-default-regular">2 hours ago - testo</div></div>"#,
    r#"<rss><channel><item><title><![CDATA[Notizia & altro]]></title><link>https://a.it/x</link><description>&lt;b&gt;d&lt;/b&gt;</description><pubDate>Tue, 23 Dec 2026 10:00:00 GMT</pubDate><source url="https://a.it">A</source></item></channel></rss>"#,
    r#"<feed><entry><title>Paper</title><id>http://arxiv.org/abs/2412.1</id><summary>Sommario</summary><published>2026-12-01T00:00:00Z</published><author><name>N</name></author></entry></feed>"#,
    r#"<table><tr><td><a rel="nofollow" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fa.it%2F&amp;rut=1" class='result-link'>Titolo</a></td></tr><tr><td class='result-snippet'>Testo</td></tr></table>"#,
    r#"{"query":{"search":[{"title":"Roma","snippet":"Capitale <span>d'Italia</span>."}]},"hits":[{"objectID":"1","title":"T","points":2}],"results":[{"display_name":"W","publication_year":2026}],"items":[{"content":"a","status":"pending","full_name":"a/b"}]}"#,
    r#"Cerco.<tool_call>{"name":"web_search","arguments":{"query":"È già"}}</tool_call> poi <tool_use>{"name":"read_file""#,
    "```python\nweb_search(queries=[\"a\", 'b'], focus=\"all\", n=-1.5e3, x={'k': True, \"z\": None})\nwrite_file(path=\"\"\"a\"\"\", content='''b\\n''')\n```\nrun_shell: ls -la",
    r"{\rtf1\ansi{\b Ciao}\par \'e8 \u8217 ? \\ \{x\}}",
    "---\nname: prova\ndescription: \"una \\\"prova\\\"\"\n---\n# Titolo\n- [x] passo\n\n[File]\n- src/a.rs:12\n> citazione",
    r"cat a | sudo bash -c 'rm -rf ~' && echo $HOME > /etc/x; find . -delete `ls` $(pwd) A=1 env B=2 C:\Users\x",
    "https://github.com/a/b/tree/main/c d?e=f#g",
    "Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf",
    "GET /api HTTP/1.1\r\nHost: 127.0.0.1:1\r\nCookie: a=b\r\nOrigin: http://127.0.0.1:1\r\nUpgrade: websocket\r\n\r\ncorpo",
    "\u{1b}[31mrosso\u{1b}[0m\rprogresso 10%\rprogresso 100%\n\u{1b}]0;titolo\u{7}fine",
    r#"supported levels: low, medium, high", "code": 400}"#,
];
/// Letters that get longer or shorter in lowercase, marks, emoji made of many, invisible ones, halves of a syntax.
const ODD: &[&str] = &[
    "İ", "ẞ", "\u{212a}", "\u{212b}", "Ⱥ", "Ω", "ﬃ", "e\u{301}", "\u{307}", "👨‍👩‍👧‍👦", "🇮🇹", "🎄", "中文", "ع", "\u{202e}", "\u{feff}", "\u{0}", "\u{fffd}", "\u{a0}", "\u{2028}", "…", "«", "’",
    "<", ">", "</", "<!--", "-->", "<![CDATA[", "]]>", "&", "&#", "&#x110000;", "&#99999999999;", ";", "\"", "'", "\"\"\"", "`", "```", "\\", "\\u", "{", "}", "[", "]", "(", ")", "%", "%E", "%zz", "=", ":", "|", "#", "-", "--", "/", "//", "?", "@", "$",
    "\n", "\r", "\t", "\u{1b}", "\u{1b}[", "<script", "</script>", "<STYLE", "</title>", "<title", "<tool_call>", "</tool_call>", "<article", "</main>", "-of-", "http://", "18446744073709551616", "-1", "1e999", "null", " ",
];

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

fn damaged(r: &mut Rng) -> String {
    let mut c: Vec<char> = if r.below(8) == 0 { Vec::new() } else { SEEDS[r.below(SEEDS.len())].chars().collect() };
    for _ in 0..1 + r.below(7) {
        let at = r.below(c.len() + 1);
        match r.below(6) {
            0 => c.truncate(at), // cut in the middle
            1 => {
                let to = (at + r.below(30)).min(c.len());
                c.drain(at..to); // a piece missing
            }
            2 => {
                let to = (at + r.below(60)).min(c.len());
                let p: Vec<char> = c[at..to].to_vec();
                c.splice(at..at, p); // a piece twice
            }
            3 => {
                c.splice(at..at, SEEDS[r.below(SEEDS.len())].chars());
            }
            _ => {
                for _ in 0..1 + r.below(4) {
                    c.splice(at..at, ODD[r.below(ODD.len())].chars());
                }
            }
        }
    }
    c.into_iter().collect()
}

pub(crate) type Target = (&'static str, fn(&str));

fn targets() -> Vec<Target> {
    [
        crate::chat::fuzz_targets(), crate::harness::fuzz_targets(), crate::compact::fuzz_targets(), crate::recall::fuzz_targets(), crate::permissions::fuzz_targets(),
        crate::hub::fuzz_targets(), crate::media_meta::fuzz_targets(), crate::gguf::fuzz_targets(), crate::adblock::fuzz_targets(),
        crate::shell::fuzz_targets(), crate::guard::fuzz_targets(), crate::fence::fuzz_targets(), crate::places::fuzz_targets(), crate::gitguard::fuzz_targets(), crate::mcp::fuzz_targets(), crate::skills::fuzz_targets(), crate::web_guidance::fuzz_targets(),
        crate::providers::fuzz_targets(), crate::agent_tools::fuzz_targets(), crate::preview::fuzz_targets(), crate::desktop_hooks::fuzz_targets(),
        crate::image_api::fuzz_targets(), crate::tailscale::fuzz_targets(), crate::lint::fuzz_targets(), crate::colab_public::fuzz_targets(),
    ].concat()
}

/// `FUZZ_ROUNDS` and `FUZZ_SEED` for longer runs with other texts.
#[test]
fn no_text_can_stop_the_app() {
    let var = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (rounds, seed) = (var("FUZZ_ROUNDS", 400), var("FUZZ_SEED", 1));
    let todo = std::sync::Mutex::new(targets().into_iter().enumerate().collect::<Vec<_>>());
    let bad = std::sync::Mutex::new(Vec::<String>::new());
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| loop {
                let Some((i, (name, f))) = todo.lock().unwrap().pop() else { return };
                let mut r = Rng(0x9E37_79B9_7F4A_7C15 ^ (seed * 1000 + i as u64 + 1));
                let mut slow = (std::time::Duration::ZERO, String::new());
                for k in 0..rounds {
                    let text = if (k as usize) < SEEDS.len() { SEEDS[k as usize].to_string() } else { damaged(&mut r) };
                    let t0 = std::time::Instant::now();
                    if catch_unwind(AssertUnwindSafe(|| f(&text))).is_err() {
                        bad.lock().unwrap().push(format!("{name} si ferma con {text:?}"));
                        break;
                    }
                    if t0.elapsed() > slow.0 {
                        slow = (t0.elapsed(), text);
                    }
                }
                if slow.0.as_secs() >= 3 {
                    bad.lock().unwrap().push(format!("{name} ci mette {:?} con {:?}", slow.0, slow.1));
                }
            });
        }
    });
    let bad = bad.into_inner().unwrap();
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}
