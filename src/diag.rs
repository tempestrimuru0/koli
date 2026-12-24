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

    pub fn text(&self, file: &str, lines: &LineMap) -> String {
        let (l, c) = lines.line_col(self.span.start);
        let mut s = format!("error[{}] {file}:{l}:{c}: {}", self.code, self.msg);
        if let Some(h) = &self.help {
            let _ = write!(s, "\nhelp: {h}");
        }
        s
    }

    pub fn json(&self, lines: &LineMap) -> String {
        let (l, c) = lines.line_col(self.span.start);
        let (el, ec) = lines.line_col(self.span.end);
        let help = self.help.as_deref().map_or("null".into(), json_str);
        format!(
            "{{\"code\":{},\"line\":{l},\"col\":{c},\"end_line\":{el},\"end_col\":{ec},\"msg\":{},\"help\":{help}}}",
            json_str(self.code),
            json_str(&self.msg),
        )
    }
}

fn json_str(s: &str) -> String {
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
pub struct LineMap {
    src: String,
    starts: Vec<usize>,
}

impl LineMap {
    pub fn new(src: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
        LineMap {
            src: src.to_string(),
            starts,
        }
    }

    pub fn line_col(&self, off: u32) -> (usize, usize) {
        let off = (off as usize).min(self.src.len());
        let line = self.starts.partition_point(|&s| s <= off);
        let start = self.starts[line - 1];
        let col = self.src[start..off].chars().count() + 1;
        (line, col)
    }
}
