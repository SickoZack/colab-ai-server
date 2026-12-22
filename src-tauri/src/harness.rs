use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

pub fn default_workspace_dir(data_dir: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let home_p = PathBuf::from(&home);
            if let Ok(xdg) = std::fs::read_to_string(home_p.join(".config/user-dirs.dirs")) {
                if let Some(line) = xdg.lines().find(|l| l.starts_with("XDG_DOCUMENTS_DIR=")) {
                    let dir = PathBuf::from(
                        line.trim_start_matches("XDG_DOCUMENTS_DIR=")
                            .trim_matches('"')
                            .replace("$HOME", &home),
                    );
                    if dir.is_dir() {
                        return dir;
                    }
                }
            }
            for sub in ["Documenti", "Documents"] {
                let docs = home_p.join(sub);
                if docs.is_dir() {
                    return docs;
                }
            }
            return home_p;
        }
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
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        p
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
                    let n = f.name().to_string();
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
                    let n = f.name().to_string();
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
                    let n = f.name().to_string();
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

pub fn extract_pdf_bytes_linux(doc_name: &str, data: &[u8]) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let tmp = std::env::temp_dir().join(format!("colab_pdf_{}.pdf", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, data).map_err(|e| format!("Errore scrittura temporanea PDF: {e}"))?;
        let res = std::process::Command::new("pdftotext")
            .arg(&tmp)
            .arg("-")
            .output();
        let _ = std::fs::remove_file(&tmp);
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
    #[cfg(windows)]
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
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (doc_name, data);
        Err("Estrazione testo PDF non disponibile su Android (convertilo in .docx/.txt o fai uno screenshot delle pagine).".into())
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
        let fname = file.name().to_string();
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
        let limit = (sz.min(256 * 1024)) as u64;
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
        .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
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
        let mut buf = Vec::with_capacity(f.size() as usize);
        if f.read_to_end(&mut buf).is_ok() {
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
        "pdf" => extract_pdf_bytes_linux(name, data),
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

        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("Errore lettura voce .docx: {e}"))?;
            let name = entry.name().to_string();
            if entry.is_dir() {
                continue;
            }
            let mut content = Vec::new();
            entry
                .read_to_end(&mut content)
                .map_err(|e| format!("Errore lettura {name}: {e}"))?;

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

fn not_found(kind: &str, workspace: &Path, p: &Path) -> String {
    let sim = similar_paths(workspace, p);
    if sim.is_empty() {
        format!("{kind}: {}. Controlla il percorso con list_files o glob_files.", p.display())
    } else {
        format!("{kind}: {}. File con un nome simile: {}.", p.display(), sim.join(", "))
    }
}

/// When `find` is not in the file: the lines that look most like its first line, so the agent copies the
/// real text (spaces, quotes) instead of trying again with the same wrong one.
pub fn closest_lines(text: &str, find: &str) -> String {
    let first = find.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if first.is_empty() {
        return String::new();
    }
    let words: Vec<String> = first.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| w.len() >= 3).map(|w| w.to_lowercase()).collect();
    if words.is_empty() {
        return String::new();
    }
    let mut scored: Vec<(usize, usize, &str)> = text
        .lines()
        .enumerate()
        .map(|(i, l)| {
            let low = l.to_lowercase();
            (words.iter().filter(|w| low.contains(w.as_str())).count(), i + 1, l)
        })
        .filter(|(n, _, _)| *n * 2 >= words.len().max(1))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let best: Vec<String> = scored.iter().take(3).map(|(_, n, l)| format!("  riga {n}: {}", l.chars().take(200).collect::<String>())).collect();
    if best.is_empty() { String::new() } else { format!(" Righe più simili nel file (copia il testo esatto, poi riprova):\n{}", best.join("\n")) }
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
    let dir = resolve_path(workspace, rel_path);
    if !dir.is_dir() {
        return Err(format!("Cartella non trovata: {}", dir.display()));
    }
    let mut entries: Vec<(bool, String, u64)> = Vec::new();
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("Errore lettura cartella: {e}"))?;
    for entry in rd.flatten().take(200) {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let meta = entry.metadata().ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let sz = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        entries.push((is_dir, name, sz));
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));

    let mut out = format!("Contenuto di {} ({} elementi):\n", dir.display(), entries.len());
    for (is_dir, name, sz) in entries {
        if is_dir {
            out.push_str(&format!("📁 {name}/\n"));
        } else {
            out.push_str(&format!("📄 {name} ({})\n", format_bytes(sz)));
        }
    }
    Ok(out)
}

