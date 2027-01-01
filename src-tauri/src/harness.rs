use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

/// The folder of the documents of the user. A desktop without one says that it is the home itself: that is not a folder to
/// work in, what the terminal and the desktop start by themselves is there.
#[cfg(target_os = "linux")]
fn documents(home: &Path) -> Option<PathBuf> {
    let same = |a: &Path| a.canonicalize().unwrap_or_else(|_| a.to_path_buf());
    let xdg = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
    let said = xdg.lines().find_map(|l| l.trim().strip_prefix("XDG_DOCUMENTS_DIR=")).map(|d| PathBuf::from(d.trim().trim_matches('"').replace("$HOME", &home.to_string_lossy())));
    said.into_iter().chain(["Documenti", "Documents"].map(|d| home.join(d))).find(|d| d.is_dir() && !same(home).starts_with(same(d)))
}

/// `Daemon` in a folder of the user; the one that has this name already is its own.
pub fn own_folder(docs: &Path) -> PathBuf {
    if docs.file_name().is_some_and(|n| n == "Daemon") { docs.to_path_buf() } else { docs.join("Daemon") }
}

pub fn default_workspace_dir(data_dir: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_dir()) {
        if let Some(d) = documents(&home) { return d; }
        let own = home.join("Daemon");
        if std::fs::create_dir_all(&own).is_ok() { return own; }
    }
    #[cfg(windows)]
    if let Some(d) = dirs::document_dir().filter(|d| d.is_dir()) {
        return d;
    }
    let ws = data_dir.join("workspace");
    let _ = std::fs::create_dir_all(&ws);
    ws
}

pub fn resolve_path(workspace: &Path, raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." {
        return workspace.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\").filter(|_| cfg!(windows))) {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        crate::fence::place(p, workspace)
    } else {
        workspace.join(p)
    }
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn xml_to_plain_text(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len() / 2);
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in xml.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                let t = tag.trim();
                let name = t.split_whitespace().next().unwrap_or("");
                if matches!(
                    name,
                    "/w:p"
                        | "/text:p"
                        | "/text:h"
                        | "/a:p"
                        | "/si"
                        | "/row"
                        | "w:br"
                        | "w:br/"
                        | "text:line-break/"
                ) {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                } else if matches!(name, "w:tab" | "w:tab/" | "/w:tc" | "/table:table-cell" | "/c") {
                    out.push('\t');
                }
            }
            _ if in_tag => {
                if tag.len() < 32 {
                    tag.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    let mut lines: Vec<&str> = Vec::new();
    for ln in decoded.lines() {
        let trimmed = ln.trim();
        if !trimmed.is_empty() {
            lines.push(trimmed);
        }
    }
    lines.join("\n")
}

pub fn strip_rtf_basic(rtf: &str) -> String {
    let mut out = String::with_capacity(rtf.len() / 2);
    let mut chars = rtf.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => {}
            '\\' => {
                if let Some(&next) = chars.peek() {
                    if next == '\'' {
                        chars.next();
                        let _ = chars.next();
                        let _ = chars.next();
                    } else if next == '\\' || next == '{' || next == '}' {
                        out.push(chars.next().unwrap());
                    } else {
                        let mut word = String::new();
                        while let Some(&wc) = chars.peek() {
                            if wc.is_ascii_alphanumeric() || wc == '-' {
                                word.push(chars.next().unwrap());
                            } else {
                                break;
                            }
                        }
                        if matches!(chars.peek(), Some(' ')) {
                            chars.next();
                        }
                        if word == "par" || word == "line" {
                            out.push('\n');
                        } else if word == "tab" {
                            out.push('\t');
                        }
                    }
                }
            }
            '\r' => {}
            _ => out.push(c),
        }
    }
    out.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn extract_office_zip_bytes(doc_name: &str, ext: &str, data: &[u8]) -> Result<String, String> {
    if data.len() > 30 * 1024 * 1024 {
        return Err("Documento troppo grande (limite 30 MB).".into());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(data))
        .map_err(|e| format!("Documento {ext} non valido o protetto da password: {e}"))?;

    let mut sections: Vec<String> = Vec::new();
    let mut total_chars: usize = 0;
    const MAX_CHARS: usize = 55_000;

    let mut target_paths: Vec<String> = Vec::new();
    match ext {
        "docx" => {
            target_paths.push("word/document.xml".into());
            for i in 0..archive.len() {
                if let Ok(f) = archive.by_index(i) {
                    let Ok(n) = f.name().map(|s| s.into_owned()) else { continue };
                    if (n.starts_with("word/header")
                        || n.starts_with("word/footer")
                        || n == "word/footnotes.xml")
                        && n.ends_with(".xml")
                    {
                        target_paths.push(n);
                    }
                }
            }
        }
        "odt" | "ods" | "odp" => target_paths.push("content.xml".into()),
        "pptx" => {
            let mut slides: Vec<String> = Vec::new();
            for i in 0..archive.len() {
                if let Ok(f) = archive.by_index(i) {
                    let Ok(n) = f.name().map(|s| s.into_owned()) else { continue };
                    if n.starts_with("ppt/slides/slide") && n.ends_with(".xml") {
                        slides.push(n);
                    }
                }
            }
            slides.sort();
            target_paths.extend(slides);
        }
        "xlsx" => {
            target_paths.push("xl/sharedStrings.xml".into());
            let mut sheets: Vec<String> = Vec::new();
            for i in 0..archive.len() {
                if let Ok(f) = archive.by_index(i) {
                    let Ok(n) = f.name().map(|s| s.into_owned()) else { continue };
                    if n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml") {
                        sheets.push(n);
                    }
                }
            }
            sheets.sort();
            target_paths.extend(sheets);
        }
        _ => {}
    }

    for path in target_paths {
        if total_chars >= MAX_CHARS {
            break;
        }
        if let Ok(mut f) = archive.by_name(&path) {
            let mut xml = String::new();
            if f.by_ref().take(4 * 1024 * 1024).read_to_string(&mut xml).is_ok() {
                let txt = xml_to_plain_text(&xml);
                if !txt.is_empty() {
                    let rem = MAX_CHARS.saturating_sub(total_chars);
                    let clipped: String = txt.chars().take(rem).collect();
                    total_chars += clipped.chars().count();
                    if ext == "pptx" {
                        sections.push(format!(
                            "--- {} ---\n{}",
                            path.trim_start_matches("ppt/slides/"),
                            clipped
                        ));
                    } else if ext == "xlsx" {
                        sections.push(format!("--- {path} ---\n{clipped}"));
                    } else {
                        sections.push(clipped);
                    }
                }
            }
        }
    }

    if sections.is_empty() {
        return Err(format!("Nessun testo leggibile estratto da {doc_name}."));
    }
    let label = match ext {
        "docx" => "Documento Word (.docx)",
        "xlsx" => "Foglio Excel (.xlsx)",
        "pptx" => "Presentazione PowerPoint (.pptx)",
        "odt" => "Documento LibreOffice (.odt)",
        "ods" => "Foglio LibreOffice (.ods)",
        "odp" => "Presentazione LibreOffice (.odp)",
        _ => "Documento",
    };
    Ok(format!("=== {label}: {doc_name} ===\n\n{}", sections.join("\n\n")))
}

pub fn extract_pdf_bytes(doc_name: &str, data: &[u8]) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        use std::process::Stdio;
        let mut c = std::process::Command::new("pdftotext");
        c.args(["-", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let _held = crate::fence::around_a_look(&mut c, &[]);
        let res = c.spawn().and_then(|mut p| {
            let mut to = p.stdin.take();
            std::thread::scope(|s| {
                s.spawn(move || to.as_mut().map(|t| t.write_all(data)));
                p.wait_with_output()
            })
        });
        if let Ok(out) = res {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !txt.is_empty() {
                    let clipped: String = txt.chars().take(55_000).collect();
                    return Ok(format!("=== Documento PDF: {doc_name} ===\n\n{clipped}"));
                }
            }
        }
        Err("Impossibile estrarre testo dal PDF (installa `poppler` per `pdftotext`, oppure il PDF è solo immagini scansionate).".into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let doc = lopdf::Document::load_mem(data).map_err(|_| "Il PDF non si apre: è rovinato o protetto da password.".to_string())?;
        let mut txt = String::new();
        for n in doc.get_pages().keys() {
            if let Ok(t) = doc.extract_text(&[*n]) {
                txt.push_str(t.trim());
                txt.push('\n');
            }
            if txt.len() > 220_000 {
                break;
            }
        }
        if txt.trim().is_empty() {
            return Err("Nel PDF non c'è testo da leggere: probabilmente sono solo immagini scansionate.".into());
        }
        let clipped: String = txt.trim().chars().take(55_000).collect();
        Ok(format!("=== Documento PDF: {doc_name} ===\n\n{clipped}"))
    }
}

