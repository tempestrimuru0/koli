//! Analisi lessicale. Gli a capo dentro `()` e `[]` vengono scartati qui.

use crate::diag::{Diag, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    /// Valore assoluto: il segno lo fonde il parser.
    Int(u64),
    Float(f64),
    /// Byte del letterale, escape già risolti.
    Str(Vec<u8>),
    Fn,
    Let,
    Var,
    If,
    Else,
    While,
    For,
    In,
    Break,
    Continue,
    Return,
    True,
    False,
    And,
    Or,
    Not,
    Mut,
    Par,
    Struct,
    Enum,
    Match,
    Try,
    Fail,
    By,
    I64,
    F64,
    Bool,
    TyStr,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Arrow,
    FatArrow,
    Question,
    Bang,
    Assign,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    DotDot,
    Dot,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Newline,
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Tok,
    pub span: Span,
}

pub fn lex(src: &str) -> Result<Vec<Token>, Diag> {
    let b = src.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    let mut depth = 0usize;
    while i < b.len() {
        let start = i;
        let c = b[i];
        let next = b.get(i + 1).copied();
        let kind = match c {
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'\n' => {
                i += 1;
                if depth > 0
                    || matches!(
                        out.last(),
                        None | Some(Token {
                            kind: Tok::Newline,
                            ..
                        })
                    )
                {
                    continue;
                }
                Tok::Newline
            }
            b'/' if next == Some(b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'0'..=b'9' => number(src, &mut i)?,
            b'"' => string(src, &mut i)?,
            b'\'' => character(src, &mut i)?,
            b'.' if next.is_some_and(|c| c.is_ascii_digit()) => {
                return Err(Diag::new(
                    "E0101",
                    Span::new(start, start + 1),
                    "carattere non ammesso `.`",
                )
                .help("scrivi le cifre su entrambi i lati del punto, per esempio `0.5`"));
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                keyword(&src[start..i])
            }
            _ => {
                let two = match (c, next) {
                    (b'-', Some(b'>')) => Some(Tok::Arrow),
                    (b'=', Some(b'>')) => Some(Tok::FatArrow),
                    (b'.', Some(b'.')) => Some(Tok::DotDot),
                    (b'=', Some(b'=')) => Some(Tok::EqEq),
                    (b'!', Some(b'=')) => Some(Tok::Ne),
                    (b'<', Some(b'=')) => Some(Tok::Le),
                    (b'>', Some(b'=')) => Some(Tok::Ge),
                    (b'+', Some(b'=')) => Some(Tok::PlusEq),
                    (b'-', Some(b'=')) => Some(Tok::MinusEq),
                    (b'*', Some(b'=')) => Some(Tok::StarEq),
                    (b'/', Some(b'=')) => Some(Tok::SlashEq),
                    (b'%', Some(b'=')) => Some(Tok::PercentEq),
                    _ => None,
                };
                if let Some(t) = two {
                    i += 2;
                    t
                } else {
                    i += 1;
                    match c {
                        b'(' => {
                            depth += 1;
                            Tok::LParen
                        }
                        b'[' => {
                            depth += 1;
                            Tok::LBracket
                        }
                        b')' => {
                            depth = depth.saturating_sub(1);
                            Tok::RParen
                        }
                        b']' => {
                            depth = depth.saturating_sub(1);
                            Tok::RBracket
                        }
                        b'{' => Tok::LBrace,
                        b'}' => Tok::RBrace,
                        b',' => Tok::Comma,
                        b'.' => Tok::Dot,
                        b':' => Tok::Colon,
                        b'=' => Tok::Assign,
                        b'?' => Tok::Question,
                        b'!' => Tok::Bang,
                        b'+' => Tok::Plus,
                        b'-' => Tok::Minus,
                        b'*' => Tok::Star,
                        b'/' => Tok::Slash,
                        b'%' => Tok::Percent,
                        b'<' => Tok::Lt,
                        b'>' => Tok::Gt,
                        _ => {
                            let ch = src[start..].chars().next().unwrap_or('?');
                            return Err(Diag::new(
                                "E0101",
                                Span::new(start, start + ch.len_utf8()),
                                format!("carattere non ammesso `{ch}`"),
                            ));
                        }
                    }
                }
            }
        };
        out.push(Token {
            kind,
            span: Span::new(start, i),
        });
    }
    out.push(Token {
        kind: Tok::Eof,
        span: Span::new(b.len(), b.len()),
    });
    Ok(out)
}

/// Un letterale su una sola riga; il resto del sorgente UTF-8 passa byte per byte.
fn string(src: &str, i: &mut usize) -> Result<Tok, Diag> {
    let b = src.as_bytes();
    let start = *i;
    let mut out = Vec::new();
    *i += 1;
    loop {
        let unclosed = || {
            Diag::new("E0104", Span::new(start, start + 1), "stringa non chiusa")
                .help("chiudi con `\"` sulla stessa riga")
        };
        match b.get(*i) {
            None | Some(b'\n') => return Err(unclosed()),
            Some(b'"') => {
                *i += 1;
                return Ok(Tok::Str(out));
            }
            Some(b'\\') => {
                out.push(match b.get(*i + 1) {
                    Some(b'n') => b'\n',
                    Some(b'r') => b'\r',
                    Some(b't') => b'\t',
                    Some(b'"') => b'"',
                    Some(b'\\') => b'\\',
                    None | Some(b'\n') => return Err(unclosed()),
                    Some(_) => {
                        let ch = src[*i + 1..].chars().next().unwrap_or('?');
                        return Err(Diag::new(
                            "E0105",
                            Span::new(*i, *i + 1 + ch.len_utf8()),
                            format!("escape sconosciuto `\\{ch}`"),
                        )
                        .help("sono ammessi `\\n`, `\\r`, `\\t`, `\\\"` e `\\\\`"));
                    }
                });
                *i += 2;
            }
            // Un `\r` prima di fine riga non fa parte della stringa.
            Some(b'\r') if b.get(*i + 1) == Some(&b'\n') => return Err(unclosed()),
            Some(&c) => {
                out.push(c);
                *i += 1;
            }
        }
    }
}

/// `'a'`: il byte di un solo carattere ASCII o di un escape, un `i64`.
fn character(src: &str, i: &mut usize) -> Result<Tok, Diag> {
    let b = src.as_bytes();
    let start = *i;
    let open = Span::new(start, start + 1);
    let unclosed = || {
        Diag::new("E0104", open, "carattere non chiuso").help("chiudi con `'` sulla stessa riga")
    };
    let invalid = || {
        Diag::new("E0106", open, "tra apici va un solo carattere ASCII")
            .help("per più caratteri usa una `str` tra virgolette")
    };
    let (value, end) = match b.get(start + 1) {
        None | Some(b'\n' | b'\r') => return Err(unclosed()),
        Some(b'\'') => return Err(invalid()),
        Some(b'\\') => {
            let value = match b.get(start + 2) {
                Some(b'n') => b'\n',
                Some(b'r') => b'\r',
                Some(b't') => b'\t',
                Some(b'"') => b'"',
                Some(b'\'') => b'\'',
                Some(b'\\') => b'\\',
                None | Some(b'\n') => return Err(unclosed()),
                Some(_) => {
                    let ch = src[start + 2..].chars().next().unwrap_or('?');
                    return Err(Diag::new(
                        "E0105",
                        Span::new(start + 1, start + 2 + ch.len_utf8()),
                        format!("escape sconosciuto `\\{ch}`"),
                    )
                    .help("sono ammessi `\\n`, `\\r`, `\\t`, `\\\"`, `\\'` e `\\\\`"));
                }
            };
            (value, start + 3)
        }
        Some(&c) if c.is_ascii() => (c, start + 2),
        Some(_) => return Err(invalid()),
    };
    if b.get(end) != Some(&b'\'') {
        let line = src[start + 1..].split('\n').next().unwrap_or("");
        return Err(if line.contains('\'') {
            invalid()
        } else {
            unclosed()
        });
    }
    *i = end + 1;
    Ok(Tok::Int(u64::from(value)))
}

/// Cifre con `_` solo tra due cifre.
fn digits(b: &[u8], i: &mut usize) {
    while *i < b.len()
        && (b[*i].is_ascii_digit()
            || (b[*i] == b'_' && b.get(*i + 1).is_some_and(u8::is_ascii_digit)))
    {
        *i += 1;
    }
}

fn number(src: &str, i: &mut usize) -> Result<Tok, Diag> {
    let b = src.as_bytes();
    let start = *i;
    let bad = |end: usize, msg: &str| Diag::new("E0102", Span::new(start, end), msg);
    digits(b, i);
    let mut float = false;
    // `0..n` resta intero + `..`
    if b.get(*i) == Some(&b'.') && b.get(*i + 1) != Some(&b'.') {
        if !b.get(*i + 1).is_some_and(u8::is_ascii_digit) {
            return Err(
                bad(*i + 1, "numero con la virgola senza cifre dopo il punto")
                    .help("scrivi le cifre su entrambi i lati del punto, per esempio `1.0`"),
            );
        }
        *i += 1;
        digits(b, i);
        float = true;
    }
    // Esponente: `1e9`, `2.5e-3`.
    if matches!(b.get(*i), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(*i + 1), Some(b'+' | b'-')));
        if b.get(*i + 1 + sign).is_some_and(u8::is_ascii_digit) {
            *i += 1 + sign;
            digits(b, i);
            float = true;
        }
    }
    if b.get(*i)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
    {
        return Err(bad(*i + 1, "numero non valido")
            .help("sono ammesse cifre, `_` tra due cifre, un punto e un esponente come `1.5e9`"));
    }
    let text = src[start..*i].replace('_', "");
    if float {
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(Tok::Float(v)),
            _ => Err(bad(*i, "letterale f64 fuori intervallo")),
        }
    } else {
        text.parse::<u64>().map(Tok::Int).map_err(|_| {
            Diag::new(
                "E0103",
                Span::new(start, *i),
                "letterale intero fuori intervallo",
            )
        })
    }
}

fn keyword(s: &str) -> Tok {
    match s {
        "fn" => Tok::Fn,
        "let" => Tok::Let,
        "var" => Tok::Var,
        "if" => Tok::If,
        "else" => Tok::Else,
        "while" => Tok::While,
        "for" => Tok::For,
        "in" => Tok::In,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "return" => Tok::Return,
        "true" => Tok::True,
        "false" => Tok::False,
        "and" => Tok::And,
        "or" => Tok::Or,
        "not" => Tok::Not,
        "mut" => Tok::Mut,
        "par" => Tok::Par,
        "struct" => Tok::Struct,
        "enum" => Tok::Enum,
        "match" => Tok::Match,
        "try" => Tok::Try,
        "fail" => Tok::Fail,
        "by" => Tok::By,
        "i64" => Tok::I64,
        "f64" => Tok::F64,
        "bool" => Tok::Bool,
        "str" => Tok::TyStr,
        _ => Tok::Ident(s.to_string()),
    }
}