pub fn tool_read_file(workspace: &Path, raw_path: &str) -> Result<String, String> {
    tool_read_file_range(workspace, raw_path, None, None)
}

/// Reads a file; for plain text/code supports 1-based inclusive `start_line`/`end_line` with line numbers
/// (OpenCode-style surgical reading to save context tokens on large files).
pub fn tool_read_file_range(
    workspace: &Path,
    raw_path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String, String> {
    let p = resolve_path(workspace, raw_path);
    if !p.is_file() {
        return Err(not_found("File non trovato", workspace, &p));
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
        let s = start_line.unwrap_or(1).max(1).min(total);
        let e = end_line.unwrap_or((s + 249).min(total)).max(s).min(total);
        let mut out = format!("=== {} (righe {s}-{e} di {total}) ===\n", p.display());
        for idx in (s - 1)..e {
            out.push_str(&format!("{:>5} | {}\n", idx + 1, lines[idx]));
        }
        if out.chars().count() > 28_000 {
            let clipped: String = out.chars().take(28_000).collect();
            return Ok(format!("{clipped}\n...[troncato]"));
        }
        return Ok(out);
    }
    extract_any_bytes(name, &data)
}

// ---------------------------------------------------------------- OpenCode-style Undo Stack & Code Tools

#[derive(Clone)]
struct UndoSnapshot {
    path: PathBuf,
    prev_bytes: Option<Vec<u8>>,
    action: String,
}

static UNDO_STACK: std::sync::OnceLock<std::sync::Mutex<Vec<UndoSnapshot>>> = std::sync::OnceLock::new();

fn undo_stack() -> &'static std::sync::Mutex<Vec<UndoSnapshot>> {
    UNDO_STACK.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn push_undo_snapshot(path: &Path, action: &str) {
    let prev_bytes = if path.is_file() {
        match std::fs::metadata(path) {
            Ok(m) if m.len() <= 5 * 1024 * 1024 => std::fs::read(path).ok(),
            _ => None,
        }
    } else {
        None
    };
    let mut g = undo_stack().lock().unwrap();
    g.push(UndoSnapshot {
        path: path.to_path_buf(),
        prev_bytes,
        action: action.to_string(),
    });
    if g.len() > 30 {
        g.remove(0);
    }
}

pub fn undo_count() -> usize {
    undo_stack().lock().unwrap().len()
}

pub fn tool_undo_last() -> Result<String, String> {
    tool_undo_last_in(None)
}

pub fn tool_undo_last_in(workspace: Option<&Path>) -> Result<String, String> {
    let snap = {
        let mut stack = undo_stack().lock().unwrap();
        let idx = match workspace {
            Some(ws) => {
                let canon_ws = std::fs::canonicalize(ws).unwrap_or_else(|_| ws.to_path_buf());
                stack.iter().rposition(|s| {
                    let sp = std::fs::canonicalize(&s.path).unwrap_or_else(|_| s.path.clone());
                    sp.starts_with(&canon_ws) || s.path.starts_with(ws)
                })
            }
            None => stack.len().checked_sub(1),
        };
        idx.map(|i| stack.remove(i))
    }
    .ok_or_else(|| "Nessuna modifica recente dell'agente da annullare.".to_string())?;
    let name = snap.path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    match snap.prev_bytes {
        Some(bytes) => {
            if let Some(parent) = snap.path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&snap.path, bytes)
                .map_err(|e| format!("Impossibile ripristinare {}: {e}", snap.path.display()))?;
            Ok(format!("Ripristinato {name} (annullato: {}).", snap.action))
        }
        None => {
            if snap.path.exists() {
                std::fs::remove_file(&snap.path)
                    .map_err(|e| format!("Impossibile rimuovere {}: {e}", snap.path.display()))?;
            }
            Ok(format!("Rimosso il file appena creato {name} (annullato: {}).", snap.action))
        }
    }
}