pub fn extract_zip_bytes(archive_name: &str, data: &[u8]) -> Result<String, String> {
    if data.len() > 30 * 1024 * 1024 {
        return Err("Archivio ZIP troppo grande (limite 30 MB).".into());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(data))
        .map_err(|e| format!("Archivio ZIP non valido o corrotto: {e}"))?;

    let total_entries = archive.len();
    let mut tree_lines: Vec<String> = Vec::new();
    let mut content_blocks: Vec<String> = Vec::new();
    let mut total_text_chars: usize = 0;
    const MAX_TOTAL_CHARS: usize = 45_000;
    const MAX_PER_FILE_CHARS: usize = 12_000;

    for i in 0..total_entries.min(250) {
        let Ok(mut file) = archive.by_index(i) else {
            continue;
        };
        let Ok(fname) = file.name().map(|s| s.into_owned()) else {
            continue;
        };
        if file.is_dir() {
            continue;
        }
        let sz = file.size();
        let sz_str = format_bytes(sz);
        tree_lines.push(format!("- {fname} ({sz_str})"));

        let lower = fname.to_ascii_lowercase();
        if lower.contains("node_modules/")
            || lower.contains("/.git/")
            || lower.starts_with(".git/")
            || lower.contains("/target/")
            || lower.contains("__macosx/")
            || sz > 512 * 1024
            || total_text_chars >= MAX_TOTAL_CHARS
        {
            continue;
        }

        let mut buf = Vec::new();
        let limit = sz.min(256 * 1024);
        if file.by_ref().take(limit).read_to_end(&mut buf).is_ok() && !buf.is_empty() {
            // Also extract nested .docx / .odt inside a .zip!
            if lower.ends_with(".docx") || lower.ends_with(".odt") || lower.ends_with(".xlsx") || lower.ends_with(".pptx") {
                let sub_ext = Path::new(&fname).extension().and_then(|e| e.to_str()).unwrap_or("");
                if let Ok(doc_txt) = extract_office_zip_bytes(&fname, sub_ext, &buf) {
                    let rem = MAX_TOTAL_CHARS.saturating_sub(total_text_chars);
                    let clipped: String = doc_txt.chars().take(MAX_PER_FILE_CHARS.min(rem)).collect();
                    total_text_chars += clipped.chars().count();
                    content_blocks.push(clipped);
                }
                continue;
            }
            if buf.contains(&0u8) {
                continue;
            }
            let text = String::from_utf8_lossy(&buf);
            let remaining = MAX_TOTAL_CHARS.saturating_sub(total_text_chars);
            let take_n = MAX_PER_FILE_CHARS.min(remaining);
            if take_n < 40 {
                continue;
            }
            let mut clipped: String = text.chars().take(take_n).collect();
            if text.chars().count() > take_n {
                clipped.push_str("\n...[troncato]");
            }
            total_text_chars += clipped.chars().count();
            content_blocks.push(format!("--- File in ZIP: {fname} ---\n{clipped}"));
        }
    }

    let mut out = format!(
        "=== Archivio ZIP aperto: {archive_name} ({total_entries} voci) ===\nStruttura file:\n{}\n",
        if tree_lines.is_empty() {
            "(archivio vuoto)".to_string()
        } else {
            tree_lines.join("\n")
        }
    );
    if total_entries > 250 {
        out.push_str(&format!("... (+{} altri file omessi)\n", total_entries - 250));
    }
    if !content_blocks.is_empty() {
        out.push_str("\nContenuto estratto:\n\n");
        out.push_str(&content_blocks.join("\n\n"));
    } else {
        out.push_str("\n(Nessun file di testo/codice leggibile trovato dentro lo ZIP.)");
    }
    Ok(out)
}

/// Zip-based containers read like a .zip (structure + readable text files).
pub fn is_zip_container_ext(ext: &str) -> bool {
    matches!(ext, "zip" | "apk" | "apks" | "xapk" | "aab" | "aar" | "jar" | "war" | "ear" | "ipa" | "whl" | "epub" | "crx" | "vsix" | "nupkg")
}

/// App packages: their pictures are only icons/resources, never worth sending to the model.
fn is_app_package_ext(ext: &str) -> bool {
    matches!(ext, "apk" | "apks" | "xapk" | "aab" | "aar" | "jar" | "war" | "ear" | "ipa" | "whl" | "crx" | "vsix" | "nupkg")
}

pub struct EmbeddedImage {
    pub name: String,
    pub mime: &'static str,
    pub data: Vec<u8>,
}

fn image_mime_for(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

/// Pictures contained in Office documents (word/media, ppt/media, xl/media, ODF Pictures) and in plain
/// archives, so a vision model can read scans, charts and photos instead of silently losing them.
/// Returns (images, skipped_vector_or_unknown_count).
pub fn extract_embedded_images(name: &str, data: &[u8]) -> (Vec<EmbeddedImage>, usize) {
    const MAX_IMAGES: usize = 60;
    const MAX_TOTAL: usize = 60 * 1024 * 1024;
    const MAX_ONE: u64 = 15 * 1024 * 1024;
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let office = matches!(ext.as_str(), "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp");
    if !office && (!is_zip_container_ext(&ext) || is_app_package_ext(&ext)) {
        return (Vec::new(), 0);
    }
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(data)) else {
        return (Vec::new(), 0);
    };
    let mut out = Vec::new();
    let mut total = 0usize;
    let mut skipped = 0usize;
    let mut names: Vec<String> = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().and_then(|f| f.name().ok().map(|s| s.into_owned())))
        .collect();
    names.sort(); // document order: image1, image2, ...
    for entry in names {
        let lower = entry.to_ascii_lowercase();
        let in_media = !office
            || lower.starts_with("word/media/")
            || lower.starts_with("ppt/media/")
            || lower.starts_with("xl/media/")
            || lower.starts_with("pictures/");
        if !in_media || lower.contains("__macosx/") {
            continue;
        }
        let Some(mime) = image_mime_for(&lower) else {
            if office && (lower.ends_with(".emf") || lower.ends_with(".wmf") || lower.ends_with(".svg") || lower.ends_with(".tif") || lower.ends_with(".tiff")) {
                skipped += 1;
            }
            continue;
        };
        if out.len() >= MAX_IMAGES || total >= MAX_TOTAL {
            skipped += 1;
            continue;
        }
        let Ok(mut f) = archive.by_name(&entry) else { continue };
        if f.size() > MAX_ONE || f.size() < 2048 {
            continue; // tiny = bullets/spacers, huge = would not fit anyway
        }
        let mut buf = Vec::with_capacity(f.size().min(MAX_ONE) as usize);
        if f.by_ref().take(MAX_ONE + 1).read_to_end(&mut buf).is_ok() {
            if buf.len() as u64 > MAX_ONE {
                skipped += 1;
                continue;
            }
            total += buf.len();
            out.push(EmbeddedImage { name: entry.clone(), mime, data: buf });
        }
    }
    (out, skipped)
}

pub fn extract_any_bytes(name: &str, data: &[u8]) -> Result<String, String> {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" => extract_office_zip_bytes(name, &ext, data),
        e if is_zip_container_ext(e) => extract_zip_bytes(name, data),
        "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" => Err(format!(
            "Archivio .{ext} non supportato: si possono allegare solo archivi .zip (anche .apk, .jar, .epub). Estrailo e allega i file, oppure ricomprimilo in .zip."
        )),
        "exe" | "msi" | "dll" | "so" | "bin" | "iso" | "img" | "dmg" | "deb" | "rpm" | "appimage" => Err(format!(
            "{name}: i programmi e le immagini disco non si possono leggere come testo. Allega il codice sorgente o la documentazione."
        )),
        "pdf" => extract_pdf_bytes(name, data),
        "rtf" => Ok(strip_rtf_basic(&String::from_utf8_lossy(data))),
        "doc" => Err(
            "Il vecchio formato binario .doc (Word 97-2003) non è apribile direttamente: salvalo come .docx o .pdf (su Linux puoi convertirlo con `libreoffice --headless --convert-to docx`)."
                .into(),
        ),
        _ => {
            let slice = if data.len() > 256 * 1024 {
                &data[..256 * 1024]
            } else {
                data
            };
            if slice.contains(&0u8) {
                return Err(format!(
                    "File binario non testuale ({name}, {}). Formati documento supportati: .docx, .xlsx, .pptx, .odt, .pdf, .zip, .rtf e tutti i file di testo/codice.",
                    format_bytes(data.len() as u64)
                ));
            }
            let txt = String::from_utf8_lossy(slice);
            let mut clipped: String = txt.chars().take(55_000).collect();
            if txt.chars().count() > 55_000 || data.len() > 256 * 1024 {
                clipped.push_str("\n...[troncato]");
            }
            Ok(clipped)
        }
    }
}

/// Generates a real, spec-compliant Microsoft Word `.docx` file from Markdown/plain text.
pub fn create_docx_from_markdown(path: &Path, markdown_text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Impossibile creare cartella: {e}"))?;
    }

    let mut body_xml = String::new();
    for raw_line in markdown_text.lines() {
        let line = raw_line.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            body_xml.push_str("<w:p/>");
            continue;
        }
        let (text_content, font_half_pts, is_bold, is_bullet) = if let Some(h) = trimmed.strip_prefix("### ") {
            (h, Some(26), true, false)
        } else if let Some(h) = trimmed.strip_prefix("## ") {
            (h, Some(30), true, false)
        } else if let Some(h) = trimmed.strip_prefix("# ") {
            (h, Some(36), true, false)
        } else if let Some(li) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            (li, None, false, true)
        } else {
            (trimmed, None, false, false)
        };

        let display_txt = if is_bullet {
            format!("• {text_content}")
        } else {
            text_content.to_string()
        };

        body_xml.push_str("<w:p>");
        if font_half_pts.is_some() {
            body_xml.push_str("<w:pPr><w:spacing w:before=\"200\" w:after=\"100\"/></w:pPr>");
        } else if is_bullet {
            body_xml.push_str("<w:pPr><w:ind w:left=\"360\"/></w:pPr>");
        }

        // Parse simple **bold** spans inside paragraphs
        let segments: Vec<&str> = display_txt.split("**").collect();
        for (i, seg) in segments.iter().enumerate() {
            if seg.is_empty() {
                continue;
            }
            let seg_bold = is_bold || (segments.len() > 2 && i % 2 == 1);
            body_xml.push_str("<w:r>");
            if seg_bold || font_half_pts.is_some() {
                body_xml.push_str("<w:rPr>");
                if seg_bold {
                    body_xml.push_str("<w:b/>");
                }
                if let Some(sz) = font_half_pts {
                    body_xml.push_str(&format!("<w:sz w:val=\"{sz}\"/><w:szCs w:val=\"{sz}\"/>"));
                }
                body_xml.push_str("</w:rPr>");
            }
            body_xml.push_str("<w:t xml:space=\"preserve\">");
            body_xml.push_str(&xml_escape(seg));
            body_xml.push_str("</w:t></w:r>");
        }
        body_xml.push_str("</w:p>");
    }

    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    {body_xml}
    <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );

    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    let file = std::fs::File::create(path).map_err(|e| format!("Impossibile creare .docx: {e}"))?;
    let mut zw = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    zw.start_file("[Content_Types].xml", opts)
        .map_err(|e| format!("Errore ZIP .docx: {e}"))?;
    zw.write_all(content_types.as_bytes())
        .map_err(|e| format!("Errore scrittura .docx: {e}"))?;

    zw.start_file("_rels/.rels", opts)
        .map_err(|e| format!("Errore ZIP .docx: {e}"))?;
    zw.write_all(rels.as_bytes())
        .map_err(|e| format!("Errore scrittura .docx: {e}"))?;

    zw.start_file("word/document.xml", opts)
        .map_err(|e| format!("Errore ZIP .docx: {e}"))?;
    zw.write_all(document_xml.as_bytes())
        .map_err(|e| format!("Errore scrittura .docx: {e}"))?;

    zw.finish().map_err(|e| format!("Errore chiusura .docx: {e}"))?;
    Ok(())
}

