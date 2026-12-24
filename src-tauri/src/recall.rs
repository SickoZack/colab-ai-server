//! The original text of a conversation, when a part of it no longer goes to the model (compact.rs, steplog.rs):
//! the pieces that match each new question are added to it, and the model looks up the rest with `chat_history`.
//! A plain word search (BM25): nothing to download, and the same answer every time, so the server's cache stays
//! valid. Idea from lossless-claw (MIT).

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

pub const TOOL: &str = "chat_history";

/// Characters of a piece of text, the unit of the search.
const PIECE: usize = 900;
/// Characters of one page of a message read whole.
const PAGE: usize = 8000;

struct Message {
    /// Its number in the chat, from 1
    n: usize,
    who: &'static str,
    when: String,
    text: String,
}

struct Piece {
    msg: usize,
    at: Range<usize>,
    /// Of the last part of its message: for an answer the final text, not the steps
    last: bool,
    /// (word, times), in order of word
    words: Vec<(u32, u16)>,
    len: usize,
}

struct Hit {
    piece: usize,
    score: f64,
    /// Share of the question found in the piece, 0–1, the rare words weighing more
    cover: f64,
    /// One of the words found is not everywhere in the conversation
    telling: bool,
}

/// Messages of the chat, word for word, ready to be searched.
#[derive(Default)]
pub struct Archive {
    messages: Vec<Message>,
    pieces: Vec<Piece>,
    known: HashMap<String, u32>,
    /// In how many pieces each word is
    spread: Vec<u32>,
    len: usize,
}

/// A question as the search compares it, with how much each word tells in the texts searched (BM25).
struct Ask {
    words: Vec<Word>,
    all: f64,
    /// Words of a piece, on average
    mean: f64,
}
struct Word {
    text: String,
    weight: f64,
    /// Not everywhere in the conversation
    telling: bool,
}

fn ask(question: &str, among: &[&Archive]) -> Ask {
    let n = among.iter().map(|a| a.pieces.len()).sum::<usize>() as f64;
    let len = among.iter().map(|a| a.len).sum::<usize>() as f64;
    let mut seen = HashSet::new();
    let mut all = 0.0;
    let mut list = Vec::new();
    for text in words(question).into_iter().filter(|w| seen.insert(w.clone())) {
        let found = among.iter().filter_map(|a| a.known.get(&text).map(|id| a.spread[*id as usize])).sum::<u32>() as f64;
        let weight = (1.0 + (n - found + 0.5) / (found + 0.5)).ln();
        // a word that was never said counts half: asked in other words, or about something else
        all += if found > 0.0 { weight } else { weight / 2.0 };
        list.push(Word { text, weight, telling: found <= (n * 0.15).max(2.0) });
    }
    Ask { words: list, all: all.max(1e-9), mean: (len / n.max(1.0)).max(1.0) }
}

/// The conversation in two parts: what the model no longer sees, and what it still has in front.
pub struct Originals {
    pub old: Arc<Archive>,
    pub recent: Archive,
}

const STOP: &str = " di da in con su per tra fra il lo la gli le un uno una ed od ma se che chi cui non si no mi ti ci vi li ne sono sei siamo siete era erano ero eri ho hai ha abbiamo avete hanno \
del dello della dei degli delle al allo alla ai agli alle dal dallo dalla dai dagli dalle nel nello nella nei negli nelle sul sullo sulla sui sugli sulle come dove quando quanto quanti quanta quale quali qual quello quella quelli quelle \
questo questa questi queste cosa cose anche ancora gia piu meno molto poco tutto tutti tutta tutte altro altra altri altre mio mia miei tuo tua suo sua nostro nostra loro io tu lui lei noi voi me te poi ora adesso qui qua li cosi \
perche pero quindi allora solo puo puoi posso potresti vorrei voglio vuoi devi deve devo fare fai fa fatto dire detto dimmi dammi sai ricordi ricorda ricordami avevo avevi avevamo aveva stato stata prima dopo sempre mai ok va bene grazie ciao \
the an and or but if of to in on at by for with from is are was were be been it its this that these those you he she we they him her us them my your his our their what which who when where how why do does did done have has had not yes \
can could should would will may might must just also very more most some any all each other than then so as about into over out up down please tell remember said say \
el los las unos unas pero de en por para es son fue se sus cual donde cuando ya mas muy lo que \
и в не на я что он с как это по но мы из за то же от для ";

