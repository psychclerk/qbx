//! QBX Lexer: tokenises QBasic-style source code.
//!
//! Keywords are case-insensitive; identifiers are case-insensitive at the
//! parser/runtime level (we preserve their original spelling but compare
//! upper-cased). Line/column tracking is attached to every token so the
//! parser and runtime can produce precise diagnostics.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum TokKind {
    // Literals
    Int(i64),
    Float(f64),
    Str(String),
    Ident(String),     // original spelling
    Keyword(String),   // upper-cased keyword text
    // Punctuation
    LParen,
    RParen,
    LBrack,
    RBrack,
    LBrace,
    RBrace,
    Comma,
    Dot,
    Colon,
    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Assign,        // =
    Eq,            // ==
    Neq,           // <>
    Lt,
    Gt,
    Le,            // <=
    Ge,            // >=
    And,
    Or,
    Not,
    // Newline / EOF
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokKind,
    pub line: usize,
    pub col: usize,
    pub span: usize, // length in chars
}

impl fmt::Display for TokKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokKind::Int(v) => write!(f, "{}", v),
            TokKind::Float(v) => write!(f, "{}", v),
            TokKind::Str(s) => write!(f, "\"{}\"", s),
            TokKind::Ident(s) => write!(f, "{}", s),
            TokKind::Keyword(s) => write!(f, "{}", s),
            TokKind::LParen => write!(f, "("),
            TokKind::RParen => write!(f, ")"),
            TokKind::LBrack => write!(f, "["),
            TokKind::RBrack => write!(f, "]"),
            TokKind::LBrace => write!(f, "{{"),
            TokKind::RBrace => write!(f, "}}"),
            TokKind::Comma => write!(f, ","),
            TokKind::Dot => write!(f, "."),
            TokKind::Colon => write!(f, ":"),
            TokKind::Plus => write!(f, "+"),
            TokKind::Minus => write!(f, "-"),
            TokKind::Star => write!(f, "*"),
            TokKind::Slash => write!(f, "/"),
            TokKind::Percent => write!(f, "%"),
            TokKind::Assign => write!(f, "="),
            TokKind::Eq => write!(f, "=="),
            TokKind::Neq => write!(f, "<>"),
            TokKind::Lt => write!(f, "<"),
            TokKind::Gt => write!(f, ">"),
            TokKind::Le => write!(f, "<="),
            TokKind::Ge => write!(f, ">="),
            TokKind::And => write!(f, "AND"),
            TokKind::Or => write!(f, "OR"),
            TokKind::Not => write!(f, "NOT"),
            TokKind::Newline => write!(f, "<newline>"),
            TokKind::Eof => write!(f, "<eof>"),
        }
    }
}

/// Set of QBX reserved keywords. Comparison is case-insensitive.
/// Note: GUI widget keywords (WINDOW, BUTTON, ...) are reserved so the GUI
/// parser can recognise them; generic attribute names (LABEL text, MIN, MAX,
/// ITEMS, ...) are NOT reserved and are parsed as identifiers, then matched
/// case-insensitively by the GUI parser.
pub const KEYWORDS: &[&str] = &[
    "DIM","GLOBAL","CONST","AS","INT","FLOAT","STRING","BOOL","LIST","DICT","CLASS",
    "FUNCTION","SUB","END","RETURN","CALL",
    "IF","THEN","ELSEIF","ELSE","SELECT","CASE",
    "FOR","TO","STEP","NEXT","EACH","IN","WHILE","WEND","DO","LOOP","UNTIL","EXIT",
    "PRINT","INPUT","LET","REM",
    "WINDOW","DIALOG","TITLE","SIZE","LAYOUT","VERTICAL","HORIZONTAL",
    "HEADING","LABEL","TEXTBOX","NUMBERBOX","TEXTAREA","PASSWORD","BUTTON",
    "ONCLICK","ONCHANGE","ONSUBMIT","ONCLOSE","PLACEHOLDER",
    "TRUE","FALSE","AND","OR","NOT","MOD","NULL","NOTHING","NEW",
    "PANEL","GROUP","TABCONTROL","SPLITTER","ROW","COLUMN","GRID","STACK",
    "CHECKBOX","RADIOGROUP","DROPDOWN","LISTBOX","DATEBOX","TIMEBOX",
    "SLIDER","SPINBOX","IMAGE","ICON","PROGRESSBAR","BADGE",
    "TABLEVIEW","TREEVIEW","LISTVIEW","MENUBAR","TOOLBAR","CONTEXTMENU",
    "FILEPICKER","FOLDERPICKER","COLORPICKER","ALERT","NOTIFICATION","TOOLTIP",
    "CHART","MENU","MENUITEM","TAB",
    "TRY","CATCH","FINALLY","THROW","RAISE",
];

pub fn is_keyword(s: &str) -> bool {
    let up = s.to_uppercase();
    KEYWORDS.iter().any(|k| *k == up)
}