const SKIP_DIRS: &[&str] = &[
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

fn walk_workspace_files(root: &Path, max_files: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for p in children {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name) {
                    stack.push(p);
                }
            } else if p.is_file() {
                out.push(p);
                if out.len() >= max_files {
                    return out;
                }
            }
        }
    }
    out
}

/// OpenCode-style `glob_files`: fast native recursive file finder (works on Linux & Android).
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
    let mut hits: Vec<(String, u64)> = Vec::new();
    for file in walk_workspace_files(&base, 8000) {
        let rel = file
            .strip_prefix(&base)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if re.is_match(&rel) || (match_name_only && re.is_match(name)) {
            let sz = file.metadata().map(|m| m.len()).unwrap_or(0);
            hits.push((rel, sz));
            if hits.len() >= 200 {
                break;
            }
        }
    }
    hits.sort_by(|a, b| a.0.cmp(&b.0));
    if hits.is_empty() {
        return Ok(format!("Nessun file trovato per `{pat}` in {}.", base.display()));
    }
    let mut out = format!("Trovati {} file per `{pat}` in {}:\n", hits.len(), base.display());
    for (rel, sz) in hits {
        out.push_str(&format!("- {rel} ({})\n", format_bytes(sz)));
    }
    Ok(out)
}

/// OpenCode-style `grep_search`: fast native regex search across workspace files (works on Linux & Android).
pub fn tool_grep_search(
    workspace: &Path,
    pattern: &str,
    rel_path: &str,
    include_glob: &str,
    case_insensitive: bool,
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
    let files = if target.is_file() {
        vec![target.clone()]
    } else if target.is_dir() {
        walk_workspace_files(&target, 6000)
    } else {
        return Err(not_found("Percorso non trovato", workspace, &target));
    };
    let mut matches = Vec::new();
    let mut files_with_hits = 0usize;
    for f in files {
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
        let mut hit_in_file = false;
        for (idx, line) in text.lines().enumerate() {
            if re.is_match(line) {
                hit_in_file = true;
                let snippet: String = line.trim().chars().take(180).collect();
                matches.push(format!("{rel}:{}: {snippet}", idx + 1));
                if matches.len() >= 120 {
                    break;
                }
            }
        }
        if hit_in_file {
            files_with_hits += 1;
        }
        if matches.len() >= 120 {
            break;
        }
    }
    if matches.is_empty() {
        return Ok(format!("Nessuna corrispondenza per `{pat}` in {}.", target.display()));
    }
    let truncated = if matches.len() >= 120 { " (prime 120 corrispondenze)" } else { "" };
    Ok(format!(
        "Trovate {} corrispondenze in {files_with_hits} file per `{pat}`{truncated}:\n{}",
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
    let p = resolve_path(workspace, raw_path);
    push_undo_snapshot(&p, "write_file");
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "docx" {
        create_docx_from_markdown(&p, content)?;
    } else {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Errore creazione cartella: {e}"))?;
        }
        std::fs::write(&p, content).map_err(|e| format!("Errore scrittura {}: {e}", p.display()))?;
    }
    Ok(p)
}

/// Edits a file (or `.docx`) with exact matching plus trailing-whitespace/CRLF fallback (OpenCode-style),
/// pushes an automatic undo snapshot, and returns `(saved_path, replacement_count, diff_preview)`.
pub fn tool_edit_file_diff(
    workspace: &Path,
    raw_path: &str,
    find: &str,
    replace: &str,
) -> Result<(PathBuf, usize, String), String> {
    let p = resolve_path(workspace, raw_path);
    if !p.is_file() {
        return Err(not_found("File non trovato", workspace, &p));
    }
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let label = p.file_name().and_then(|n| n.to_str()).unwrap_or(raw_path);
    let diff = format_unified_diff(label, find, replace);
    if ext == "docx" {
        push_undo_snapshot(&p, "edit_file");
        let count = edit_docx_text(&p, find, replace)?;
        return Ok((p, count, diff));
    }
    let orig = std::fs::read_to_string(&p).map_err(|e| format!("Errore lettura {}: {e}", p.display()))?;
    let count = orig.matches(find).count();
    let updated = if count > 0 {
        orig.replace(find, replace)
    } else {
        // Fallback: line-trimmed / CRLF-normalized match (handles minor whitespace mismatches)
        let norm_orig = orig.replace("\r\n", "\n");
        let norm_find = find.replace("\r\n", "\n");
        let orig_lines: Vec<&str> = norm_orig.lines().collect();
        let find_lines: Vec<&str> = norm_find.lines().collect();
        if find_lines.is_empty() || find_lines.len() > orig_lines.len() {
            return Err(format!("Testo `{find}` non trovato in {}.{}", p.display(), closest_lines(&norm_orig, find)));
        }
        let mut found_at = None;
        for i in 0..=(orig_lines.len() - find_lines.len()) {
            let ok = find_lines
                .iter()
                .enumerate()
                .all(|(j, fl)| orig_lines[i + j].trim_end() == fl.trim_end());
            if ok {
                found_at = Some(i);
                break;
            }
        }
        let Some(pos) = found_at else {
            return Err(format!("Testo `{find}` non trovato in {}.{}", p.display(), closest_lines(&norm_orig, find)));
        };
        let norm_replace = replace.replace("\r\n", "\n");
        let mut rebuilt = Vec::with_capacity(orig_lines.len());
        rebuilt.extend_from_slice(&orig_lines[..pos]);
        for rl in norm_replace.lines() {
            rebuilt.push(rl);
        }
        rebuilt.extend_from_slice(&orig_lines[pos + find_lines.len()..]);
        let mut s = rebuilt.join("\n");
        if norm_orig.ends_with('\n') {
            s.push('\n');
        }
        // a Windows file keeps its line endings
        if orig.contains("\r\n") { s.replace('\n', "\r\n") } else { s }
    };
    let final_count = if count > 0 { count } else { 1 };
    push_undo_snapshot(&p, "edit_file");
    std::fs::write(&p, updated).map_err(|e| format!("Errore salvataggio {}: {e}", p.display()))?;
    Ok((p, final_count, diff))
}

pub fn tool_edit_file(
    workspace: &Path,
    raw_path: &str,
    find: &str,
    replace: &str,
) -> Result<(PathBuf, usize), String> {
    let (p, c, _) = tool_edit_file_diff(workspace, raw_path, find, replace)?;
    Ok((p, c))
}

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
    std::fs::create_dir_all(&dest).map_err(|e| format!("Errore creazione cartella destinazione: {e}"))?;

    let data = std::fs::read(&zp).map_err(|e| format!("Errore lettura ZIP: {e}"))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(data))
        .map_err(|e| format!("Archivio ZIP non valido: {e}"))?;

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
                let _ = std::io::copy(&mut entry, &mut out_f);
                extracted += 1;
            }
        }
    }
    Ok(format!(
        "Estratti {extracted} file da {} in {}",
        zp.display(),
        dest.display()
    ))
}