/// The words of a text as the search compares them: lowercase, without accents and endings ("prezzi" = "prezzo").
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut run: Vec<char> = Vec::new(); // Chinese, Japanese, Korean: no spaces, so pairs of letters
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        let w = std::mem::take(cur);
        let w = w.trim_end_matches('.');
        let n = w.chars().count();
        let digit = w.chars().any(|c| c.is_ascii_digit());
        if n == 0 || n == 1 && !digit || STOP.contains(&format!(" {w} ")) {
            return;
        }
        let mut w = w.to_string();
        if !digit {
            while w.chars().count() > 4 && w.ends_with(['a', 'e', 'i', 'o', 'u', 's']) {
                w.pop();
            }
        }
        out.push(w);
    };
    let pairs = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.len() == 1 {
            out.push(run[0].to_string());
        }
        out.extend(run.windows(2).map(|p| p.iter().collect::<String>()));
        run.clear();
    };
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}') {
            flush(&mut cur, &mut out);
            run.push(c);
            continue;
        }
        pairs(&mut run, &mut out);
        // 3.11.4 and 10:30 are one word
        let inside = matches!(c, '.' | ',' | ':') && cur.chars().last().is_some_and(|p| p.is_ascii_digit()) && it.peek().is_some_and(|n| n.is_ascii_digit());
        if inside {
            cur.push('.');
        } else if c.is_alphanumeric() {
            for l in c.to_lowercase() {
                match l {
                    'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => cur.push('a'),
                    'è' | 'é' | 'ê' | 'ë' => cur.push('e'),
                    'ì' | 'í' | 'î' | 'ï' => cur.push('i'),
                    'ò' | 'ó' | 'ô' | 'õ' | 'ö' => cur.push('o'),
                    'ù' | 'ú' | 'û' | 'ü' => cur.push('u'),
                    'ç' => cur.push('c'),
                    'ñ' => cur.push('n'),
                    l if l.is_alphanumeric() => cur.push(l),
                    _ => {}
                }
            }
        } else {
            flush(&mut cur, &mut out);
        }
    }
    pairs(&mut run, &mut out);
    flush(&mut cur, &mut out);
    out
}

/// Cuts a text into pieces of about `size` bytes, where a line, else a sentence or a word ends.
fn cut(text: &str, size: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let mut to = (from + size).min(text.len());
        while !text.is_char_boundary(to) {
            to += 1;
        }
        if to < text.len() {
            let half = (from..=from + size / 2).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(from);
            let t = &text[half..to];
            let end = t.rfind('\n').map(|i| i + 1).or_else(|| t.rfind(". ").map(|i| i + 2)).or_else(|| t.rfind(' ').map(|i| i + 1));
            to = end.map(|i| half + i).filter(|i| *i > from).unwrap_or(to);
        }
        out.push(from..to);
        from = to;
    }
    out
}

fn short(t: &str, n: usize) -> String {
    let one = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > n { format!("{}…", one.chars().take(n).collect::<String>()) } else { one }
}

/// The number of a message as the model writes it: 12, "12", "#12".
fn number(v: &Value) -> Option<usize> {
    v.as_u64().map(|n| n as usize).or_else(|| v.as_f64().map(|n| n as usize)).or_else(|| v.as_str().and_then(|t| t.trim().trim_start_matches('#').parse().ok()))
}