pub struct Lexer<'a> {
    src: &'a [char],
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Lexer { src: src.chars().collect::<Vec<_>>().leak(), pos: 0, line: 1, col: 1 }
    }

    fn peek(&self) -> Option<char> { self.src.get(self.pos).copied() }
    fn peek2(&self) -> Option<char> { self.src.get(self.pos + 1).copied() }

    fn advance(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' { self.line += 1; self.col = 1; } else { self.col += 1; }
        Some(c)
    }

    fn push(&mut self, kind: TokKind, line: usize, col: usize, span: usize) -> Token {
        Token { kind, line, col, span }
    }

    pub fn tokenize(mut self) -> Result<Vec<Token>, LexError> {
        let mut out = Vec::new();
        loop {
            // skip whitespace (but not newlines)
            while let Some(c) = self.peek() {
                if c == ' ' || c == '\t' || c == '\r' { self.advance(); } else { break; }
            }
            let line = self.line; let col = self.col;
            let c = match self.peek() {
                None => { out.push(self.push(TokKind::Eof, line, col, 0)); break; }
                Some(c) => c,
            };
            if c == '\n' {
                self.advance();
                // collapse multiple consecutive newlines into one
                if out.last().map_or(true, |t| !matches!(t.kind, TokKind::Newline) && !matches!(t.kind, TokKind::Eof)) {
                    out.push(self.push(TokKind::Newline, line, col, 1));
                }
                continue;
            }
            if c == '\'' { // comment to end of line
                while let Some(ch) = self.peek() { if ch == '\n' { break; } self.advance(); }
                continue;
            }
            if c == ':' && self.peek2() == Some(':') {
                // QBX also treats "::" as a separator but we treat single ':' as colon
            }
            if c == ':' { self.advance(); out.push(self.push(TokKind::Colon, line, col, 1)); continue; }

            // triple-quoted (multi-line) string """..."""
            if c == '"' && self.peek2() == Some('"') && self.src.get(self.pos+2) == Some(&'"') {
                let start_line = line; let start_col = col;
                self.advance(); self.advance(); self.advance();
                let mut s = String::new();
                loop {
                    if self.peek().is_none() {
                        return Err(LexError { line: start_line, col: start_col, msg: "Unterminated triple-quoted string".into() });
                    }
                    if self.peek() == Some('"') && self.peek2() == Some('"') && self.src.get(self.pos+2) == Some(&'"') {
                        self.advance(); self.advance(); self.advance();
                        break;
                    }
                    let ch = self.advance().unwrap();
                    if ch == '\\' {
                        if let Some(n) = self.peek() {
                            self.advance();
                            match n {
                                'n' => s.push('\n'),
                                't' => s.push('\t'),
                                'r' => s.push('\r'),
                                '"' => s.push('"'),
                                '\\' => s.push('\\'),
                                other => { s.push('\\'); s.push(other); }
                            }
                        }
                    } else { s.push(ch); }
                }
                out.push(self.push(TokKind::Str(s), start_line, start_col, 0));
                continue;
            }
            // normal string
            if c == '"' {
                self.advance();
                let mut s = String::new();
                loop {
                    match self.peek() {
                        None => return Err(LexError { line, col, msg: "Unterminated string".into() }),
                        Some('"') => {
                            // Check for escaped quote "" (QBasic style)
                            if self.peek2() == Some('"') {
                                self.advance(); self.advance();
                                s.push('"');
                            } else {
                                self.advance();
                                break;
                            }
                        }
                        Some('\\') => {
                            self.advance();
                            match self.peek() {
                                Some('n') => { self.advance(); s.push('\n'); }
                                Some('t') => { self.advance(); s.push('\t'); }
                                Some('r') => { self.advance(); s.push('\r'); }
                                Some('"') => { self.advance(); s.push('"'); }
                                Some('\\') => { self.advance(); s.push('\\'); }
                                Some(other) => { self.advance(); s.push('\\'); s.push(other); }
                                None => s.push('\\'),
                            }
                        }
                        Some(ch) => { self.advance(); s.push(ch); }
                    }
                }
                out.push(self.push(TokKind::Str(s), line, col, 0));
                continue;
            }
            // number
            if c.is_ascii_digit() || (c == '.' && self.peek2().map_or(false, |x| x.is_ascii_digit())) {
                let mut num = String::new();
                let mut is_float = false;
                while let Some(ch) = self.peek() {
                    if ch.is_ascii_digit() { num.push(ch); self.advance(); }
                    else if ch == '.' && !is_float && self.peek2().map_or(false, |x| x.is_ascii_digit()) {
                        is_float = true; num.push('.'); self.advance();
                    } else { break; }
                }
                // exponent
                if let Some(e) = self.peek() {
                    if e == 'e' || e == 'E' {
                        let save = self.pos;
                        num.push(e); self.advance();
                        if let Some(sign) = self.peek() { if sign == '+' || sign == '-' { num.push(sign); self.advance(); } }
                        let mut any = false;
                        while let Some(ch) = self.peek() { if ch.is_ascii_digit() { num.push(ch); self.advance(); any = true; } else { break; } }
                        if !any { self.pos = save; num.pop(); }
                        else { is_float = true; }
                    }
                }
                let span = num.len();
                if is_float {
                    let v: f64 = num.parse().map_err(|_| LexError { line, col, msg: format!("bad float {}", num) })?;
                    out.push(self.push(TokKind::Float(v), line, col, span));
                } else {
                    let v: i64 = num.parse().map_err(|_| LexError { line, col, msg: format!("bad int {}", num) })?;
                    out.push(self.push(TokKind::Int(v), line, col, span));
                }
                continue;
            }
            // identifier / keyword
            if c.is_alphabetic() || c == '_' {
                let mut id = String::new();
                while let Some(ch) = self.peek() {
                    if ch.is_alphanumeric() || ch == '_' { id.push(ch); self.advance(); } else { break; }
                }
                let span = id.len();
                if is_keyword(&id) {
                    out.push(self.push(TokKind::Keyword(id.to_uppercase()), line, col, span));
                } else {
                    out.push(self.push(TokKind::Ident(id), line, col, span));
                }
                continue;
            }
            // operators
            match c {
                '(' => { self.advance(); out.push(self.push(TokKind::LParen, line, col, 1)); continue; }
                ')' => { self.advance(); out.push(self.push(TokKind::RParen, line, col, 1)); continue; }
                '[' => { self.advance(); out.push(self.push(TokKind::LBrack, line, col, 1)); continue; }
                ']' => { self.advance(); out.push(self.push(TokKind::RBrack, line, col, 1)); continue; }
                '{' => { self.advance(); out.push(self.push(TokKind::LBrace, line, col, 1)); continue; }
                '}' => { self.advance(); out.push(self.push(TokKind::RBrace, line, col, 1)); continue; }
                ',' => { self.advance(); out.push(self.push(TokKind::Comma, line, col, 1)); continue; }
                '.' => { self.advance(); out.push(self.push(TokKind::Dot, line, col, 1)); continue; }
                '+' => { self.advance(); out.push(self.push(TokKind::Plus, line, col, 1)); continue; }
                '-' => { self.advance(); out.push(self.push(TokKind::Minus, line, col, 1)); continue; }
                '*' => { self.advance(); out.push(self.push(TokKind::Star, line, col, 1)); continue; }
                '/' => { self.advance(); out.push(self.push(TokKind::Slash, line, col, 1)); continue; }
                '%' => { self.advance(); out.push(self.push(TokKind::Percent, line, col, 1)); continue; }
                '=' => { self.advance(); out.push(self.push(TokKind::Assign, line, col, 1)); continue; }
                '<' => {
                    self.advance();
                    if self.peek() == Some('=') { self.advance(); out.push(self.push(TokKind::Le, line, col, 2)); }
                    else if self.peek() == Some('>') { self.advance(); out.push(self.push(TokKind::Neq, line, col, 2)); }
                    else { out.push(self.push(TokKind::Lt, line, col, 1)); }
                    continue;
                }
                '>' => {
                    self.advance();
                    if self.peek() == Some('=') { self.advance(); out.push(self.push(TokKind::Ge, line, col, 2)); }
                    else { out.push(self.push(TokKind::Gt, line, col, 1)); }
                    continue;
                }
                _ => {
                    return Err(LexError { line, col, msg: format!("unexpected character {:?}", c) });
                }
            }
        }
        // strip leading/trailing newlines? keep for parser but collapse trailing
        Ok(out)
    }
}