/// The shell of this PC: bash on Linux, PowerShell on Windows (UTF-8 output, no console window).
#[cfg(target_os = "linux")]
fn shell_command(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("bash");
    c.args(["-lc", command]);
    c
}

#[cfg(windows)]
fn shell_command(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("powershell.exe");
    let script = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8; $ProgressPreference='SilentlyContinue'\n{command}\n$__ok=$?; if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; if (-not $__ok) {{ exit 1 }}"
    );
    c.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script]);
    c.creation_flags(crate::CREATE_NO_WINDOW);
    c
}

pub async fn tool_run_shell(workspace: &Path, command: &str) -> Result<String, String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        let child = shell_command(command)
            .current_dir(workspace)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true) // on timeout the process is killed instead of running forever
            .spawn()
            .map_err(|e| format!("Errore avvio shell: {e}"))?;
        let res = tokio::time::timeout(std::time::Duration::from_secs(60), child.wait_with_output())
            .await
            .map_err(|_| "Timeout comando shell (60s): processo terminato.".to_string())?
            .map_err(|e| format!("Errore esecuzione shell: {e}"))?;

        let code = res.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&res.stdout);
        let stderr = String::from_utf8_lossy(&res.stderr);
        let mut combined = format!("Exit code: {code}\n");
        if !stdout.trim().is_empty() {
            combined.push_str("--- stdout ---\n");
            combined.push_str(&stdout);
            combined.push('\n');
        }
        if !stderr.trim().is_empty() {
            combined.push_str("--- stderr ---\n");
            combined.push_str(&stderr);
            combined.push('\n');
        }
        let clipped: String = combined.chars().take(8000).collect();
        Ok(clipped)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (workspace, command);
        Err("Il tool `run_shell` è disponibile solo sul computer; su Android usa `list_files`, `read_file`, `write_file`, `edit_file`, `extract_zip`, `web_search` e `fetch_url`.".into())
    }
}