impl Archive {
    /// A message of the chat, or more of the last one. `parts` = its text in order; for an answer the final text goes last.
    pub fn add(&mut self, n: usize, who: &'static str, when: &str, parts: &[&str]) {
        if parts.iter().all(|p| p.trim().is_empty()) {
            return;
        }
        if !self.messages.last().is_some_and(|m| m.n == n && m.who == who) {
            self.messages.push(Message { n, who, when: when.to_string(), text: String::new() });
        }
        let msg = self.messages.len() - 1;
        let text = &mut self.messages[msg].text;
        for (k, t) in parts.iter().enumerate() {
            let t = t.trim();
            if t.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            let from = text.len();
            text.push_str(t);
            for r in cut(t, PIECE) {
                let mut found: Vec<u32> = words(&t[r.clone()]).into_iter().map(|w| {
                    let next = self.known.len() as u32;
                    *self.known.entry(w).or_insert(next)
                }).collect();
                let len = found.len();
                found.sort_unstable();
                let mut count: Vec<(u32, u16)> = Vec::new();
                for w in found {
                    match count.last_mut() {
                        Some(l) if l.0 == w => l.1 = l.1.saturating_add(1),
                        _ => count.push((w, 1)),
                    }
                }
                count.shrink_to_fit();
                self.spread.resize(self.known.len(), 0);
                for (w, _) in &count {
                    self.spread[*w as usize] += 1;
                }
                self.len += len;
                self.pieces.push(Piece { msg, at: from + r.start..from + r.end, last: k + 1 == parts.len(), words: count, len });
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    fn last_number(&self) -> usize {
        self.messages.last().map(|m| m.n).unwrap_or(0)
    }

    fn text(&self, p: usize) -> &str {
        let p = &self.pieces[p];
        self.messages[p.msg].text[p.at.clone()].trim()
    }

    fn title(&self, m: &Message) -> String {
        format!("#{} · {}{}", m.n, m.who, if m.when.is_empty() { String::new() } else { format!(" · {}", m.when) })
    }

    fn rank(&self, ask: &Ask) -> Vec<Hit> {
        let q: Vec<(u32, &Word)> = ask.words.iter().filter_map(|w| Some((*self.known.get(&w.text)?, w))).collect();
        let mut out: Vec<Hit> = Vec::new();
        for (i, p) in self.pieces.iter().enumerate() {
            let (mut score, mut found, mut telling) = (0.0, 0.0, false);
            for (id, w) in &q {
                let Ok(k) = p.words.binary_search_by_key(id, |x| x.0) else { continue };
                let c = p.words[k].1 as f64;
                score += w.weight * c * 2.2 / (c + 1.2 * (0.4 + 0.6 * p.len as f64 / ask.mean));
                found += w.weight;
                telling |= w.telling;
            }
            if score > 0.0 {
                out.push(Hit { piece: i, score, cover: found / ask.all, telling });
            }
        }
        out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then(a.piece.cmp(&b.piece)));
        out
    }

    /// Of the answer to message `of`, the piece that matches best, else how the final text begins.
    fn answer(&self, of: usize, hits: &[Hit]) -> Option<usize> {
        self.messages.get(of + 1).filter(|m| m.who != "utente" && m.n == self.messages[of].n + 1)?;
        let next = |p: usize| self.pieces[p].msg == of + 1;
        hits.iter().map(|h| h.piece).find(|p| next(*p)).or_else(|| (0..self.pieces.len()).rev().take_while(|p| self.pieces[*p].msg > of).filter(|p| next(*p) && self.pieces[*p].last).last())
    }

    /// What was said before about `question`, to add to it: at most `max` pieces, or "" when nothing really matches. `given` = the pieces already added to a message before this one.
    pub fn hints(&self, question: &str, max: usize, given: &mut HashSet<usize>) -> String {
        let mut hits = self.rank(&ask(question, &[self]));
        hits.retain(|h| h.telling && h.cover >= 0.3 && !given.contains(&h.piece));
        let Some(best) = hits.first().map(|h| h.score) else { return String::new() };
        let mut take: Vec<usize> = Vec::new();
        for h in hits.iter().filter(|h| h.score >= best * 0.55) {
            let of = self.pieces[h.piece].msg;
            // a question asked before: what was answered matters more
            let answer = (self.messages[of].who == "utente").then(|| self.answer(of, &hits)).flatten();
            for p in [Some(h.piece), answer].into_iter().flatten() {
                if take.len() < max && !take.contains(&p) && !given.contains(&p) {
                    take.push(p);
                }
            }
        }
        take.sort_unstable();
        given.extend(&take);
        let t: Vec<String> = take.iter().map(|p| format!("{}\n{}", self.title(&self.messages[self.pieces[*p].msg]), self.text(*p))).collect();
        format!("\n\n[Dal testo originale di prima, aggiunto dall'app perché c'entra con questo messaggio: cose già dette, non richieste nuove]\n{}", t.join("\n---\n"))
    }

}

impl Originals {
    /// The number of the message after the last one.
    pub fn next(&self) -> usize {
        self.old.last_number().max(self.recent.last_number()) + 1
    }

    /// The messages of the two parts in order, the same message once.
    fn messages(&self) -> Vec<(&Archive, &Message, String)> {
        let mut all: Vec<(&Archive, &Message, String)> = Vec::new();
        for a in [&*self.old, &self.recent] {
            for m in &a.messages {
                match all.iter_mut().find(|x| x.1.n == m.n) {
                    Some(x) => x.2 = format!("{}\n\n{}", x.2, m.text),
                    None => all.push((a, m, m.text.clone())),
                }
            }
        }
        all.sort_by_key(|x| x.1.n);
        all
    }

    /// The `chat_history` tool.
    pub fn call(&self, args: &Value) -> String {
        if let Some(n) = number(&args["message"]) {
            return self.read(n, number(&args["page"]).unwrap_or(1).max(1));
        }
        let q = args["query"].as_str().unwrap_or("").trim();
        if q.is_empty() {
            return self.contents();
        }
        let both = [&*self.old, &self.recent];
        let asked = ask(q, &both);
        let mut hits: Vec<(&Archive, Hit)> = both.into_iter().flat_map(|a| a.rank(&asked).into_iter().take(7).map(move |h| (a, h))).collect();
        hits.sort_by(|a, b| b.1.score.partial_cmp(&a.1.score).unwrap_or(std::cmp::Ordering::Equal));
        let Some(best) = hits.first().map(|h| h.1.score) else {
            return format!("Niente nella conversazione su «{}». Prova con altre parole (quelle usate allora), oppure chiama {TOOL} senza argomenti per l'elenco dei messaggi.", short(q, 80));
        };
        let t: Vec<String> = hits.iter().filter(|h| h.1.score >= best * 0.3).take(7).map(|(a, h)| format!("{}\n{}", a.title(&a.messages[a.pieces[h.piece].msg]), a.text(h.piece))).collect();
        format!("Dal testo originale della conversazione, dal punto più vicino a «{}»:\n\n{}\n\nPer leggere un messaggio intero: {TOOL} con `message` = il suo numero.", short(q, 80), t.join("\n---\n"))
    }

    fn read(&self, n: usize, page: usize) -> String {
        let all = self.messages();
        let Some((a, m, text)) = all.iter().find(|x| x.1.n == n) else {
            return format!("Il messaggio #{n} non c'è: vanno da 1 a {}.", self.next() - 1);
        };
        let pages = cut(text, PAGE);
        let page = page.min(pages.len().max(1));
        let more = if page < pages.len() { format!("\n\n[continua: {TOOL} con message {n} e page {}]", page + 1) } else { String::new() };
        let which = if pages.len() > 1 { format!(" · parte {page} di {}", pages.len()) } else { String::new() };
        format!("{}{which}\n{}{more}", a.title(m), pages.get(page - 1).map(|r| text[r.clone()].trim()).unwrap_or(""))
    }

    /// One line for each message: the user's all, the answers only when there is room.
    fn contents(&self) -> String {
        let all = self.messages();
        let answers = all.len() <= 60;
        let lines: Vec<String> = all.iter().filter(|x| answers || x.1.who == "utente").map(|(a, m, t)| format!("{}: {}", a.title(m), short(t, 110))).collect();
        let skipped = lines.len().saturating_sub(120);
        let head = if skipped > 0 { format!("(i primi {skipped} non sono in elenco)\n") } else { String::new() };
        format!("Messaggi della conversazione:\n{head}{}\n\nPer leggerne uno: {TOOL} con `message`. Per cercare: `query`.", lines[skipped..].join("\n"))
    }
}

pub fn tool() -> Value {
    json!({ "type": "function", "function": {
        "name": TOOL,
        "description": "Rilegge il testo originale di questa conversazione, anche la parte vecchia che ti è stata riassunta: messaggi, risultati degli strumenti, documenti allegati. Usalo quando ti serve un dettaglio esatto di prima (una frase, un numero, un comando, un link) che non vedi più, e prima di dire che di una cosa non si è parlato.",
        "parameters": { "type": "object", "properties": {
            "query": { "type": "string", "description": "Parole da cercare: quelle che c'erano nel testo, con sinonimi e nomi concreti (per «database» anche SQLite, PostgreSQL, MySQL)" },
            "message": { "type": "integer", "description": "Numero di un messaggio da leggere intero (il #n dei risultati)" },
            "page": { "type": "integer", "description": "Parte del messaggio, se è lungo" }
        } }
    }})
}

/// What the user sees while it looks.
pub fn label(args: &Value) -> String {
    match number(&args["message"]) {
        Some(n) => format!("Rileggo il messaggio {n} della conversazione"),
        None => match args["query"].as_str().map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) => format!("Cerco nella conversazione: {}", short(q, 70)),
            None => "Rileggo l'elenco dei messaggi".into(),
        },
    }
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("recall::words", |s| { words(s); let c = cut(s, 7); assert_eq!(c.iter().map(|r| &s[r.clone()]).collect::<String>(), s); }),
        ("recall::archive", |s| {
            let (mut a, mut recent) = (Archive::default(), Archive::default());
            a.add(1, "utente", s, &[s, &s.repeat(9)]);
            a.add(2, "assistente", "", &[s]);
            recent.add(2, "assistente", "", &[s]);
            a.hints(s, 3, &mut HashSet::new());
            let a = Originals { old: Arc::new(a), recent };
            for args in [json!({ "query": s }), json!({ "message": s }), json!({ "message": 1, "page": 2 }), json!({})] { a.call(&args); label(&args); }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk() -> Archive {
        let mut a = Archive::default();
        a.add(1, "utente", "2026-12-20 10:00", &["Il mio router è un Fritz!Box 7590 e la rete si chiama CasaBlu."]);
        a.add(2, "assistente", "", &["[Strumento] risultati della pagina: prezzo 219,90 euro, versione firmware 8.02", "Bene, il prezzo migliore è 219,90 €."]);
        a.add(3, "utente", "", &["Ho deciso di usare PostgreSQL 16.4 invece di MySQL perché servono i JSON."]);
        a.add(4, "assistente", "", &[&format!("Ecco la configurazione completa.\n{}\nIl comando esatto è `pg_dump -Fc -Z 9 casa > casa.dump`.", "riga di testo qualsiasi sulla configurazione\n".repeat(300))]);
        for n in 5..30 {
            a.add(n, if n % 2 == 1 { "utente" } else { "assistente" }, "", &[&format!("Messaggio di passaggio numero {n} sul giardino e le piante")]);
        }
        a
    }
    fn both() -> Originals {
        let mut recent = Archive::default();
        recent.add(30, "utente", "", &["Ancora in vista: il prezzo del router nuovo"]);
        Originals { old: Arc::new(talk()), recent }
    }

    #[test]
    fn words_are_compared_without_endings_and_accents() {
        assert_eq!(words("I prezzi: è il PREZZO più basso"), ["prezz", "prezz", "bass"]);
        assert_eq!(words("Python 3.11.4 alle 10:30, costa 12,5"), ["python", "3.11.4", "10.30", "cost", "12.5"]);
        assert_eq!(words("Ti ricordi che cosa ho detto?"), Vec::<String>::new());
        assert_eq!(words("数据库 ok"), ["数据", "据库"]);
        assert_eq!(words("cfg_scale=7"), ["cfg", "scal", "7"]);
        assert_eq!(words("versione versioni versions"), ["version", "version", "version"]);
    }

    #[test]
    fn finds_the_exact_detail() {
        let a = both();
        let r = a.call(&json!({ "query": "che comando per il dump del database" }));
        assert!(r.contains("pg_dump -Fc -Z 9"), "{r}");
        assert!(a.call(&json!({ "query": "firmware" })).contains("8.02"));
        assert!(a.call(&json!({ "query": "router" })).contains("Ancora in vista"), "also what is still in front of it");
        assert_eq!(a.next(), 31);
        assert!(a.call(&json!({ "query": "astronave" })).contains("Niente nella conversazione"));
        // a message whole, a page at a time
        let one = a.call(&json!({ "message": "#4" }));
        assert!(one.contains("parte 1 di 2") && one.contains("page 2"), "{}", &one[..200]);
        assert!(a.call(&json!({ "message": 4, "page": 2 })).contains("pg_dump"));
        assert!(a.call(&json!({ "message": 99 })).contains("da 1 a 30"));
        assert!(a.call(&json!({})).contains("#3 · utente: Ho deciso"));
    }

    #[test]
    fn a_question_brings_back_what_was_said() {
        let a = talk();
        let mut given = HashSet::new();
        let h = a.hints("ti ricordi quanto costava il router? il prezzo", 3, &mut given);
        assert!(h.contains("219,90") && !h.contains("giardino") && !h.contains("Ancora in vista"), "{h}");
        assert!(a.hints("quale database ho deciso di usare, PostgreSQL?", 3, &mut given).contains("16.4"));
        // the same piece is not added twice
        assert!(!a.hints("e il prezzo del router?", 3, &mut given).contains("219,90 euro"));
        for q in ["ok", "continua", "grazie, va bene così", "", "parlami dei vulcani", "scrivi una poesia sul prezzo della benzina in autostrada"] {
            assert_eq!(a.hints(q, 3, &mut HashSet::new()), "", "{q}");
        }
        // a question asked before comes with its answer, also when that uses other words
        let mut a = talk();
        a.add(31, "utente", "", &["Quanto dista la stazione di Trebisacce?"]);
        a.add(32, "assistente", "", &["Cerco sulla mappa", "Sono 14 chilometri, venti minuti in macchina."]);
        assert!(a.hints("e la stazione di Trebisacce?", 3, &mut HashSet::new()).contains("14 chilometri"));
        // the same every time: the server finds the same beginning in its cache
        assert_eq!(a.hints("router", 3, &mut HashSet::new()), talk().hints("router", 3, &mut HashSet::new()));
    }

    #[test]
    fn a_long_conversation_is_searched_in_a_moment() {
        let mut a = Archive::default();
        for n in 1..=400 {
            a.add(n, "assistente", "", &[&format!("tema{} {}", n, "parole varie di una pagina letta sul web con dettagli ".repeat(200))]);
        }
        let t = std::time::Instant::now();
        for _ in 0..50 {
            assert!(a.hints("tema321", 3, &mut HashSet::new()).contains("#321"));
        }
        assert!(t.elapsed().as_millis() < 3000, "{:?}", t.elapsed());
    }
}
