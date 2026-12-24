//! Diagnostiche: posizione nel sorgente, testo e JSON.

use std::fmt::Write;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span {
            start: start as u32,
            end: end as u32,
        }
    }
}

#[derive(Debug)]
pub struct Diag {
    pub code: &'static str,
    pub span: Span,
    pub msg: String,
    pub help: Option<String>,
}

impl Diag {
    pub fn new(code: &'static str, span: Span, msg: impl Into<String>) -> Self {
        Diag {
            code,
            span,
            msg: msg.into(),
            help: None,
        }
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// `file` è il file principale; l'errore di un altro file porta il suo nome.
    pub fn text(&self, file: &str, lines: &LineMap) -> String {
        let (l, c) = lines.line_col(self.span.start);
        let file = plain(lines.file(self.span.start).unwrap_or(file));
        let msg = plain(&self.msg);
        let mut s = format!("error[{}] {file}:{l}:{c}: {msg}", self.code);
        if let Some(h) = &self.help {
            let _ = write!(s, "\nhelp: {}", plain(h));
        }
        s
    }

    pub fn json(&self, lines: &LineMap) -> String {
        let (l, c) = lines.line_col(self.span.start);
        let (el, ec) = lines.line_col(self.span.end);
        let help = self.help.as_deref().map_or("null".into(), json_str);
        let file = lines
            .file(self.span.start)
            .map_or(String::new(), |f| format!("\"file\":{},", json_str(f)));
        format!(
            "{{{file}\"code\":{},\"line\":{l},\"col\":{c},\"end_line\":{el},\"end_col\":{ec},\"msg\":{},\"help\":{help}}}",
            json_str(self.code),
            json_str(&self.msg),
        )
    }
}

/// Messaggi e suggerimenti citano il sorgente, che può non essere fidato: in un
/// terminale i caratteri di controllo sarebbero comandi, quindi escono come testo.
fn plain(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.replace("\r\n", "\n").chars() {
        if c.is_control() && c != '\n' && c != '\t' {
            let _ = write!(o, "\\x{:02x}", c as u32);
        } else {
            o.push(c);
        }
    }
    o
}

pub fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Converte offset in byte in (riga, colonna), entrambe da 1; la colonna conta caratteri.
/// Con più file il sorgente è la loro concatenazione, e la riga è quella del file.
pub struct LineMap {
    src: String,
    starts: Vec<usize>,
    /// (inizio, nome) di ogni file, il principale per primo. Vuoto con un file solo.
    files: Vec<(u32, String)>,
}

impl LineMap {
    pub fn new(src: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
        LineMap {
            src: src.to_string(),
            starts,
            files: Vec::new(),
        }
    }

    /// `listing` è il nome del file principale, seguito per ogni altro file da
    /// `\0inizio\0nome`: è ciò che sta anche in un eseguibile.
    pub fn listed(src: &str, listing: &str) -> Self {
        let mut map = LineMap::new(src);
        let mut parts = listing.split('\0');
        let main = parts.next().unwrap_or_default();
        while let (Some(start), Some(name)) = (parts.next(), parts.next()) {
            if map.files.is_empty() {
                map.files.push((0, main.to_string()));
            }
            map.files
                .push((start.parse().unwrap_or(0), name.to_string()));
        }
        map
    }

    pub fn source(&self) -> &str {
        &self.src
    }

    /// Quale file contiene `off`; 0 è il principale.
    fn part(&self, off: u32) -> usize {
        self.files.partition_point(|f| f.0 <= off).saturating_sub(1)
    }

    /// Il nome del file di `off`, se non è il principale.
    pub fn file(&self, off: u32) -> Option<&str> {
        let part = self.part(off);
        (part > 0).then(|| self.files[part].1.as_str())
    }

    /// `line 3`, con il nome del file se non è quello di `from`.
    pub fn line_of(&self, off: u32, from: u32) -> String {
        let line = self.line_col(off).0;
        let part = self.part(off);
        if part == self.part(from) {
            format!("line {line}")
        } else {
            format!("line {line} of {}", self.files[part].1)
        }
    }

    pub fn line_col(&self, off: u32) -> (usize, usize) {
        let off = (off as usize).min(self.src.len());
        let line = self.starts.partition_point(|&s| s <= off);
        let start = self.starts[line - 1];
        let col = self.src[start..off].chars().count() + 1;
        let first = self.files.get(self.part(off as u32)).map_or(0, |f| f.0);
        let above = self.starts.partition_point(|&s| s <= first as usize);
        (line + 1 - above.max(1), col)
    }
}