/// Performs surgical find-and-replace inside an existing `.docx` preserving styles, headers, and images.
pub fn edit_docx_text(path: &Path, find: &str, replace: &str) -> Result<usize, String> {
    if find.is_empty() {
        return Err("Il testo da cercare (`find`) non può essere vuoto.".into());
    }
    let orig_bytes = std::fs::read(path).map_err(|e| format!("Impossibile leggere {}: {e}", path.display()))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(&orig_bytes))
        .map_err(|e| format!("File .docx non valido: {e}"))?;

    let mut out_buf = Vec::with_capacity(orig_bytes.len() + 1024);
    let mut replaced_count: usize = 0;

    {
        let mut zw = zip::ZipWriter::new(Cursor::new(&mut out_buf));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        let find_esc = xml_escape(find);
        let repl_esc = xml_escape(replace);

        const MAX_DOCX_ENTRY: u64 = 32 << 20;
        const MAX_DOCX_TOTAL: usize = 128 << 20;
        let mut total_unpacked: usize = 0;

        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("Errore lettura voce .docx: {e}"))?;
            let name = entry
                .name()
                .map_err(|e| format!("Nome voce .docx non valido: {e}"))?
                .into_owned();
            if entry.is_dir() {
                continue;
            }
            let mut content = Vec::new();
            entry
                .by_ref()
                .take(MAX_DOCX_ENTRY + 1)
                .read_to_end(&mut content)
                .map_err(|e| format!("Errore lettura {name}: {e}"))?;
            if content.len() as u64 > MAX_DOCX_ENTRY {
                return Err(format!("Voce .docx troppo grande ({name})."));
            }
            total_unpacked = total_unpacked.saturating_add(content.len());
            if total_unpacked > MAX_DOCX_TOTAL {
                return Err("Archivio .docx decompresso oltre il limite consentito.".into());
            }

            if name == "word/document.xml" {
                let xml = String::from_utf8_lossy(&content).to_string();
                let count = xml.matches(&find_esc).count();
                if count > 0 {
                    replaced_count += count;
                    let updated = xml.replace(&find_esc, &repl_esc);
                    zw.start_file(&name, opts).map_err(|e| format!("Errore riscrittura .docx: {e}"))?;
                    zw.write_all(updated.as_bytes()).map_err(|e| format!("Errore scrittura .docx: {e}"))?;
                } else {
                    // Fallback: rebuild cleanly from extracted text with replacement applied
                    let plain = xml_to_plain_text(&xml);
                    let pcount = plain.matches(find).count();
                    if pcount > 0 {
                        drop(zw);
                        let new_plain = plain.replace(find, replace);
                        create_docx_from_markdown(path, &new_plain)?;
                        return Ok(pcount);
                    }
                    zw.start_file(&name, opts).map_err(|e| format!("Errore riscrittura .docx: {e}"))?;
                    zw.write_all(&content).map_err(|e| format!("Errore scrittura .docx: {e}"))?;
                }
            } else {
                zw.start_file(&name, opts).map_err(|e| format!("Errore copia voce .docx: {e}"))?;
                zw.write_all(&content).map_err(|e| format!("Errore scrittura voce .docx: {e}"))?;
            }
        }
        zw.finish().map_err(|e| format!("Errore finalizzazione .docx: {e}"))?;
    }

    if replaced_count == 0 {
        return Err(format!("Testo `{find}` non trovato dentro {}.", path.display()));
    }
    std::fs::write(path, out_buf).map_err(|e| format!("Impossibile salvare {}: {e}", path.display()))?;
    Ok(replaced_count)
}

/// Up to 5 files whose name looks like the missing one (same name in another folder, other case or
/// extension): the agent fixes the path itself instead of guessing again.
pub fn similar_paths(workspace: &Path, missing: &Path) -> Vec<String> {
    let want = missing.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    let stem = missing.file_stem().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    if stem.is_empty() {
        return Vec::new();
    }
    let root = if missing.starts_with(workspace) { workspace.to_path_buf() } else { missing.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| workspace.to_path_buf()) };
    let mut out = Vec::new();
    let mut stack = vec![(root.clone(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 20_000 || out.len() >= 5 {
                break;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "__pycache__" | ".git") {
                continue;
            }
            let path = e.path();
            if path.is_dir() {
                if depth < 4 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let low = name.to_lowercase();
            if low == want || low.starts_with(&format!("{stem}.")) || (stem.len() >= 4 && low.contains(&stem)) {
                out.push(path.strip_prefix(workspace).map(|r| r.display().to_string()).unwrap_or_else(|_| path.display().to_string()));
            }
        }
    }
    out
}

/// A file that is there under a name that only looks the same: accents in two pieces, curly quotes, the special spaces a Mac
/// puts in the names of its screenshots, an "@" before it. Only a real file of the same folder, and only if there is one.
fn as_there(p: PathBuf) -> PathBuf {
    use unicode_normalization::UnicodeNormalization;
    // another computer is not looked at: this comes before the question
    if crate::places::far(&p) { return p; }
    #[cfg(windows)]
    if crate::places::linked_away(&p).is_some() { return p; }
    if p.symlink_metadata().is_ok() { return p; }
    let fold = |n: &str| n.nfkc().map(alike).collect::<String>();
    let (Some(dir), Some(name)) = (p.parent(), p.file_name().and_then(|n| n.to_str())) else { return p };
    let want = [fold(name), fold(name.trim_start_matches('@'))];
    let same: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_str().is_some_and(|n| want.contains(&fold(n)))).map(|e| e.path()).take(2).collect();
    if let [one] = &same[..] { one.clone() } else { p }
}

/// Writes in the call the name the file really has (`as_there`). Once, before any question: what is asked, what is allowed and
/// what is opened must be the same file, so the tools themselves open only the very name they are given.
pub fn name_as_there(tool: &str, args: &mut serde_json::Value, workspace: &Path) {
    if !matches!(tool, "read_file" | "edit_file") { return; }
    let Some(raw) = args["path"].as_str().map(|s| s.trim().to_string()) else { return };
    let p = resolve_path(workspace, &raw);
    let there = as_there(p.clone());
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).map(String::from);
    if let (true, Some(old), Some(new)) = (there != p, name(&p), name(&there)) {
        if let Some(dir) = raw.strip_suffix(&old) { args["path"] = format!("{dir}{new}").into(); }
    }
}

fn not_found(kind: &str, workspace: &Path, p: &Path) -> String {
    let sim = similar_paths(workspace, p);
    if sim.is_empty() {
        format!("{kind}: {}. Controlla il percorso con list_files o glob_files.", p.display())
    } else {
        format!("{kind}: {}. File con un nome simile: {}.", p.display(), sim.join(", "))
    }
}

/// When `find` is not in the file: the place that looks most like it, with the line numbers, so the agent copies the real
/// text instead of trying again with the same wrong one. The lines of `find` vote for where it begins (from opencode, MIT).
pub fn closest_lines(text: &str, find: &str) -> String {
    let key = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ").chars().map(alike).collect::<String>();
    let lines: Vec<&str> = text.lines().collect();
    let mut places: std::collections::HashMap<String, Vec<usize>> = Default::default();
    for (i, l) in lines.iter().enumerate() {
        let k = key(l);
        if k.chars().any(char::is_alphanumeric) { places.entry(k).or_default().push(i); }
    }
    let want: Vec<String> = find.lines().map(key).collect();
    let mut votes: std::collections::BTreeMap<i64, usize> = Default::default();
    for (k, l) in want.iter().enumerate() {
        for i in places.get(l).into_iter().flatten().take(200) { *votes.entry(*i as i64 - k as i64).or_default() += 1; }
    }
    let real = want.iter().filter(|l| l.chars().any(char::is_alphanumeric)).count();
    let show = |from: usize, to: usize| (from..to.min(lines.len())).map(|i| format!("{:>5} | {}", i + 1, lines[i].chars().take(200).collect::<String>())).collect::<Vec<_>>().join("\n");
    if let Some((at, n)) = votes.iter().max_by_key(|(at, n)| (**n, -**at)) {
        if n * 2 >= real {
            let from = (*at).max(0) as usize;
            return format!("Il punto più simile nel file è questo: copia il testo da qui, senza i numeri di riga.\n{}", show(from, from + want.len().clamp(1, 25)));
        }
    }
    let first = want.iter().find(|l| !l.is_empty()).cloned().unwrap_or_default();
    let words: Vec<String> = first.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| w.chars().count() >= 3).map(|w| w.to_lowercase()).collect();
    if words.is_empty() {
        return "Rileggi il file e copia il testo esatto.".into();
    }
    let mut scored: Vec<(usize, usize)> = lines.iter().enumerate().map(|(i, l)| { let low = l.to_lowercase(); (words.iter().filter(|w| low.contains(w.as_str())).count(), i) }).filter(|(n, _)| *n * 2 >= words.len()).collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    if scored.is_empty() {
        return "Rileggi il file e copia il testo esatto.".into();
    }
    format!("Le righe più simili nel file (copia il testo esatto, senza i numeri di riga):\n{}", scored.iter().take(3).map(|(_, i)| show(*i, i + 1)).collect::<Vec<_>>().join("\n"))
}

pub fn format_bytes(sz: u64) -> String {
    if sz >= 1024 * 1024 {
        format!("{:.1} MB", sz as f64 / (1024.0 * 1024.0))
    } else if sz >= 1024 {
        format!("{:.1} KB", sz as f64 / 1024.0)
    } else {
        format!("{sz} B")
    }
}

pub fn tool_list_files(workspace: &Path, rel_path: &str) -> Result<String, String> {
    let dir = resolve_path(workspace, if rel_path.trim().is_empty() { "." } else { rel_path });
    if !dir.is_dir() {
        return Err(if dir.is_file() { format!("Errore: {} è un file, leggilo con read_file.", dir.display()) } else { not_found("Cartella non trovata", workspace, &dir) });
    }
    let mut entries: Vec<(bool, String, u64)> = Vec::new();
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("Errore lettura cartella: {e}"))?;
    let mut hidden = 0;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            hidden += 1;
            continue;
        }
        let meta = std::fs::metadata(entry.path()).ok();
        entries.push((meta.as_ref().is_some_and(|m| m.is_dir()), name, meta.map(|m| m.len()).unwrap_or(0)));
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));

    const MAX: usize = 300;
    let mut out = format!("Contenuto di {} ({} elementi{}):\n", dir.display(), entries.len(), if hidden > 0 { format!(", più {hidden} nascosti") } else { String::new() });
    for (is_dir, name, sz) in entries.iter().take(MAX) {
        out.push_str(&if *is_dir { format!("{name}/\n") } else { format!("{name} ({})\n", format_bytes(*sz)) });
    }
    if entries.len() > MAX {
        out.push_str(&format!("[… altri {}: cercali con glob_files]\n", entries.len() - MAX));
    }
    Ok(out)
}

