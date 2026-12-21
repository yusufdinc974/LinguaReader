// EPUB books: a zip of XHTML chapters in the order of the OPF "spine". Each
// chapter is turned into plain blocks (headings and paragraphs) for the native
// text view. Only text is kept: no scripts, styles or remote content.

use std::collections::HashMap;
use std::io::Read;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Heading(u8),
    Para,
    Quote,
    Item,
    /// A picture; `text` is its zip path
    Image,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: Kind,
    pub text: String,
}

pub struct Book {
    pub title: String,
    pub language: String,
    pub chapters: Vec<String>,
    /// The book's table of contents: title and chapter.
    pub toc: Vec<(String, usize)>,
    /// The cover picture's path in the book, if it says.
    pub cover: Option<String>,
    zip: zip::ZipArchive<std::fs::File>,
}

// ---------- a small, forgiving tag scanner ----------

#[derive(Debug)]
pub enum Tok<'a> {
    Open(String, &'a str, bool),
    Close(String),
    Text(&'a str),
}

/// Splits markup into tags and text. Comments, CDATA and processing instructions are skipped.
pub fn scan(src: &str) -> Vec<Tok<'_>> {
    let mut out = Vec::new();
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'<' {
            if src[i..].starts_with("<!--") {
                i = src[i..].find("-->").map(|e| i + e + 3).unwrap_or(b.len());
                continue;
            }
            if src[i..].starts_with("<![CDATA[") {
                let end = src[i..].find("]]>").map(|e| i + e).unwrap_or(b.len());
                out.push(Tok::Text(&src[i + 9..end]));
                i = (end + 3).min(b.len());
                continue;
            }
            let Some(e) = src[i..].find('>') else { break };
            let tag = &src[i + 1..i + e];
            i += e + 1;
            if tag.starts_with('?') || tag.starts_with('!') {
                continue;
            }
            if let Some(name) = tag.strip_prefix('/') {
                out.push(Tok::Close(local(name.trim())));
            } else {
                let self_closing = tag.ends_with('/');
                let tag = tag.trim_end_matches('/');
                let (name, attrs) = tag.split_once(|c: char| c.is_whitespace()).unwrap_or((tag, ""));
                out.push(Tok::Open(local(name), attrs, self_closing));
            }
        } else {
            let end = src[i..].find('<').map(|e| i + e).unwrap_or(b.len());
            out.push(Tok::Text(&src[i..end]));
            i = end;
        }
    }
    out
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase()
}

pub fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs;
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim();
        let key = key.rsplit(|c: char| c.is_whitespace()).next().unwrap_or(key);
        let after = rest[eq + 1..].trim_start();
        let (val, next) = match after.chars().next() {
            Some(q @ ('"' | '\'')) => match after[1..].find(q) {
                Some(e) => (&after[1..1 + e], &after[e + 2..]),
                None => (&after[1..], ""),
            },
            _ => {
                let e = after.find(char::is_whitespace).unwrap_or(after.len());
                (&after[..e], &after[e..])
            }
        };
        if local(key) == name {
            return Some(decode(val));
        }
        rest = next;
    }
    None
}