#[cfg(test)]
mod attachment_tests {
    #[cfg(windows)]
    #[tokio::test]
    async fn powershell_output_and_exit_code() {
        let ws = std::env::temp_dir();
        let r = super::tool_run_shell(&ws, "Write-Output 'perché \"no\" €'").await.unwrap();
        assert!(r.starts_with("Exit code: 0") && r.contains("perché \"no\" €"), "{r}");
        let r = super::tool_run_shell(&ws, "cmd /c exit 3").await.unwrap();
        assert!(r.starts_with("Exit code: 3"), "{r}");
        let r = super::tool_run_shell(&ws, "Get-Item non-esiste-davvero").await.unwrap();
        assert!(r.starts_with("Exit code: 1") && r.contains("stderr"), "{r}");
    }

    use super::*;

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

        let gr = tool_grep_search(&ws, "alpha", "", "*.rs", true).unwrap();
        assert!(gr.contains("src/main.rs:1:") && !gr.contains("node_modules"), "{gr}");

        let rd = tool_read_file_range(&ws, "src/main.rs", Some(2), Some(3)).unwrap();
        assert!(rd.contains("2 |     println!") && !rd.contains("fn beta"), "{rd}");

        // Whitespace-tolerant edit fallback (note missing trailing spaces in `find`)
        let (_, cnt, diff) = tool_edit_file_diff(&ws, "src/main.rs", "    println!(\"hello\");", "    println!(\"world\");").unwrap();
        assert_eq!(cnt, 1);
        assert!(diff.contains("-     println!(\"hello\");") && diff.contains("+     println!(\"world\");"), "{diff}");
        assert!(std::fs::read_to_string(ws.join("src/main.rs")).unwrap().contains("world"));

        // Undo restores the original file content
        let u = tool_undo_last_in(Some(&ws)).unwrap();
        assert!(u.contains("main.rs"), "{u}");
        assert!(std::fs::read_to_string(ws.join("src/main.rs")).unwrap().contains("hello"));

        let _ = std::fs::remove_dir_all(&ws);
    }
}