pub fn tool_read_file(workspace: &Path, raw_path: &str) -> Result<String, String> {
    tool_read_file_range(workspace, raw_path, None, None, MAX_READ)
}

/// Characters of a file given at once, when the context has room.
pub const MAX_READ: usize = 28_000;

/// A picture for the model: (what it is, data URL). None = not a picture.
pub fn read_picture(workspace: &Path, raw_path: &str) -> Option<Result<(String, String), String>> {
    use base64::Engine;
    let p = resolve_path(workspace, raw_path);
    let mime = image_mime_for(p.to_str()?)?;
    if !p.is_file() {
        return Some(Err(not_found("File non trovato", workspace, &p)));
    }
    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("immagine").to_string();
    if size > 12 * 1024 * 1024 {
        return Some(Err(format!("Errore: {name} è un'immagine troppo grande ({}, massimo 12 MB). Riducila con un comando e riprova.", format_bytes(size))));
    }
    Some(std::fs::read(&p).map_err(|e| format!("Errore lettura {name}: {e}")).map(|d| {
        (format!("{name} è un'immagine ({}).", format_bytes(size)), format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(d)))
    }))
}

/// Reads a file; for plain text/code supports 1-based inclusive `start_line`/`end_line` with line numbers
/// (OpenCode-style surgical reading to save context tokens on large files).
pub fn tool_read_file_range(
    workspace: &Path,
    raw_path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    max: usize,
) -> Result<String, String> {
    let p = resolve_path(workspace, raw_path);
    if p.is_dir() {
        return tool_list_files(workspace, raw_path);
    }
    if !p.is_file() {
        return Err(not_found("File non trovato", workspace, &p));
    }
    const MAX_READ_FILE_BYTES: u64 = 64 << 20;
    if let Ok(meta) = std::fs::metadata(&p) {
        if meta.len() > MAX_READ_FILE_BYTES {
            return Err(format!(
                "File troppo grande ({:.1} MB, limite 64 MB): {}",
                meta.len() as f64 / (1024.0 * 1024.0),
                p.display()
            ));
        }
    }
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let data = std::fs::read(&p).map_err(|e| format!("Errore lettura {}: {e}", p.display()))?;
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_structured_doc = matches!(
        ext.as_str(),
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "pdf" | "zip" | "apk" | "jar" | "rtf"
    );
    if !is_structured_doc && (start_line.is_some() || end_line.is_some()) {
        if data.iter().take(4096).any(|&b| b == 0) {
            return extract_any_bytes(name, &data);
        }
        let text = String::from_utf8_lossy(&data);
        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        if total == 0 {
            return Ok(format!("File vuoto: {}", p.display()));
        }
        if start_line.is_some_and(|s| s > total) {
            return Err(format!("Errore: {} ha solo {total} righe.", p.display()));
        }
        let s = start_line.unwrap_or(1).max(1);
        let e = end_line.unwrap_or(total).max(s).min(total);
        let mut out = format!("=== {} (righe {s}-{e} di {total}) ===\n", p.display());
        for (idx, line) in lines.iter().enumerate().take(e).skip(s - 1) {
            out.push_str(&format!("{:>5} | {line}\n", idx + 1));
        }
        return Ok(clip_lines(out, s, total, max));
    }
    // a long text file: whole lines from the start, and how to read the rest
    if !is_structured_doc && data.len() > max && !data.iter().take(4096).any(|&b| b == 0) {
        let text = String::from_utf8_lossy(&data);
        let total = text.lines().count();
        let mut out = format!("=== {} (righe 1-{total} di {total}) ===\n", p.display());
        for (i, l) in text.lines().enumerate() {
            out.push_str(&format!("{:>5} | {l}\n", i + 1));
            if out.len() > 120_000 { break; }
        }
        return Ok(clip_lines(out, 1, total, max));
    }
    extract_any_bytes(name, &data)
}

/// Keeps whole numbered lines up to `max` characters and says where to continue.
fn clip_lines(out: String, first: usize, total: usize, max: usize) -> String {
    if out.chars().count() <= max {
        return out;
    }
    let mut kept = String::new();
    let mut n = 0usize;
    let mut used = 0usize;
    for (i, l) in out.lines().enumerate() {
        let c = l.chars().count() + 1;
        if used + c > max {
            if n == 0 {
                // one enormous line (minified code): a piece of it
                kept.push_str(&l.chars().take(max - used).collect::<String>());
                kept.push_str("…\n");
                n = 1;
            }
            break;
        }
        used += c;
        kept.push_str(l);
        kept.push('\n');
        if i > 0 { n += 1; }
    }
    let last = first + n.max(1) - 1;
    if last >= total {
        return kept;
    }
    format!("{kept}[Mostrate le righe {first}-{last} di {total}. Continua con start_line={}, oppure cerca con grep_search.]", last + 1)
}

// ---------------------------------------------------------------- Undo and code tools

/// Undo lives in `journal.rs`: on disk, one entry per change, tagged with the chat answer that made it.
pub fn undo_count(answers: &[String]) -> usize {
    crate::journal::global().count(answers)
}

pub fn undo_last(answers: &[String]) -> Result<String, String> {
    crate::journal::global().undo_last(answers)
}

thread_local! {
    /// How far the tool at work in this thread may go: the limits, its folder, what it may read besides
    static LIMITS: std::cell::RefCell<Option<(crate::fence::Reach, PathBuf, Vec<PathBuf>)>> = const { std::cell::RefCell::new(None) };
}

/// Lets a tool that changes files work with these limits (`touch`).
pub fn limited<T>(reach: &crate::fence::Reach, ws: &Path, read: &[PathBuf], tool: impl FnOnce() -> T) -> T {
    LIMITS.set(Some((reach.clone(), ws.to_path_buf(), read.to_vec())));
    let r = tool();
    LIMITS.set(None);
    r
}

/// The part of a tool that opens the files: inside the fence, the journal of the app stays outside.
fn touch<T: Send>(work: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
    match LIMITS.with_borrow(|l| l.clone()) {
        Some((reach, ws, read)) => crate::fence::within(&reach, &ws, &read, work)?,
        None => work(),
    }
}

/// Runs a change of `path` with its journal entry: kept when it worked, dropped when it failed.
fn journaled<T: Send>(path: &Path, action: &str, change: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
    let j = crate::journal::global();
    let seqs = j.record(&[path.to_path_buf()], action);
    let r = touch(change);
    j.settle(&seqs, r.is_ok());
    r
}

pub const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    ".venv",
    "venv",
    ".gradle",
    ".idea",
    ".vscode",
    "vendor",
];

fn glob_to_regex(glob: &str) -> Result<regex::Regex, String> {
    let g = glob.trim();
    let mut re = String::from("^");
    let chars: Vec<char> = g.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    i += 2;
                    if i < chars.len() && chars[i] == '/' {
                        re.push_str("(?:.*/)?");
                        i += 1;
                    } else {
                        re.push_str(".*");
                    }
                    continue;
                }
                re.push_str("[^/]*");
            }
            '?' => re.push_str("[^/]"),
            '{' => {
                if let Some(end) = chars[i + 1..].iter().position(|&c| c == '}') {
                    let inner: String = chars[i + 1..i + 1 + end].iter().collect();
                    let alts: Vec<String> = inner.split(',').map(regex::escape).collect();
                    re.push_str(&format!("(?:{})", alts.join("|")));
                    i += end + 2;
                    continue;
                }
                re.push_str("\\{");
            }
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    regex::RegexBuilder::new(&re)
        .case_insensitive(true)
        .build()
        .map_err(|e| format!("Pattern glob non valido `{glob}`: {e}"))
}

/// What a project says is not its own (`.gitignore`): made by tools, or private. The rules of a folder, and where it is.
struct Ignore { at: PathBuf, rules: Vec<(regex::Regex, bool, bool)> }
impl Ignore {
    fn of(dir: &Path) -> Option<Ignore> {
        let text = std::fs::read_to_string(dir.join(".gitignore")).ok()?;
        let rules: Vec<_> = text.lines().take(2000).filter_map(|l| {
            let l = l.trim_end();
            let (back, l) = match l.strip_prefix('!') { Some(r) => (true, r), None => (false, l) };
            let (only_dirs, l) = match l.strip_suffix('/') { Some(r) => (true, r), None => (false, l) };
            if l.is_empty() || l.starts_with('#') { return None; }
            // with a "/" inside it starts from here, without it is a name at any depth
            let g = if let Some(r) = l.strip_prefix('/') { r.to_string() } else if l.contains('/') { l.to_string() } else { format!("**/{l}") };
            Some((glob_to_regex(&g).ok()?, back, only_dirs))
        }).collect();
        (!rules.is_empty()).then(|| Ignore { at: dir.to_path_buf(), rules })
    }
    /// The last rule that speaks of it wins. None = nobody does.
    fn says(&self, p: &Path, dir: bool) -> Option<bool> {
        let rel = p.strip_prefix(&self.at).ok()?.to_string_lossy().replace('\\', "/");
        self.rules.iter().rev().find(|(re, _, only)| (dir || !only) && re.is_match(&rel)).map(|r| !r.1)
    }
}

/// Hidden folders that are only noise; the others (".github", ".config" of a project) are part of it.
const HIDDEN_NOISE: &[&str] = &[".cache", ".npm", ".cargo", ".rustup", ".next", ".nuxt", ".svelte-kit", ".turbo", ".parcel-cache", ".tox", ".mypy_cache", ".pytest_cache", ".ruff_cache", ".terraform", ".hg", ".svn", ".daemon"];