/// Decodes character references (&amp; &#233; &#xE9; and the common named ones).
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('&') {
        out.push_str(&rest[..a]);
        rest = &rest[a..];
        let Some(semi) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..semi];
        let ch = if let Some(n) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
            u32::from_str_radix(n, 16).ok().and_then(char::from_u32)
        } else if let Some(n) = ent.strip_prefix('#') {
            n.parse().ok().and_then(char::from_u32)
        } else {
            Some(match ent {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                "shy" => '\u{ad}',
                "mdash" => '—',
                "ndash" => '–',
                "hellip" => '…',
                "lsquo" => '‘',
                "rsquo" => '’',
                "ldquo" => '“',
                "rdquo" => '”',
                "laquo" => '«',
                "raquo" => '»',
                "copy" => '©',
                _ => '\0',
            })
            .filter(|c| *c != '\0')
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Resolves `href` relative to the file at `base` (zip paths), without #fragment.
pub fn resolve(base: &str, href: &str) -> String {
    let raw = href.split('#').next().unwrap_or("");
    let raw = percent_decode(raw);
    let mut parts: Vec<&str> = if raw.starts_with('/') { vec![] } else { base.split('/').collect::<Vec<_>>() };
    if !raw.starts_with('/') {
        parts.pop();
    }
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Text blocks of one chapter.
pub fn blocks(xhtml: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut cur = String::new();
    let mut kind = Kind::Para;
    let mut skip = 0usize;
    let mut in_body = !xhtml.contains("<body");
    let flush = |cur: &mut String, kind: &Kind, out: &mut Vec<Block>| {
        let t = cur.split_whitespace().collect::<Vec<_>>().join(" ");
        if !t.is_empty() {
            out.push(Block { kind: kind.clone(), text: t });
        }
        cur.clear();
    };
    for tok in scan(xhtml) {
        match tok {
            Tok::Open(name, attrs, self_closing) => match name.as_str() {
                "body" => in_body = true,
                "img" | "image" => {
                    let src = attr(attrs, "src").or_else(|| attr(attrs, "href"));
                    if let Some(src) = src.filter(|s| !s.starts_with("data:") && !s.contains("://")) {
                        flush(&mut cur, &kind, &mut out);
                        out.push(Block { kind: Kind::Image, text: src });
                    }
                }
                "script" | "style" | "head" | "title" | "svg" | "math" | "rt" | "rp" if !self_closing => skip += 1,
                "br" => cur.push(' '),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    flush(&mut cur, &kind, &mut out);
                    kind = Kind::Heading(name.as_bytes()[1] - b'0');
                }
                "p" | "div" | "section" | "article" | "tr" | "dt" | "dd" | "figcaption" | "pre" | "table" | "hr" => {
                    flush(&mut cur, &kind, &mut out);
                    if !matches!(kind, Kind::Quote | Kind::Item) {
                        kind = Kind::Para;
                    }
                }
                "blockquote" => {
                    flush(&mut cur, &kind, &mut out);
                    kind = Kind::Quote;
                }
                "li" => {
                    flush(&mut cur, &kind, &mut out);
                    kind = Kind::Item;
                }
                "td" | "th" => cur.push(' '),
                _ => {}
            },
            Tok::Close(name) => match name.as_str() {
                "script" | "style" | "head" | "title" | "svg" | "math" | "rt" | "rp" => skip = skip.saturating_sub(1),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "blockquote" => {
                    flush(&mut cur, &kind, &mut out);
                    kind = Kind::Para;
                }
                "p" | "div" | "section" | "article" | "tr" | "dt" | "dd" | "figcaption" | "pre" | "table" => flush(&mut cur, &kind, &mut out),
                _ => {}
            },
            Tok::Text(t) => {
                if skip == 0 && in_body {
                    cur.push_str(&decode(t).replace('\u{ad}', ""));
                }
            }
        }
    }
    flush(&mut cur, &kind, &mut out);
    out
}

fn read(zip: &mut zip::ZipArchive<std::fs::File>, path: &str) -> Option<String> {
    let mut f = zip.by_name(path).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

impl Book {
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipArchive::new(file).map_err(|_| "This EPUB could not be read.".to_string())?;
        let container = read(&mut zip, "META-INF/container.xml").ok_or("This EPUB has no container.xml.")?;
        let opf_path = scan(&container)
            .into_iter()
            .find_map(|t| match t {
                Tok::Open(n, a, _) if n == "rootfile" => attr(a, "full-path"),
                _ => None,
            })
            .ok_or("This EPUB has no package file.")?;
        let opf = read(&mut zip, &opf_path).ok_or("This EPUB has no package file.")?;
        let toks = scan(&opf);
        let mut manifest: HashMap<String, (String, String)> = HashMap::new();
        let mut nav_path: Option<String> = None;
        let mut ncx_id: Option<String> = None;
        let mut cover_id: Option<String> = None;
        let mut cover: Option<String> = None;
        let mut spine = Vec::new();
        let mut title = String::new();
        let mut language = String::new();
        let mut field: Option<&str> = None;
        for t in &toks {
            match t {
                Tok::Open(n, a, _) if n == "item" => {
                    if let (Some(id), Some(href)) = (attr(a, "id"), attr(a, "href")) {
                        let full = resolve(&opf_path, &href);
                        let props = attr(a, "properties").unwrap_or_default();
                        if props.split_whitespace().any(|p| p == "nav") {
                            nav_path = Some(full.clone());
                        }
                        if props.split_whitespace().any(|p| p == "cover-image") {
                            cover = Some(full.clone());
                        }
                        manifest.insert(id, (full, attr(a, "media-type").unwrap_or_default()));
                    }
                }
                Tok::Open(n, a, _) if n == "spine" => ncx_id = attr(a, "toc"),
                Tok::Open(n, a, _) if n == "meta" && attr(a, "name").as_deref() == Some("cover") => cover_id = attr(a, "content"),
                Tok::Open(n, a, _) if n == "itemref" => {
                    if let Some(id) = attr(a, "idref") {
                        spine.push(id);
                    }
                }
                Tok::Open(n, _, false) if n == "title" && title.is_empty() => field = Some("title"),
                Tok::Open(n, _, false) if n == "language" && language.is_empty() => field = Some("language"),
                Tok::Text(s) => match field {
                    Some("title") => title.push_str(&decode(s)),
                    Some("language") => language.push_str(s.trim()),
                    _ => {}
                },
                Tok::Close(_) => field = None,
                _ => {}
            }
        }
        let names: std::collections::HashSet<String> = zip.file_names().map(String::from).collect();
        let chapters: Vec<String> = spine
            .iter()
            .filter_map(|id| manifest.get(id))
            .filter(|(p, t)| names.contains(p) && (t.is_empty() || t.contains("html")))
            .map(|(p, _)| p.clone())
            .collect();
        if chapters.is_empty() {
            return Err("This EPUB has no chapters.".into());
        }
        let cover = cover.or_else(|| cover_id.and_then(|id| manifest.get(&id)).map(|m| m.0.clone())).filter(|c| names.contains(c));
        let ncx_path = ncx_id.and_then(|id| manifest.get(&id)).map(|m| m.0.clone());
        let mut book = Self {
            title: title.trim().to_string(),
            language,
            toc: Vec::new(),
            cover,
            chapters,
            zip,
        };
        book.toc = book.read_toc(nav_path.as_deref(), ncx_path.as_deref());
        Ok(book)
    }

    /// Contents from the EPUB 3 nav document, else the EPUB 2 NCX.
    fn read_toc(&mut self, nav: Option<&str>, ncx: Option<&str>) -> Vec<(String, usize)> {
        let chapter_of = |chapters: &[String], href: &str| chapters.iter().position(|c| c == href);
        let mut out = Vec::new();
        if let Some(src) = nav.and_then(|n| read(&mut self.zip, n).map(|s| (n.to_string(), s))) {
            let (base, s) = src;
            let mut in_toc = 0usize;
            let mut link: Option<(String, String)> = None;
            for t in scan(&s) {
                match t {
                    Tok::Open(n, a, false) if n == "nav" => {
                        if in_toc > 0 || attr(a, "epub:type").map(|v| v.contains("toc")).unwrap_or(false) || attr(a, "role").as_deref() == Some("doc-toc") {
                            in_toc += 1;
                        }
                    }
                    Tok::Close(n) if n == "nav" && in_toc > 0 => {
                        in_toc -= 1;
                        if in_toc == 0 {
                            break;
                        }
                    }
                    Tok::Open(n, a, false) if n == "a" && in_toc > 0 => link = attr(a, "href").map(|h| (resolve(&base, &h), String::new())),
                    Tok::Text(x) => {
                        if let Some(l) = &mut link {
                            l.1.push_str(&decode(x));
                        }
                    }
                    Tok::Close(n) if n == "a" => {
                        if let Some((href, title)) = link.take() {
                            let title = crate::text::clean_spaces(&title);
                            if let (Some(i), false) = (chapter_of(&self.chapters, &href), title.is_empty()) {
                                out.push((title, i));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if out.is_empty() {
            if let Some((base, s)) = ncx.and_then(|n| read(&mut self.zip, n).map(|s| (n.to_string(), s))) {
                let mut title = String::new();
                let mut in_text = false;
                for t in scan(&s) {
                    match t {
                        Tok::Open(n, _, false) if n == "text" => {
                            in_text = true;
                            title.clear();
                        }
                        Tok::Close(n) if n == "text" => in_text = false,
                        Tok::Text(x) if in_text => title.push_str(&decode(x)),
                        Tok::Open(n, a, _) if n == "content" => {
                            if let Some(i) = attr(a, "src").and_then(|h| chapter_of(&self.chapters, &resolve(&base, &h))) {
                                let t = crate::text::clean_spaces(&title);
                                if !t.is_empty() {
                                    out.push((t, i));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    /// The cover: the one the book names, else the first picture of the first chapter.
    pub fn cover_image(&mut self, max: u32) -> Option<eframe::egui::ColorImage> {
        let path = match self.cover.clone() {
            Some(c) => c,
            None => self.chapter(0).into_iter().find(|b| b.kind == Kind::Image)?.text,
        };
        self.image(&path, max)
    }

    pub fn chapter(&mut self, i: usize) -> Vec<Block> {
        let Some(path) = self.chapters.get(i).cloned() else {
            return Vec::new();
        };
        let mut out = read(&mut self.zip, &path).map(|s| blocks(&s)).unwrap_or_default();
        for b in &mut out {
            if b.kind == Kind::Image {
                b.text = resolve(&path, &b.text);
            }
        }
        out
    }

    /// A picture from the book, decoded, at most `max` pixels wide or high.
    pub fn image(&mut self, path: &str, max: u32) -> Option<eframe::egui::ColorImage> {
        let mut f = self.zip.by_name(path).ok()?;
        if f.size() > 40 << 20 {
            return None;
        }
        let mut bytes = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut bytes).ok()?;
        let img = image::load_from_memory(&bytes).ok()?;
        let img = if img.width() > max || img.height() > max {
            img.thumbnail(max, max)
        } else {
            img
        };
        let rgba = img.to_rgba8();
        Some(eframe::egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            rgba.as_raw(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_from_xhtml() {
        let b = blocks("<html><head><title>x</title><style>p{}</style></head><body><h1>Chap&#233;ter 1</h1><p>Hello <i>world</i>&amp;<br/>more</p><ul><li>one</li></ul><script>bad()</script></body></html>");
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].kind, Kind::Heading(1));
        assert_eq!(b[0].text, "Chapéter 1");
        assert_eq!(b[1].text, "Hello world& more");
        assert_eq!(b[2].kind, Kind::Item);
    }

    #[test]
    fn resolves() {
        assert_eq!(resolve("OEBPS/content.opf", "text/ch%201.xhtml#x"), "OEBPS/text/ch 1.xhtml");
        assert_eq!(resolve("OEBPS/text/a.xhtml", "../img/c.png"), "OEBPS/img/c.png");
        assert_eq!(
            attr(r#"id="a" href='b.html' media-type="application/xhtml+xml""#, "href").as_deref(),
            Some("b.html")
        );
    }
}