#[derive(Debug, Clone)]
pub struct LexError { pub line: usize, pub col: usize, pub msg: String }

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Lex error at line {}, col {}: {}", self.line, self.col, self.msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lex_basic() {
        let toks = Lexer::new("DIM x AS INT = 10\nPRINT x").tokenize().unwrap();
        assert!(matches!(toks[0].kind, TokKind::Keyword(ref s) if s=="DIM"));
        assert!(matches!(toks[1].kind, TokKind::Ident(ref s) if s=="x"));
        assert!(matches!(toks[2].kind, TokKind::Keyword(ref s) if s=="AS"));
        assert!(matches!(toks[3].kind, TokKind::Keyword(ref s) if s=="INT"));
        assert!(matches!(toks[4].kind, TokKind::Assign));
        assert!(matches!(toks[5].kind, TokKind::Int(10)));
    }
    #[test]
    fn lex_string_interp() {
        let toks = Lexer::new("PRINT \"Hello {name}\"").tokenize().unwrap();
        if let TokKind::Str(s) = &toks[1].kind { assert_eq!(s, "Hello {name}"); } else { panic!() }
    }
    #[test]
    fn lex_triple_string() {
        let s = "DB.EXECUTE(\"\"\"\n   CREATE TABLE x\n\"\"\")";
        let toks = Lexer::new(s).tokenize().unwrap();
        let mut found = false;
        for t in &toks { if let TokKind::Str(_) = &t.kind { found = true; } }
        assert!(found);
    }
}