/// The files of a folder, the nearest first. False = there were too many, some were not seen.
fn walk_workspace_files(root: &Path) -> (Vec<PathBuf>, bool) { walk_files(root, true) }
/// `own`: without what `.gitignore` leaves out.
fn walk_files(root: &Path, own: bool) -> (Vec<PathBuf>, bool) {
    // in the home what is hidden belongs to the programs of the user, and it is private
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).is_some_and(|h| h == root || h.starts_with(root));
    let mut ignores: Vec<std::sync::Arc<Ignore>> = vec![];
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut out = Vec::new();
    let mut next = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = next.pop_front() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        if own && !home { if let Some(i) = Ignore::of(&dir) { ignores.push(std::sync::Arc::new(i)); } }
        let out_of_it = |p: &Path, d: bool| ignores.iter().rev().find_map(|i| i.says(p, d)).unwrap_or(false);
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for p in children {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                // a link to a folder may come back to where it started
                if !(home && name.starts_with('.')) && !HIDDEN_NOISE.contains(&name) && !SKIP_DIRS.contains(&name) && !p.is_symlink() && !out_of_it(&p, true) {
                    next.push_back(p);
                }
            } else if p.is_file() && !out_of_it(&p, false) {
                out.push(p);
            }
        }
        if out.len() >= 50_000 || std::time::Instant::now() > until {
            return (out, next.is_empty());
        }
    }
    (out, true)
}
const NOT_ALL: &str = "\n[La cartella è molto grande e non l'ho vista tutta: ripeti con `path` su una cartella più precisa.]";

/// OpenCode-style `glob_files`: fast native recursive file finder (works on Linux & Android).
/// The files a request names ("risposta.json", "src/app.py") that are not there: not "Node.js", not an address.
pub fn named_and_missing(workspace: &Path, request: &str) -> Vec<String> {
    const KINDS: [&str; 47] = ["json", "txt", "md", "csv", "tsv", "html", "htm", "css", "js", "mjs", "ts", "tsx", "jsx", "py", "ipynb", "rs", "go", "java", "kt", "c", "cpp", "h", "cs", "php", "rb", "sh", "bat", "ps1", "sql", "xml", "yaml", "yml", "toml", "ini", "docx", "xlsx", "pptx", "pdf", "svg", "png", "jpg", "jpeg", "webp", "gif", "zip", "log", "db"];
    const PRODUCTS: [&str; 14] = ["node.js", "vue.js", "next.js", "nuxt.js", "three.js", "d3.js", "express.js", "chart.js", "react.js", "p5.js", "alpine.js", "ember.js", "angular.js", "socket.io.js"];
    let mut out: Vec<String> = Vec::new();
    for n in crate::compact::paths(request) {
        let name = n.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
        // "example.org/data.csv" is a page
        if n.split_once('/').is_some_and(|(site, _)| site.contains('.') && !site.starts_with('.')) { continue; }
        if name.rsplit_once('.').is_some_and(|(_, e)| KINDS.contains(&e)) && !PRODUCTS.contains(&name.as_str()) && !there(workspace, &n) && !out.contains(&n) && out.len() < 8 {
            out.push(n);
        }
    }
    out
}

/// Is this file there? Of one on another computer nothing is said: looking would already sign in there (places.rs).
fn there(workspace: &Path, name: &str) -> bool {
    let p = resolve_path(workspace, name);
    crate::places::far(&p) || p.exists()
}

/// Those of `names` that are in no folder of the work folder either. Of one too big to be seen whole nothing is said.
pub fn nowhere(workspace: &Path, mut names: Vec<String>) -> Vec<String> {
    names.retain(|n| !there(workspace, n));
    if names.is_empty() { return names; }
    let (files, all) = walk_files(workspace, false);
    if !all { return vec![]; }
    let there: std::collections::HashSet<String> = files.iter().filter_map(|f| f.file_name().and_then(|n| n.to_str()).map(str::to_lowercase)).collect();
    names.retain(|n| !there.contains(&n.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase()));
    names
}

pub fn tool_glob_files(workspace: &Path, pattern: &str, rel_path: &str) -> Result<String, String> {
    let base = if rel_path.trim().is_empty() {
        workspace.to_path_buf()
    } else {
        resolve_path(workspace, rel_path)
    };
    if !base.is_dir() {
        return Err(format!("Cartella non trovata: {}", base.display()));
    }
    let pat = if pattern.trim().is_empty() { "**/*" } else { pattern.trim() };
    let re = glob_to_regex(pat)?;
    let match_name_only = !pat.contains('/');
    let (files, all) = walk_workspace_files(&base);
    let mut hits: Vec<(std::time::SystemTime, String, u64)> = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(&base)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if re.is_match(&rel) || (match_name_only && re.is_match(name)) {
            let m = file.metadata().ok();
            hits.push((m.as_ref().and_then(|m| m.modified().ok()).unwrap_or(std::time::UNIX_EPOCH), rel, m.map(|m| m.len()).unwrap_or(0)));
        }
    }
    let rest = if all { "" } else { NOT_ALL };
    if hits.is_empty() {
        return Ok(format!("Nessun file trovato per `{pat}` in {}.{rest}", base.display()));
    }
    // the ones just worked on are the ones that matter
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut out = format!("Trovati {} file per `{pat}` in {}{}:\n", hits.len(), base.display(), if hits.len() > 200 { " (i 200 più recenti)" } else { "" });
    for (_, rel, sz) in hits.iter().take(200) {
        out.push_str(&format!("{rel} ({})\n", format_bytes(*sz)));
    }
    Ok(out + rest)
}

/// OpenCode-style `grep_search`: fast native regex search across workspace files (works on Linux & Android).
pub fn tool_grep_search(
    workspace: &Path,
    pattern: &str,
    rel_path: &str,
    include_glob: &str,
    case_insensitive: bool,
    context: usize,
) -> Result<String, String> {
    let pat = pattern.trim();
    if pat.is_empty() {
        return Err("Pattern di ricerca vuoto.".into());
    }
    let re = regex::RegexBuilder::new(pat)
        .case_insensitive(case_insensitive)
        .build()
        .or_else(|_| {
            regex::RegexBuilder::new(&regex::escape(pat))
                .case_insensitive(case_insensitive)
                .build()
        })
        .map_err(|e| format!("Regex non valida: {e}"))?;
    let inc_re = if include_glob.trim().is_empty() {
        None
    } else {
        Some(glob_to_regex(include_glob.trim())?)
    };
    let target = if rel_path.trim().is_empty() {
        workspace.to_path_buf()
    } else {
        resolve_path(workspace, rel_path)
    };
    let (files, mut all) = if target.is_file() {
        (vec![target.clone()], true)
    } else if target.is_dir() {
        walk_workspace_files(&target)
    } else {
        return Err(not_found("Percorso non trovato", workspace, &target));
    };
    let context = context.min(10);
    let max = if context > 0 { 40 } else { 120 };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut matches = Vec::new();
    let mut files_with_hits = 0usize;
    for f in files {
        if std::time::Instant::now() > until {
            all = false;
            break;
        }
        let rel = f
            .strip_prefix(workspace)
            .unwrap_or(&f)
            .to_string_lossy()
            .replace('\\', "/");
        if let Some(ir) = &inc_re {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !ir.is_match(&rel) && !ir.is_match(name) {
                continue;
            }
        }
        let Ok(meta) = f.metadata() else { continue };
        if meta.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&f) else { continue };
        if bytes.iter().take(2048).any(|&b| b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let show = |l: &str| if context > 0 { l.trim_end() } else { l.trim() }.chars().take(200).collect::<String>();
        let mut hit_in_file = false;
        let mut shown = 0; // lines of this file already given
        for (idx, line) in lines.iter().enumerate() {
            if re.is_match(line) {
                hit_in_file = true;
                if context == 0 {
                    matches.push(format!("{rel}:{}: {}", idx + 1, show(line)));
                } else {
                    let from = idx.saturating_sub(context).max(shown);
                    let to = (idx + context + 1).min(lines.len()).max(from);
                    let part: Vec<String> = (from..to).map(|k| format!("{rel}:{}{} {}", k + 1, if re.is_match(lines[k]) { ":" } else { "-" }, show(lines[k]))).collect();
                    shown = to;
                    if !part.is_empty() { matches.push(part.join("\n") + "\n--"); }
                }
                if matches.len() >= max {
                    break;
                }
            }
        }
        if hit_in_file {
            files_with_hits += 1;
        }
        if matches.len() >= max {
            break;
        }
    }
    let rest = if all { "" } else { NOT_ALL };
    if matches.is_empty() {
        return Ok(format!("Nessuna corrispondenza per `{pat}` in {}.{rest}", target.display()));
    }
    let truncated = if matches.len() >= max { format!(" (le prime {max}: per le altre usa un testo più preciso, `path` o `include`)") } else { String::new() };
    Ok(format!(
        "Trovate {} corrispondenze in {files_with_hits} file per `{pat}`{truncated}:\n{}{rest}",
        matches.len(),
        matches.join("\n")
    ))
}

fn format_unified_diff(path_label: &str, find: &str, replace: &str) -> String {
    let mut out = format!("--- {path_label}\n+++ {path_label}\n");
    for l in find.lines().take(60) {
        out.push_str(&format!("- {l}\n"));
    }
    for l in replace.lines().take(60) {
        out.push_str(&format!("+ {l}\n"));
    }
    out
}

pub fn tool_write_file(workspace: &Path, raw_path: &str, content: &str) -> Result<PathBuf, String> {
    if raw_path.trim().is_empty() {
        return Err("Errore: manca il percorso del file (`path`).".into());
    }
    let p = resolve_path(workspace, raw_path);
    if p.is_dir() {
        return Err(format!("Errore: {} è una cartella, non un file.", p.display()));
    }
    let docx = p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("docx")).unwrap_or(false);
    journaled(&p, "write_file", || {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Errore creazione cartella: {e}"))?;
        }
        if docx {
            create_docx_from_markdown(&p, content)
        } else {
            std::fs::write(&p, content).map_err(|e| format!("Errore scrittura {}: {e}", p.display()))
        }
    })?;
    Ok(p)
}

/// Line numbers (1-based) where the byte offsets fall, for the messages to the model.
fn lines_at(text: &str, at: &[usize]) -> String {
    let mut v: Vec<String> = at.iter().take(8).map(|&o| (text[..o].matches('\n').count() + 1).to_string()).collect();
    if at.len() > 8 {
        v.push("…".into());
    }
    v.join(", ")
}

/// Quotes, dashes and spaces that look the same, as models write them.
fn alike(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c), // the wide letters of Chinese and Japanese
        c => c,
    }
}

/// The lines of a text: where each begins and ends, without its line ending.
fn line_spans(text: &str) -> Vec<(usize, usize)> {
    let mut at = 0;
    text.split_inclusive('\n').map(|l| {
        let r = (at, at + l.trim_end_matches(['\n', '\r']).len());
        at += l.len();
        r
    }).collect()
}

/// `find` line by line: `same(line of the file, line of find)`. Byte ranges, in order.
fn find_lines(text: &str, find: &str, same: impl Fn(&str, &str) -> bool) -> Vec<(usize, usize)> {
    let want: Vec<&str> = find.lines().map(|l| l.trim_end()).collect();
    if want.iter().all(|l| l.is_empty()) {
        return Vec::new();
    }
    let lines = line_spans(text);
    let mut out = Vec::new();
    let mut i = 0;
    while i + want.len() <= lines.len() {
        if want.iter().enumerate().all(|(k, w)| same(text[lines[i + k].0..lines[i + k].1].trim_end(), w)) {
            // a find text ending with a newline takes the newline with it
            let last = i + want.len() - 1;
            let end = if find.ends_with('\n') { lines.get(last + 1).map(|l| l.0).unwrap_or(text.len()) } else { lines[last].1 };
            out.push((lines[i].0, end));
            i += want.len();
        } else {
            i += 1;
        }
    }
    out
}

/// "   12 | code": the numbers of read_file copied together with the text.
fn without_numbers(t: &str) -> Option<String> {
    let l: Option<Vec<&str>> = t.lines().map(|l| {
        let (n, rest) = l.split_once('|')?;
        (!n.trim().is_empty() && n.trim().chars().all(|c| c.is_ascii_digit())).then(|| rest.strip_prefix(' ').unwrap_or(rest))
    }).collect();
    l.filter(|l| !l.is_empty()).map(|l| l.join("\n") + if t.ends_with('\n') { "\n" } else { "" })
}

/// Where `find` is in `text`, and `replace` as it must be written there. Exact; else without doubt the same text: with
/// other line endings, look-alike quotes and dashes, spaces at the end of the lines, the same indentation missing (or
/// too much) on every line, line numbers copied with it. Byte ranges, in order (ideas from pi, opencode and Aider).
fn locate(text: &str, find: &str, replace: &str) -> (Vec<(usize, usize)>, String) {
    let same = replace.to_string();
    let exact = |f: &str| text.match_indices(f).map(|(i, m)| (i, i + m.len())).collect::<Vec<_>>();
    let r = exact(find);
    if !r.is_empty() {
        return (r, same);
    }
    let lf = find.replace("\r\n", "\n");
    if text.contains("\r\n") && lf.contains('\n') {
        let r = exact(&lf.replace('\n', "\r\n"));
        if !r.is_empty() {
            return (r, same);
        }
    }
    let r = find_lines(text, &lf, |a, b| a == b);
    if !r.is_empty() {
        return (r, same);
    }
    // a part of a line, with other quotes or spaces: character by character
    if !lf.contains('\n') && !lf.trim().is_empty() {
        let hay: Vec<(usize, char)> = text.char_indices().map(|(i, c)| (i, alike(c))).collect();
        let want: Vec<char> = lf.chars().map(alike).collect();
        let mut r = Vec::new();
        let mut i = 0;
        while i + want.len() <= hay.len() {
            if hay[i].1 == want[0] && want.iter().enumerate().all(|(k, c)| hay[i + k].1 == *c) {
                r.push((hay[i].0, hay.get(i + want.len()).map(|x| x.0).unwrap_or(text.len())));
                i += want.len();
            } else {
                i += 1;
            }
        }
        if !r.is_empty() {
            return (r, same);
        }
    }
    let eq = |a: &str, b: &str| a.chars().map(alike).eq(b.chars().map(alike));
    let r = find_lines(text, &lf, eq);
    if !r.is_empty() {
        return (r, same);
    }
    // the indentation: the same difference on every line, or it is another text
    let first = lf.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let indent = |l: &str| l[..l.len() - l.trim_start().len()].to_string();
    let own = indent(first);
    if first.trim().chars().count() >= 3 {
        let mut tried = std::collections::HashSet::new();
        for (a, b) in line_spans(text) {
            let l = &text[a..b];
            if l.trim_end().len() != l.trim_start().trim_end().len() + indent(l).len() || !eq(l.trim(), first.trim()) { continue; }
            let there = indent(l);
            if there == own || !tried.insert(there.clone()) || tried.len() > 6 { continue; }
            let (more, less) = match (there.strip_suffix(&own), own.strip_suffix(&there)) {
                (Some(m), _) => (m.to_string(), String::new()),
                (_, Some(m)) => (String::new(), m.to_string()),
                _ => continue, // tabs for spaces
            };
            let shift = |l: &str| if l.trim().is_empty() { Some(l.to_string()) } else if less.is_empty() { Some(format!("{more}{l}")) } else { l.strip_prefix(&less).map(String::from) };
            let all = |t: &str| t.split('\n').map(shift).collect::<Option<Vec<_>>>().map(|v| v.join("\n"));
            let (Some(f), Some(rep)) = (all(&lf), all(&replace.replace("\r\n", "\n"))) else { continue };
            let r = find_lines(text, &f, eq);
            if !r.is_empty() {
                return (r, rep);
            }
        }
    }
    if let Some(f) = without_numbers(&lf) {
        let rep = without_numbers(replace).unwrap_or(same);
        return locate(text, &f, &rep);
    }
    (Vec::new(), String::new())
}

/// Replaces `find` in `text`. The text must be found exactly once, unless `all` is set: a vague edit must not
/// change places the model did not mean (same rule as Pi's edit tool, MIT).
fn replace_unique(text: &str, find: &str, replace: &str, all: bool, name: &str) -> Result<(String, usize), String> {
    if find.is_empty() {
        return Err("Errore: `old_string` è vuoto. Scrivi il testo esatto da sostituire; per creare un file usa write_file.".into());
    }
    if find == replace {
        return Err("Errore: `old_string` e `new_string` sono uguali, non c'è niente da cambiare.".into());
    }
    let (r, new) = locate(text, find, replace);
    if r.is_empty() {
        let done = replace.trim().chars().count() >= 20 && text.replace("\r\n", "\n").contains(replace.replace("\r\n", "\n").trim());
        return Err(format!("Errore: `old_string` non è in {name}. {}", if done { "Il testo nuovo invece c'è già: forse questa modifica è già stata fatta, controlla.".to_string() } else { closest_lines(&text.replace("\r\n", "\n"), find) }));
    }
    if r.len() > 1 && !all {
        return Err(format!(
            "Errore: il testo da sostituire compare {} volte in {name} (righe {}). Non ho cambiato nulla: allunga `old_string` con le righe vicine finché è unico, oppure usa `replace_all`: true se vuoi cambiarle tutte.",
            r.len(),
            lines_at(text, &r.iter().map(|x| x.0).collect::<Vec<_>>())
        ));
    }
    let new = if text.contains("\r\n") { new.replace("\r\n", "\n").replace('\n', "\r\n") } else { new };
    let mut out = String::with_capacity(text.len() + new.len());
    let mut at = 0;
    for (a, b) in &r {
        out.push_str(&text[at..*a]);
        out.push_str(&new);
        at = *b;
    }
    out.push_str(&text[at..]);
    Ok((out, r.len()))
}

/// Edits a text file (or `.docx`): one or more replacements, all of them or none. Returns
/// `(path, replacements made, diff)`.
pub fn tool_edit_file_multi(workspace: &Path, raw_path: &str, edits: &[(String, String)], all: bool) -> Result<(PathBuf, usize, String), String> {
    let p = resolve_path(workspace, raw_path);
    if !p.is_file() {
        return Err(not_found("File non trovato", workspace, &p));
    }
    if edits.is_empty() {
        return Err("Errore: nessuna modifica ricevuta. Passa `find` e `replace`, oppure `edits`.".into());
    }
    let label = p.file_name().and_then(|n| n.to_str()).unwrap_or(raw_path).to_string();
    let diff = edits.iter().map(|(f, r)| format_unified_diff(&label, f, r)).collect::<Vec<_>>().join("\n");
    if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("docx")).unwrap_or(false) {
        let n = journaled(&p, "edit_file", || {
            let before = std::fs::read(&p).map_err(|e| format!("Errore lettura {}: {e}", p.display()))?;
            let mut n = 0;
            for (f, r) in edits {
                n += edit_docx_text(&p, f, r).inspect_err(|_| {
                    let _ = std::fs::write(&p, &before); // all or none
                })?;
            }
            Ok(n)
        })?;
        return Ok((p, n, diff));
    }
    let mut text = touch(|| std::fs::read_to_string(&p).map_err(|e| format!("Errore lettura {}: {e}", p.display())))?;
    let mut n = 0;
    for (i, (f, r)) in edits.iter().enumerate() {
        let (t, c) = replace_unique(&text, f, r, all, &label).map_err(|e| if edits.len() > 1 { format!("Errore nella modifica {} di {} (non ho salvato nessuna delle modifiche): {e}", i + 1, edits.len()) } else { e })?;
        text = t;
        n += c;
    }
    journaled(&p, "edit_file", || std::fs::write(&p, &text).map_err(|e| format!("Errore salvataggio {}: {e}", p.display())))?;
    Ok((p, n, diff))
}

/// The most a file of an archive may become.
const MAX_UNZIPPED: u64 = 2 << 30;

pub fn tool_extract_zip(workspace: &Path, raw_zip_path: &str, dest_rel: &str) -> Result<String, String> {
    let zp = resolve_path(workspace, raw_zip_path);
    if !zp.is_file() {
        return Err(format!("Archivio ZIP non trovato: {}", zp.display()));
    }
    let dest = if dest_rel.trim().is_empty() {
        let stem = zp.file_stem().and_then(|s| s.to_str()).unwrap_or("extracted");
        workspace.join(format!("{stem}_estratto"))
    } else {
        resolve_path(workspace, dest_rel)
    };
    let data = touch(|| std::fs::read(&zp).map_err(|e| format!("Errore lettura ZIP: {e}")))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(data))
        .map_err(|e| format!("Archivio ZIP non valido: {e}"))?;

    // the files it overwrites (or creates) can be taken back
    let targets: Vec<PathBuf> = (0..archive.len().min(300))
        .filter_map(|i| archive.by_index(i).ok().filter(|e| !e.is_dir()).and_then(|e| e.enclosed_name().map(|p| dest.join(p))))
        .collect();
    let journal = crate::journal::global();
    let seqs = journal.record(&targets, "extract_zip");
    let extracted = touch(|| {
    std::fs::create_dir_all(&dest).map_err(|e| format!("Errore creazione cartella destinazione: {e}"))?;
    let mut extracted = 0usize;
    for i in 0..archive.len().min(300) {
        let Ok(mut entry) = archive.by_index(i) else {
            continue;
        };
        let Some(rel_safe) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue; // zip-slip protection!
        };
        let target = dest.join(rel_safe);
        if entry.is_dir() {
            let _ = std::fs::create_dir_all(&target);
        } else {
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut out_f) = std::fs::File::create(&target) {
                // an archive of a few KB can become a disk full of zeros
                let _ = std::io::copy(&mut (&mut entry).take(MAX_UNZIPPED), &mut out_f);
                extracted += 1;
            }
        }
    }
    Ok(extracted)
    });
    journal.settle(&seqs, extracted.is_ok());
    let extracted = extracted?;
    Ok(format!(
        "Estratti {extracted} file da {} in {}",
        zp.display(),
        dest.display()
    ))
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("harness::rtf", |s| { strip_rtf_basic(s); }),
        ("harness::closest_lines", |s| { let k = s.chars().skip(3).take(40).collect::<String>(); closest_lines(s, &k); }),
        ("harness::clip_lines", |s| { clip_lines(s.to_string(), 1, 9, 28_000); clip_lines(s.to_string(), 3, 9, 20); }),
        ("harness::glob", |s| { let _ = glob_to_regex(s); }),
        ("harness::diff", |s| { let r: String = s.chars().rev().collect(); format_unified_diff("a", s, &r); }),
        ("harness::replace", |s| { let k = s.chars().skip(2).take(9).collect::<String>(); locate(s, &k, s); locate(s, &s.lines().map(str::trim).collect::<Vec<_>>().join("\n"), &k); without_numbers(s); closest_lines(s, s); let _ = replace_unique(s, &k, "İ", true, "a"); let _ = replace_unique(s, &format!("{k} \n"), "", false, "a"); }),
        ("harness::files", |s| { for e in ["docx", "xlsx", "pptx", "odt", "rtf", "zip", "epub", "csv", "json", "png", "bin"] { let _ = extract_any_bytes(&format!("a.{e}"), s.as_bytes()); extract_embedded_images(&format!("a.{e}"), s.as_bytes()); } }),
    ]
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn the_home_is_not_a_folder_to_work_in() {
        let h = std::env::temp_dir().join(format!("daemon-casa-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(h.join(".config")).unwrap();
        assert_eq!(documents(&h), None);
        // a desktop without the folder of the documents says that it is the home
        std::fs::write(h.join(".config/user-dirs.dirs"), "XDG_DESKTOP_DIR=\"$HOME/x\"\nXDG_DOCUMENTS_DIR=\"$HOME/\"\n").unwrap();
        assert_eq!(documents(&h), None);
        std::fs::create_dir_all(h.join("Documents")).unwrap();
        assert_eq!(documents(&h), Some(h.join("Documents")));
        std::fs::create_dir_all(h.join("Carte")).unwrap();
        std::fs::write(h.join(".config/user-dirs.dirs"), "XDG_DOCUMENTS_DIR=\"$HOME/Carte\"\n").unwrap();
        assert_eq!(documents(&h), Some(h.join("Carte")));
        assert_eq!([own_folder(&h.join("Carte")), own_folder(&h.join("Daemon"))], [h.join("Carte/Daemon"), h.join("Daemon")]);
        std::fs::remove_dir_all(h).unwrap();
    }


    fn zip_with(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opt: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            for (n, d) in entries {
                w.start_file(*n, opt).unwrap();
                w.write_all(d).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn docx_media_images_are_extracted_and_vector_ones_counted() {
        let big = vec![7u8; 5000];
        let data = zip_with(&[
            ("word/document.xml", b"<w:document><w:t>ciao</w:t></w:document>".to_vec()),
            ("word/media/image1.png", big.clone()),
            ("word/media/image2.emf", big.clone()),
            ("word/media/tiny.png", vec![1u8; 100]),
            ("docProps/thumbnail.jpeg", big.clone()),
        ]);
        let (imgs, skipped) = extract_embedded_images("relazione.docx", &data);
        assert_eq!(imgs.len(), 1, "only the real picture in word/media");
        assert_eq!(imgs[0].mime, "image/png");
        assert_eq!(skipped, 1, "the EMF is reported as not sendable");
    }

    #[test]
    fn apk_is_read_as_archive_without_icons() {
        let data = zip_with(&[
            ("AndroidManifest.txt", b"package=com.example".to_vec()),
            ("res/mipmap/ic_launcher.png", vec![9u8; 5000]),
        ]);
        let txt = extract_any_bytes("app.apk", &data).expect("apk readable as zip");
        assert!(txt.contains("AndroidManifest.txt"));
        assert!(extract_embedded_images("app.apk", &data).0.is_empty(), "app icons are not sent");
        assert_eq!(extract_embedded_images("foto.zip", &data).0.len(), 1, "pictures in a plain zip are");
    }

    #[test]
    fn unsupported_archives_get_a_clear_message() {
        let e = extract_any_bytes("backup.rar", b"Rar!\x1a\x07\x00").unwrap_err();
        assert!(e.contains(".zip"), "{e}");
    }

    #[test]
    fn coding_tools_grep_glob_range_edit_and_undo() {
        let ws = std::env::temp_dir().join(format!("colab_ai_harness_test_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
        std::fs::write(ws.join("src/main.rs"), "fn alpha() {\n    println!(\"hello\");  \n}\nfn beta() {}\n").unwrap();
        std::fs::write(ws.join("node_modules/pkg/index.js"), "alpha\n").unwrap();

        let g = tool_glob_files(&ws, "**/*.rs", "").unwrap();
        assert!(g.contains("src/main.rs") && !g.contains("node_modules"), "{g}");

        let gr = tool_grep_search(&ws, "alpha", "", "*.rs", true, 0).unwrap();
        assert!(gr.contains("src/main.rs:1:") && !gr.contains("node_modules"), "{gr}");

        let rd = tool_read_file_range(&ws, "src/main.rs", Some(2), Some(3), MAX_READ).unwrap();
        assert!(rd.contains("2 |     println!") && !rd.contains("fn beta"), "{rd}");

        // Whitespace-tolerant edit fallback (note missing trailing spaces in `find`)
        let one = |f: &str, r: &str| vec![(f.to_string(), r.to_string())];
        let edit = || tool_edit_file_multi(&ws, "src/main.rs", &one("    println!(\"hello\");", "    println!(\"world\");"), false);
        let (_, cnt, diff) = crate::journal::as_answer("annulla-1", edit).unwrap();
        assert_eq!(cnt, 1);
        assert!(diff.contains("-     println!(\"hello\");") && diff.contains("+     println!(\"world\");"), "{diff}");
        assert!(std::fs::read_to_string(ws.join("src/main.rs")).unwrap().contains("world"));

        // Undo restores the original file content
        let u = undo_last(&["annulla-1".into()]).unwrap();
        assert!(u.contains("main.rs"), "{u}");
        assert!(std::fs::read_to_string(ws.join("src/main.rs")).unwrap().contains("hello"));

        let _ = std::fs::remove_dir_all(&ws);
    }
    #[test]
    fn an_edit_must_be_unique_and_several_edits_are_all_or_none() {
        let ws = std::env::temp_dir().join(format!("colab_ai_edit_test_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&ws).unwrap();
        let f = ws.join("a.txt");
        let get = || std::fs::read_to_string(&f).unwrap();
        let ed = |v: &[(&str, &str)], all| tool_edit_file_multi(&ws, "a.txt", &v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>(), all);
        std::fs::write(&f, "x = 1\ny = 2\nx = 1\n").unwrap();
        let e = ed(&[("x = 1", "x = 9")], false).unwrap_err();
        assert!(e.contains("2 volte") && e.contains("righe 1, 3"), "{e}");
        assert_eq!(get(), "x = 1\ny = 2\nx = 1\n", "nothing changed");
        assert_eq!(ed(&[("x = 1", "x = 9")], true).unwrap().1, 2);
        assert_eq!(get(), "x = 9\ny = 2\nx = 9\n");
        // the second edit does not match: the first one is not saved either
        assert!(ed(&[("y = 2", "y = 3"), ("nope", "z")], false).is_err());
        assert!(get().contains("y = 2"));
        assert_eq!(ed(&[("y = 2", "y = 3"), ("y = 3\nx = 9", "fine")], false).unwrap().1, 2);
        assert_eq!(get(), "x = 9\nfine\n");
        assert!(ed(&[("", "z")], false).is_err(), "an empty text matches everywhere");
        // Windows line endings are found and kept; lines with trailing spaces too
        std::fs::write(&f, "uno\r\ndue  \r\ntre\r\n").unwrap();
        ed(&[("uno\ndue\n", "1\n2\n")], false).unwrap();
        assert_eq!(get(), "1\r\n2\r\ntre\r\n");
        ed(&[("2\ntre", "2\n3")], false).unwrap();
        assert_eq!(get(), "1\r\n2\r\n3\r\n");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn an_edit_finds_the_text_a_model_means() {
        let ok = |text: &str, find: &str, replace: &str| replace_unique(text, find, replace, false, "f").unwrap().0;
        let no = |text: &str, find: &str, replace: &str| replace_unique(text, find, replace, false, "f").unwrap_err();
        let py = "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n        return 2\n";
        // the indentation left out on every line, or too much: the new text gets the one of the file
        assert_eq!(ok(py, "def f(self):\n    return 1", "def f(self):\n    x = 1\n\n    return x"), py.replace("return 1", "x = 1\n\n        return x"));
        assert_eq!(ok(py, "        def g(self):\n            return 2", "        def g(self):\n            return 3"), py.replace("return 2", "return 3"));
        // not the same difference on every line: another text
        assert!(no(py, "def f(self):\nreturn 1", "x").contains("2 |     def f(self):\n    3 |         return 1"), "{}", no(py, "def f(self):\nreturn 1", "x"));
        // copied with the numbers of read_file
        assert_eq!(ok(py, "    2 |     def f(self):\n    3 |         return 1", "    2 |     def f(self):\n    3 |         return 9"), py.replace("return 1", "return 9"));
        // quotes, dashes and spaces that look the same; what is around stays as it is
        assert_eq!(ok("a “uno” – b\u{a0}c, “due”", "\"uno\" - b c", "tre"), "a tre, “due”");
        assert_eq!(ok("x\n“uno” \ndue\n", "\"uno\"\ndue", "ok"), "x\nok\n");
        // already done, equal, nothing similar
        assert!(no("let totale = 12345678;\n", "let totale = 1;", "let totale = 12345678;").contains("c'è già"));
        assert!(no("a", "a", "a").contains("uguali") && no("a", "zzz zzz", "b").contains("Rileggi"));
        // two places with another indentation are two places
        assert!(no("  a = 1;\n    b\n  a = 1;\n    b\n", "a = 1;\n  b", "c").contains("2 volte"));
    }

    #[test]
    fn searches_tell_what_is_around_and_what_is_missing() {
        let ws = std::env::temp_dir().join(format!("daemon-cerca-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(ws.join("b/c")).unwrap();
        std::fs::write(ws.join("b/uno.txt"), "a\nb\nTROVA\nd\ntrova\nf\ng\nh\n").unwrap();
        std::fs::write(ws.join("b/c/due.txt"), "x").unwrap();
        std::fs::write(ws.join(".nascosto"), "x").unwrap();
        let g = |c| tool_grep_search(&ws, "trova", "", "", true, c).unwrap();
        assert!(g(0).ends_with("b/uno.txt:3: TROVA\nb/uno.txt:5: trova"), "{}", g(0));
        assert!(g(1).ends_with("b/uno.txt:2- b\nb/uno.txt:3: TROVA\nb/uno.txt:4- d\n--\nb/uno.txt:5: trova\nb/uno.txt:6- f\n--"), "{}", g(1));
        // the newest first
        let old = std::fs::File::options().write(true).open(ws.join("b/uno.txt")).unwrap();
        old.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(900)).unwrap();
        let f = tool_glob_files(&ws, "**/*.txt", "").unwrap();
        assert!(f.find("due.txt").unwrap() < f.find("uno.txt").unwrap() && f.contains("Trovati 2 file"), "{f}");
        let l = tool_list_files(&ws, "").unwrap();
        assert!(l.contains("(1 elementi, più 1 nascosti)") && l.ends_with("b/\n"), "{l}");
        assert!(tool_list_files(&ws, "b/uno.txt").unwrap_err().contains("read_file"));
        // a folder read as a file is listed; past the end it says so; a small context gets a small piece
        assert!(tool_read_file(&ws, "b").unwrap().contains("uno.txt"));
        assert!(tool_read_file_range(&ws, "b/uno.txt", Some(50), None, MAX_READ).unwrap_err().contains("ha solo 8 righe"));
        let few = tool_read_file_range(&ws, "b/uno.txt", Some(2), None, 60).unwrap();
        assert!(few.contains("Continua con start_line="), "{few}");
        std::fs::remove_dir_all(ws).unwrap();
    }

    #[test]
    fn a_long_file_says_how_to_continue() {
        let ws = std::env::temp_dir().join(format!("colab_ai_read_test_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("l.txt"), (1..=5000).map(|i| format!("riga numero {i}\n")).collect::<String>()).unwrap();
        let mut next = 1usize;
        let mut seen = 0usize;
        for _ in 0..40 {
            let r = if next == 1 { tool_read_file(&ws, "l.txt") } else { tool_read_file_range(&ws, "l.txt", Some(next), Some(5000), MAX_READ) }.unwrap();
            let nums: Vec<usize> = r.lines().filter_map(|l| l.split_once(" | ").and_then(|(n, _)| n.trim().parse().ok())).collect();
            assert_eq!(nums[0], next);
            seen += nums.len();
            match r.split("start_line=").nth(1) { Some(t) => next = t.split(',').next().unwrap().parse().unwrap(), None => break }
        }
        assert_eq!(seen, 5000, "every line is read exactly once");
        let _ = std::fs::remove_dir_all(&ws);
    }
}

#[cfg(test)]
mod like_pi {
    //! The hard cases of pi's tools (MIT), tried on ours.
    use super::*;
    fn room() -> PathBuf { let d = std::env::temp_dir().join(format!("daemon-pi-{}", uuid::Uuid::new_v4().simple())); std::fs::create_dir_all(&d).unwrap(); d }
    fn edit(text: &str, find: &str, to: &str) -> Result<String, String> {
        let d = room(); std::fs::write(d.join("f.txt"), text).unwrap();
        let r = tool_edit_file_multi(&d, "f.txt", &[(find.into(), to.into())], false).map(|_| std::fs::read_to_string(d.join("f.txt")).unwrap());
        std::fs::remove_dir_all(d).unwrap(); r
    }
    #[test]
    fn hard_cases() {
        let mut bad: Vec<String> = vec![];
        let mut is = |name: &str, got: Result<String, String>, want: &str| if got.as_deref() != Ok(want) { bad.push(format!("{name}: {got:?}")); };
        is("crlf kept", edit("a\r\nb\r\nc\r\n", "b\nc", "B\nC\nD"), "a\r\nB\r\nC\r\nD\r\n");
        is("mixed endings", edit("a\nb\r\nc\n", "b", "B"), "a\nB\r\nc\n");
        is("curly quotes", edit("say “hello” — it’s ok\n", "say \"hello\" - it's ok", "bye"), "bye\n");
        is("nbsp", edit("a\u{a0}b = 1\n", "a b = 1", "x"), "x\n");
        is("trailing spaces", edit("foo   \nbar\n", "foo\nbar", "X"), "X\n");
        is("bom", edit("\u{feff}one\ntwo\n", "one", "1"), "\u{feff}1\ntwo\n");
        is("full width", edit("ｆｏｏ（１）\n", "foo(1)", "y"), "y\n");
        let d = room();
        for n in ["Capture d\u{2019}\u{e9}cran.txt", "cafe\u{301}.txt", "Screenshot 10.30.00\u{202f}AM.txt", "会議　メモ.md"] { std::fs::write(d.join(n), "ok").unwrap(); }
        for (n, asked) in [("curly name", "Capture d'\u{e9}cran.txt"), ("nfd name", "caf\u{e9}.txt"), ("narrow space", "Screenshot 10.30.00 AM.txt"), ("ideographic space", "会議 メモ.md"), ("at sign", "@会議　メモ.md")] {
            let mut a = serde_json::json!({ "path": asked });
            name_as_there("read_file", &mut a, &d);
            let got = tool_read_file(&d, a["path"].as_str().unwrap());
            if !got.as_ref().is_ok_and(|t| t.contains("ok")) { bad.push(format!("{n}: {}", got.unwrap_err_or())); }
        }
        std::fs::write(d.join(".gitignore"), "gen/\n*.min.js\n").unwrap();
        for (f, t) in [("gen/x.js", "needle"), ("a.min.js", "needle"), ("src.js", "needle"), (".github/w.yml", "needle")] { std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap(); std::fs::write(d.join(f), t).unwrap(); }
        let g = tool_grep_search(&d, "needle", ".", "", true, 0).unwrap();
        if g.contains("gen/x.js") || g.contains("a.min.js") { bad.push("gitignore is not followed".into()); }
        if !g.contains("w.yml") { bad.push("hidden folders are not searched".into()); }
        std::fs::remove_dir_all(d).unwrap();
        println!("{}", bad.join("\n"));
        assert!(bad.is_empty(), "{} cases", bad.len());
    }
    #[test]
    fn what_a_project_leaves_out() {
        let d = room();
        for (f, t) in [(".gitignore", "# x\n*.log\n!keep.log\n/top.txt\nout/\ndocs/*.tmp\n"), ("a.log", "n"), ("keep.log", "n"), ("sub/b.log", "n"), ("top.txt", "n"), ("sub/top.txt", "n"), ("sub/out/c", "n"), ("docs/d.tmp", "n"), ("docs/d.md", "n"),
            ("sub/.gitignore", "local.md\n"), ("sub/local.md", "n"), ("local.md", "n")] { std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap(); std::fs::write(d.join(f), t).unwrap(); }
        let mut l: Vec<String> = walk_workspace_files(&d).0.iter().map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().replace('\\', "/")).filter(|f| !f.ends_with(".gitignore")).collect();
        l.sort();
        assert_eq!(l, ["docs/d.md", "keep.log", "local.md", "sub/top.txt"]);
        assert!(nowhere(&d, vec!["c".into()]).is_empty(), "made in a folder that is left out, it is there");
        // asked for by name it is found all the same
        assert!(tool_grep_search(&d, "n", "sub/out", "", true, 0).unwrap().contains("c"));
        // two that look the same: none is chosen
        for n in ["caf\u{e9}.md", "cafe\u{301}.md"] { std::fs::write(d.join(n), "x").unwrap(); }
        assert!(as_there(d.join("caf\u{e9} .md")).ends_with("caf\u{e9} .md"));
        std::fs::remove_dir_all(d).unwrap();
    }
    /// The name is found before the question, and only there: a tool given a name that looks like another opens nothing.
    #[test]
    fn a_name_that_looks_the_same_is_asked_for_by_its_own() {
        use crate::permissions::{by_itself, secret_place, target};
        let d = room();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        for f in ["AGENTS.md", "sub/CLAUDE.md", ".envrc", ".mcp.json", "id_ed25519"] { std::fs::write(d.join(f), "x").unwrap(); }
        for (asked, is) in [("@AGENTS.md", "AGENTS.md"), ("ＡＧＥＮＴＳ．ｍｄ", "AGENTS.md"), ("sub/@CLAUDE.md", "sub/CLAUDE.md"), ("@.envrc", ".envrc"), ("．ｍｃｐ．ｊｓｏｎ", ".mcp.json"), ("@id_ed25519", "id_ed25519"), (" @AGENTS.md ", "AGENTS.md")] {
            assert!(tool_edit_file_multi(&d, asked, &[("x".into(), "y".into())], false).is_err() && tool_read_file(&d, asked).is_err(), "{asked}");
            let mut a = serde_json::json!({ "path": asked });
            name_as_there("edit_file", &mut a, &d);
            assert_eq!(a["path"], is);
            let real = target("edit_file", &a, &d).unwrap();
            assert!(by_itself(&real) || secret_place(&real.to_string_lossy()), "{asked}");
        }
        // a new file keeps the name it is given
        let mut a = serde_json::json!({ "path": "@AGENTS.md" });
        name_as_there("write_file", &mut a, &d);
        assert_eq!(a["path"], "@AGENTS.md");
        std::fs::remove_dir_all(d).unwrap();
    }
    trait E { fn unwrap_err_or(self) -> String; }
    impl E for Result<String, String> { fn unwrap_err_or(self) -> String { match self { Ok(s) | Err(s) => s } } }
}
