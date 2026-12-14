//! QBX Parser: recursive-descent over the token stream.

use crate::ast::*;
use crate::lexer::{TokKind, Token, Lexer, LexError};

#[derive(Debug, Clone)]
pub struct ParseError { pub line: usize, pub col: usize, pub msg: String }

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Parse error at line {}, col {}: {}", self.line, self.col, self.msg)
    }
}

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    pub filename: String,
}

impl Parser {
    pub fn new(filename: &str, toks: Vec<Token>) -> Self { Parser { toks, pos: 0, filename: filename.to_string() } }

    pub fn parse_file(filename: &str, src: &str) -> Result<Module, ParseError> {
        let toks = match Lexer::new(src).tokenize() {
            Ok(t) => t, Err(LexError { line, col, msg }) => return Err(ParseError { line, col, msg }),
        };
        let mut p = Parser::new(filename, toks);
        let mut stmts = Vec::new();
        p.skip_newlines();
        while !p.at_end() {
            // allow standalone comments handled by lexer; skip stray newlines
            if p.check_newline() { p.advance(); continue; }
            let s = p.statement()?;
            stmts.push(s);
            p.skip_newlines();
        }
        Ok(Module { statements: stmts, filename: filename.to_string() })
    }

    fn peek(&self) -> &Token { &self.toks[self.pos] }
    fn peek_at(&self, off: usize) -> &Token { self.toks.get(self.pos + off).unwrap_or(self.toks.last().unwrap()) }
    fn at_end(&self) -> bool { matches!(self.peek().kind, TokKind::Eof) }
    fn advance(&mut self) -> Token { let t = self.toks[self.pos].clone(); if !matches!(t.kind, TokKind::Eof) { self.pos += 1; } t }

    fn check_newline(&self) -> bool { matches!(self.peek().kind, TokKind::Newline) }
    fn skip_newlines(&mut self) { while self.check_newline() { self.advance(); } }

    fn is_kw(&self, kw: &str) -> bool { matches!(&self.peek().kind, TokKind::Keyword(k) if k == kw) }
    fn is_kw_at(&self, off: usize, kw: &str) -> bool { matches!(&self.peek_at(off).kind, TokKind::Keyword(k) if k == kw) }

    fn eat_kw(&mut self, kw: &str) -> Result<Token, ParseError> {
        if self.is_kw(kw) { Ok(self.advance()) } else { Err(self.err(&format!("expected '{}'", kw))) }
    }

    fn err(&self, msg: &str) -> ParseError {
        let t = self.peek();
        ParseError { line: t.line, col: t.col, msg: msg.to_string() }
    }
    fn err_tok(&self, msg: &str) -> Result<Token, ParseError> { Err(self.err(msg)) }
    fn err_at(&self, t: &Token, msg: &str) -> ParseError { ParseError { line: t.line, col: t.col, msg: msg.to_string() } }

    fn span(&self) -> Span { Span { line: self.peek().line, col: self.peek().col } }

    /// Detect whether the upcoming tokens form a statement-level assignment
    /// (`lvalue = expr` where `=` is a single `Assign` token, not `==`).
    /// We scan ahead through identifier/member/index chains to find the `=`.
    fn is_statement_assignment(&self) -> bool {
        let mut p = self.pos;
        // skip the lvalue: IDENT (.* IDENT | [expr])*
        if !matches!(self.toks.get(p).map(|t| &t.kind), Some(TokKind::Ident(_))) { return false; }
        p += 1;
        loop {
            match self.toks.get(p).map(|t| &t.kind) {
                Some(TokKind::Dot) => {
                    p += 1;
                    if matches!(self.toks.get(p).map(|t| &t.kind), Some(TokKind::Ident(_)) | Some(TokKind::Keyword(_))) { p += 1; } else { return false; }
                }
                Some(TokKind::LBrack) => {
                    // skip to matching ]
                    let mut depth = 1; p += 1;
                    while depth > 0 {
                        match self.toks.get(p).map(|t| &t.kind) {
                            Some(TokKind::LBrack) => { depth += 1; p += 1; }
                            Some(TokKind::RBrack) => { depth -= 1; p += 1; }
                            Some(_) => p += 1,
                            None => return false,
                        }
                    }
                }
                Some(TokKind::Assign) => return true,
                _ => return false,
            }
        }
    }


    fn eat_newline_or_eof(&mut self) -> Result<(), ParseError> {
        if self.check_newline() { self.advance(); Ok(()) }
        else if self.at_end() { Ok(()) }
        else { Err(self.err("expected end of line")) }
    }

    // ---------- Statements ----------
    fn statement(&mut self) -> Result<Stmt, ParseError> {
        self.skip_newlines();
        let t = self.peek().clone();
        if let TokKind::Keyword(k) = &t.kind {
            match k.as_str() {
                "DIM" => return self.dim_stmt(false),
                "GLOBAL" => return self.dim_stmt(true),
                "CONST" => return self.const_stmt(),
                "PRINT" => return self.print_stmt(),
                "INPUT" => return self.input_stmt(),
                "IF" => return self.if_stmt(),
                "FOR" => return self.for_stmt(),
                "WHILE" => return self.while_stmt(),
                "DO" => return self.do_loop_stmt(),
                "SELECT" => return self.select_stmt(),
                "FUNCTION" => return self.function_def(),
                "SUB" => return self.sub_def(),
                "CLASS" => return self.class_def(),
                "RETURN" => return self.return_stmt(),
                "EXIT" => return self.exit_stmt(),
                "TRY" => return self.try_stmt(),
                "THROW" | "RAISE" => {
                    self.advance();
                    let e = self.expression()?;
                    let s = self.span();
                    self.eat_newline_or_eof()?;
                    return Ok(Stmt::Throw(e, s));
                }
                "WINDOW" | "DIALOG" => return self.gui_block(),
                _ => {}
            }
        }
        // expression statement or assignment
        // Disambiguate: `IDENT =` (not `==`) at statement start is an assignment.
        // We check this before parsing the expression so `=` isn't swallowed as `==`.
        if self.is_statement_assignment() {
            // Parse the lvalue (postfix only, no comparison) then `=` then RHS.
            let lhs = self.postfix_expr()?;
            if matches!(self.peek().kind, TokKind::Assign) {
                self.advance();
                let rhs = self.expression()?;
                let s = self.span();
                self.eat_newline_or_eof()?;
                return Ok(Stmt::Assign(lhs, rhs, s));
            }
            // fall through — not an assignment after all
            let s = self.span();
            self.eat_newline_or_eof()?;
            return Ok(Stmt::ExprStmt(lhs, s));
        }
        let e = self.expression()?;
        if matches!(self.peek().kind, TokKind::Assign) {
            self.advance();
            let rhs = self.expression()?;
            let s = self.span();
            self.eat_newline_or_eof()?;
            return Ok(Stmt::Assign(e, rhs, s));
        }
        let s = self.span();
        self.eat_newline_or_eof()?;
        Ok(Stmt::ExprStmt(e, s))
    }

    fn dim_stmt(&mut self, is_global: bool) -> Result<Stmt, ParseError> {
        self.advance(); // DIM or GLOBAL
        let name_tok = self.advance();
        let name = match &name_tok.kind {
            TokKind::Ident(n) => n.clone(),
            _ => return Err(self.err_at(&name_tok, "expected variable name after DIM/GLOBAL")),
        };
        let mut ty = TypeAnno::Any;
        let mut is_class = false;
        if self.is_kw("AS") {
            self.advance();
            if self.is_kw("CLASS") {
                self.advance();
                let cn = self.advance();
                if let TokKind::Ident(n) = &cn.kind {
                    ty = TypeAnno::Class(n.clone()); is_class = true;
                } else { return Err(self.err_at(&cn, "expected class name")); }
            } else {
                ty = self.parse_type_anno()?;
            }
        }
        let mut init: Option<Expr> = None;
        if matches!(self.peek().kind, TokKind::Assign) {
            self.advance();
            init = Some(self.expression()?);
        } else if is_class {
            // DIM x AS CLASS Foo  (no init) => implicit New Foo
            if let TypeAnno::Class(c) = &ty { init = None; }
        }
        let s = Span { line: name_tok.line, col: name_tok.col };
        self.eat_newline_or_eof()?;
        Ok(Stmt::Dim { name, ty, init, is_global, span: s })
    }

    fn const_stmt(&mut self) -> Result<Stmt, ParseError> {
        // CONST name AS type = value  -> treat as global DIM
        self.advance();
        let name_tok = self.advance();
        let name = match &name_tok.kind {
            TokKind::Ident(n) => n.clone(),
            _ => return Err(self.err_at(&name_tok, "expected constant name")),
        };
        let mut ty = TypeAnno::Any;
        if self.is_kw("AS") { self.advance(); ty = self.parse_type_anno()?; }
        self.eat_kw_assign()?;
        let init = self.expression()?;
        let s = Span { line: name_tok.line, col: name_tok.col };
        self.eat_newline_or_eof()?;
        Ok(Stmt::Dim { name, ty, init: Some(init), is_global: true, span: s })
    }
    fn eat_kw_assign(&mut self) -> Result<(), ParseError> {
        if matches!(self.peek().kind, TokKind::Assign) { self.advance(); Ok(()) }
        else { Err(self.err("expected '='")) }
    }

    fn parse_type_anno(&mut self) -> Result<TypeAnno, ParseError> {
        let t = self.advance();
        if let TokKind::Keyword(k) = &t.kind {
            match k.as_str() {
                "INT" => return Ok(TypeAnno::Int),
                "FLOAT" => return Ok(TypeAnno::Float),
                "STRING" => return Ok(TypeAnno::String),
                "BOOL" => return Ok(TypeAnno::Bool),
                "LIST" => return Ok(TypeAnno::List),
                "DICT" => return Ok(TypeAnno::Dict),
                "CLASS" => {
                    let cn = self.advance();
                    if let TokKind::Ident(n) = &cn.kind { return Ok(TypeAnno::Class(n.clone())); }
                    return Err(self.err_at(&cn, "expected class name"));
                }
                _ => {}
            }
        }
        Err(self.err_at(&t, "expected a type (INT/FLOAT/STRING/BOOL/LIST/DICT/CLASS)"))
    }

    fn print_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.advance();
        let mut args = Vec::new();
        while !self.check_newline() && !self.at_end() {
            let e = self.expression()?;
            args.push(e);
            if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
        }
        let s = Span { line: t.line, col: t.col };
        self.eat_newline_or_eof()?;
        Ok(Stmt::Print(args, s))
    }

    fn input_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.advance();
        // INPUT [prompt,] var
        let mut prompt: Option<Expr> = None;
        let first = self.expression()?;
        if matches!(self.peek().kind, TokKind::Comma) {
            self.advance();
            prompt = Some(first);
        } else {
            // first was the variable (must be ident)
            if let Expr::Ident(name, s) = first {
                self.eat_newline_or_eof()?;
                return Ok(Stmt::Input(name, None, s));
            }
            return Err(self.err_at(&t, "INPUT expects a variable"));
        }
        let v = self.advance();
        let name = match &v.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&v, "expected variable")) };
        let s = Span { line: t.line, col: t.col };
        self.eat_newline_or_eof()?;
        Ok(Stmt::Input(name, prompt, s))
    }

    fn if_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("IF")?;
        let cond = self.expression()?;
        self.eat_kw("THEN")?;
        // THEN can be followed by inline body, or a block on the next line
        let inline = !self.check_newline() && !self.at_end();
        let mut branches: Vec<(Expr, Vec<Stmt>)> = Vec::new();
        let mut else_body: Option<Vec<Stmt>> = None;
        let mut current_body: Vec<Stmt> = Vec::new();
        if inline {
            // single-line IF: parse statements until newline / ELSEIF / ELSE
            loop {
                if self.check_newline() || self.at_end() { break; }
                if self.is_kw("ELSEIF") || self.is_kw("ELSE") { break; }
                let st = self.statement_inline()?;
                current_body.push(st);
            }
            branches.push((cond, std::mem::take(&mut current_body)));
            // handle inline ELSEIF/ELSE
            while self.is_kw("ELSEIF") {
                self.advance();
                let c2 = self.expression()?;
                self.eat_kw("THEN")?;
                let mut b = Vec::new();
                while !self.check_newline() && !self.at_end() && !self.is_kw("ELSEIF") && !self.is_kw("ELSE") {
                    b.push(self.statement_inline()?);
                }
                branches.push((c2, b));
            }
            if self.is_kw("ELSE") {
                self.advance();
                let mut b = Vec::new();
                while !self.check_newline() && !self.at_end() { b.push(self.statement_inline()?); }
                else_body = Some(b);
            }
            self.eat_newline_or_eof()?;
            return Ok(Stmt::If { branches, else_body, span: Span { line: t.line, col: t.col } });
        }
        // block IF
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let mut body = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_kw("ELSEIF") || self.is_kw("ELSE") || self.is_kw("END") { break; }
            if self.at_end() { return Err(self.err_at(&t, "Missing END IF")); }
            let st = self.statement()?;
            body.push(st);
            self.skip_newlines();
        }
        branches.push((cond, body));
        while self.is_kw("ELSEIF") {
            self.advance();
            let c2 = self.expression()?;
            self.eat_kw("THEN")?;
            self.eat_newline_or_eof()?;
            self.skip_newlines();
            let mut b = Vec::new();
            loop {
                self.skip_newlines();
                if self.is_kw("ELSEIF") || self.is_kw("ELSE") || self.is_kw("END") { break; }
                if self.at_end() { return Err(self.err_at(&t, "Missing END IF")); }
                b.push(self.statement()?);
                self.skip_newlines();
            }
            branches.push((c2, b));
        }
        if self.is_kw("ELSE") {
            self.advance();
            self.eat_newline_or_eof()?;
            self.skip_newlines();
            let mut b = Vec::new();
            loop {
                self.skip_newlines();
                if self.is_kw("END") { break; }
                if self.at_end() { return Err(self.err_at(&t, "Missing END IF")); }
                b.push(self.statement()?);
                self.skip_newlines();
            }
            else_body = Some(b);
        }
        self.eat_kw("END")?;
        self.eat_kw("IF")?;
        self.eat_newline_or_eof()?;
        Ok(Stmt::If { branches, else_body, span: Span { line: t.line, col: t.col } })
    }

    fn statement_inline(&mut self) -> Result<Stmt, ParseError> {
        // a statement that does not consume the trailing newline itself
        let e = self.expression()?;
        if matches!(self.peek().kind, TokKind::Assign) {
            self.advance();
            let rhs = self.expression()?;
            let s = self.span();
            return Ok(Stmt::Assign(e, rhs, s));
        }
        let s = self.span();
        Ok(Stmt::ExprStmt(e, s))
    }

    fn for_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("FOR")?;
        if self.is_kw("EACH") { return self.for_each_stmt(t); }
        let var_tok = self.advance();
        let var = match &var_tok.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&var_tok, "expected FOR variable")) };
        self.eat_kw_assign()?;
        let from = self.expression()?;
        self.eat_kw("TO")?;
        let to = self.expression()?;
        let mut step: Option<Expr> = None;
        if self.is_kw("STEP") { self.advance(); step = Some(self.expression()?); }
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let mut body = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_kw("NEXT") || self.at_end() { break; }
            body.push(self.statement()?);
            self.skip_newlines();
        }
        self.eat_kw("NEXT")?;
        // optional variable after NEXT
        if let TokKind::Ident(_) = &self.peek().kind { self.advance(); }
        self.eat_newline_or_eof()?;
        Ok(Stmt::For { var, from, to, step, body, span: Span { line: t.line, col: t.col } })
    }

    fn for_each_stmt(&mut self, t: Token) -> Result<Stmt, ParseError> {
        self.eat_kw("EACH")?;
        let var_tok = self.advance();
        let var = match &var_tok.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&var_tok, "expected FOR EACH variable")) };
        self.eat_kw("IN")?;
        let coll = self.expression()?;
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let mut body = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_kw("NEXT") || self.at_end() { break; }
            body.push(self.statement()?);
            self.skip_newlines();
        }
        self.eat_kw("NEXT")?;
        if let TokKind::Ident(_) = &self.peek().kind { self.advance(); }
        self.eat_newline_or_eof()?;
        Ok(Stmt::ForEach { var, coll, body, span: Span { line: t.line, col: t.col } })
    }

    fn while_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("WHILE")?;
        let cond = self.expression()?;
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let mut body = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_kw("WEND") || self.is_kw("END") || self.at_end() { break; }
            body.push(self.statement()?);
            self.skip_newlines();
        }
        if self.is_kw("WEND") { self.advance(); } else { self.eat_kw("END")?; self.eat_kw("WHILE")?; }
        self.eat_newline_or_eof()?;
        Ok(Stmt::While { cond, body, span: Span { line: t.line, col: t.col } })
    }

    fn do_loop_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("DO")?;
        // optional WHILE/UNTIL pre-condition
        let mut cond: Option<Expr> = None;
        let mut until = false;
        let mut cond_is_pre = true;
        if self.is_kw("WHILE") { self.advance(); cond = Some(self.expression()?); }
        else if self.is_kw("UNTIL") { self.advance(); cond = Some(self.expression()?); until = true; }
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let mut body = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_kw("LOOP") || self.at_end() { break; }
            body.push(self.statement()?);
            self.skip_newlines();
        }
        self.eat_kw("LOOP")?;
        if cond.is_none() {
            if self.is_kw("WHILE") { self.advance(); cond = Some(self.expression()?); }
            else if self.is_kw("UNTIL") { self.advance(); cond = Some(self.expression()?); until = true; }
            cond_is_pre = false;
        }
        self.eat_newline_or_eof()?;
        Ok(Stmt::DoLoop { cond, cond_is_pre, until, body, span: Span { line: t.line, col: t.col } })
    }

    fn select_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("SELECT")?;
        self.eat_kw("CASE")?;
        let subject = self.expression()?;
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let mut cases: Vec<(Vec<Expr>, Vec<Stmt>)> = Vec::new();
        let mut default: Option<Vec<Stmt>> = None;
        loop {
            self.skip_newlines();
            if self.is_kw("END") || self.at_end() { break; }
            self.eat_kw("CASE")?;
            if self.is_kw("ELSE") {
                self.advance();
                self.eat_newline_or_eof()?;
                self.skip_newlines();
                let mut b = Vec::new();
                loop {
                    self.skip_newlines();
                    if self.is_kw("CASE") || self.is_kw("END") || self.at_end() { break; }
                    b.push(self.statement()?);
                    self.skip_newlines();
                }
                default = Some(b);
                continue;
            }
            let mut vals = Vec::new();
            loop {
                let e = self.expression()?;
                vals.push(e);
                if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
            }
            self.eat_newline_or_eof()?;
            self.skip_newlines();
            let mut b = Vec::new();
            loop {
                self.skip_newlines();
                if self.is_kw("CASE") || self.is_kw("END") || self.at_end() { break; }
                b.push(self.statement()?);
                self.skip_newlines();
            }
            cases.push((vals, b));
        }
        self.eat_kw("END")?;
        self.eat_kw("SELECT")?;
        self.eat_newline_or_eof()?;
        Ok(Stmt::Select { subject, cases, default, span: Span { line: t.line, col: t.col } })
    }

    fn function_def(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("FUNCTION")?;
        let name_tok = self.advance();
        let name = match &name_tok.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&name_tok, "expected function name")) };
        let params = self.parse_params()?;
        self.eat_kw("AS")?;
        let ret = self.parse_type_anno()?;
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let body = self.parse_body(&["END"])?;
        self.eat_kw("END")?;
        self.eat_kw("FUNCTION")?;
        self.eat_newline_or_eof()?;
        Ok(Stmt::FunctionDef(FunctionDef { name, params, ret, body, span: Span { line: t.line, col: t.col } }))
    }

    fn sub_def(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("SUB")?;
        let name_tok = self.advance();
        let name = match &name_tok.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&name_tok, "expected sub name")) };
        let params = self.parse_params()?;
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let body = self.parse_body(&["END"])?;
        self.eat_kw("END")?;
        self.eat_kw("SUB")?;
        self.eat_newline_or_eof()?;
        Ok(Stmt::SubDef(SubDef { name, params, body, span: Span { line: t.line, col: t.col } }))
    }

    fn parse_params(&mut self) -> Result<Vec<Param>, ParseError> {
        let mut params = Vec::new();
        if !matches!(self.peek().kind, TokKind::LParen) { return Ok(params); }
        self.advance(); // (
        if matches!(self.peek().kind, TokKind::RParen) { self.advance(); return Ok(params); }
        loop {
            self.skip_newlines();
            let nt = self.advance();
            let name = match &nt.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&nt, "expected parameter name")) };
            let mut ty = TypeAnno::Any;
            if self.is_kw("AS") { self.advance(); ty = self.parse_type_anno()?; }
            params.push(Param { name, ty, span: Span { line: nt.line, col: nt.col } });
            self.skip_newlines();
            if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
        }
        self.skip_newlines();
        if !matches!(self.peek().kind, TokKind::RParen) { return Err(self.err("expected ')'")); }
        self.advance();
        Ok(params)
    }

    fn parse_body(&mut self, terminators: &[&str]) -> Result<Vec<Stmt>, ParseError> {
        let mut body = Vec::new();
        loop {
            self.skip_newlines();
            if self.at_end() { return Err(self.err("unexpected EOF in body")); }
            if self.is_kw("END") || terminators.iter().any(|t| self.is_kw(t)) { break; }
            body.push(self.statement()?);
        }
        Ok(body)
    }

    fn class_def(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("CLASS")?;
        let name_tok = self.advance();
        let name = match &name_tok.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&name_tok, "expected class name")) };
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let mut fields: Vec<(String, TypeAnno, Option<Expr>)> = Vec::new();
        let mut methods: Vec<FunctionDef> = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_kw("END") || self.at_end() { break; }
            if self.is_kw("DIM") {
                self.advance();
                let nt = self.advance();
                let fname = match &nt.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&nt, "expected field name")) };
                let mut ty = TypeAnno::Any;
                if self.is_kw("AS") { self.advance(); ty = self.parse_type_anno()?; }
                let mut init: Option<Expr> = None;
                if matches!(self.peek().kind, TokKind::Assign) { self.advance(); init = Some(self.expression()?); }
                self.eat_newline_or_eof()?;
                fields.push((fname, ty, init));
            } else if self.is_kw("FUNCTION") {
                if let Stmt::FunctionDef(fd) = self.function_def()? { methods.push(fd); }
            } else if self.is_kw("SUB") {
                // represent subs as functions with ret=Any
                if let Stmt::SubDef(sd) = self.sub_def()? {
                    methods.push(FunctionDef { name: sd.name, params: sd.params, ret: TypeAnno::Any, body: sd.body, span: sd.span });
                }
            } else if self.is_kw("CONSTRUCTOR") {
                // CONSTRUCTOR(params) ... END CONSTRUCTOR  => body becomes an implicit method named "NEW"
                self.advance();
                let params = self.parse_params()?;
                self.eat_newline_or_eof()?;
                self.skip_newlines();
                let body = self.parse_body(&["END"])?;
                self.eat_kw("END")?;
                self.eat_kw("CONSTRUCTOR")?;
                self.eat_newline_or_eof()?;
                methods.push(FunctionDef { name: "NEW".to_string(), params, ret: TypeAnno::Any, body, span: Span { line: t.line, col: t.col } });
            } else {
                return Err(self.err("expected DIM/FUNCTION/SUB/CONSTRUCTOR in CLASS body"));
            }
            self.skip_newlines();
        }
        self.eat_kw("END")?;
        self.eat_kw("CLASS")?;
        self.eat_newline_or_eof()?;
        Ok(Stmt::ClassDef(ClassDef { name, fields, methods, span: Span { line: t.line, col: t.col } }))
    }

    fn return_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("RETURN")?;
        if self.check_newline() || self.at_end() {
            self.eat_newline_or_eof()?;
            return Ok(Stmt::Return(None, Span { line: t.line, col: t.col }));
        }
        let e = self.expression()?;
        let s = Span { line: t.line, col: t.col };
        self.eat_newline_or_eof()?;
        Ok(Stmt::Return(Some(e), s))
    }

    fn exit_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("EXIT")?;
        let k = self.advance();
        let s = Span { line: t.line, col: t.col };
        if let TokKind::Keyword(kw) = &k.kind {
            match kw.as_str() {
                "FOR" => { self.eat_newline_or_eof()?; return Ok(Stmt::ExitFor(s)); }
                "WHILE" => { self.eat_newline_or_eof()?; return Ok(Stmt::ExitWhile(s)); }
                "DO" => { self.eat_newline_or_eof()?; return Ok(Stmt::ExitDo(s)); }
                _ => {}
            }
        }
        Err(self.err_at(&k, "expected FOR/WHILE/DO after EXIT"))
    }

    fn try_stmt(&mut self) -> Result<Stmt, ParseError> {
        let t = self.eat_kw("TRY")?;
        self.eat_newline_or_eof()?;
        self.skip_newlines();
        let body = self.parse_body(&["CATCH","FINALLY","END"])?;
        let mut catch_var: Option<String> = None;
        let mut catch_body: Vec<Stmt> = Vec::new();
        let mut finally_body: Option<Vec<Stmt>> = None;
        if self.is_kw("CATCH") {
            self.advance();
            if let TokKind::Ident(n) = &self.peek().kind { catch_var = Some(n.clone()); self.advance(); }
            self.eat_newline_or_eof()?;
            self.skip_newlines();
            catch_body = self.parse_body(&["FINALLY","END"])?;
        }
        if self.is_kw("FINALLY") {
            self.advance();
            self.eat_newline_or_eof()?;
            self.skip_newlines();
            finally_body = Some(self.parse_body(&["END"])?);
        }
        self.eat_kw("END")?;
        self.eat_kw("TRY")?;
        self.eat_newline_or_eof()?;
        Ok(Stmt::TryCatch { body, catch_var, catch_body, finally_body, span: Span { line: t.line, col: t.col } })
    }

    // ---------- GUI block ----------
    fn gui_block(&mut self) -> Result<Stmt, ParseError> {
        let node = self.gui_node()?;
        Ok(Stmt::GuiBlock(node))
    }

    fn gui_node(&mut self) -> Result<GuiNode, ParseError> {
        let t = self.advance(); // WINDOW / BUTTON / ...
        let kind = match &t.kind {
            TokKind::Keyword(k) => k.clone(),
            _ => return Err(self.err_at(&t, "expected GUI element keyword")),
        };
        let mut name: Option<String> = None;
        // optional name token (ident or string literal as label/title)
        if let TokKind::Ident(n) = &self.peek().kind {
            // some nodes use the ident as a binding name
            let known_binding = matches!(kind.as_str(),
                "WINDOW"|"DIALOG"|"TEXTBOX"|"NUMBERBOX"|"TEXTAREA"|"PASSWORD"|
                "CHECKBOX"|"DROPDOWN"|"LISTBOX"|"SLIDER"|"SPINBOX"|"DATEBOX"|"TIMEBOX"|
                "PROGRESSBAR"|"IMAGE"|"TABLEVIEW"|"LISTVIEW"|"TREEVIEW"|"TABCONTROL"|"CHART");
            if known_binding {
                name = Some(n.clone());
                self.advance();
            }
        }
        let mut attrs: Vec<(String, Expr)> = Vec::new();
        let mut events: Vec<(String, String, Vec<Expr>)> = Vec::new();
        let mut children: Vec<GuiNode> = Vec::new();
        // parse attributes/events/children until END <kind>
        loop {
            self.skip_newlines();
            if self.at_end() { return Err(self.err_at(&t, &format!("Missing END {}", kind))); }
            if self.is_kw("END") {
                // check it's END <kind>
                if self.is_kw_at(1, &kind) {
                    self.advance(); self.advance();
                    self.eat_newline_or_eof()?;
                    break;
                } else {
                    return Err(self.err_at(&t, &format!("Expected END {}", kind)));
                }
            }
            // attribute keyword or child element keyword
            let k2 = match &self.peek().kind {
                TokKind::Keyword(k) => k.clone(),
                TokKind::Ident(n) => n.to_uppercase(),
                TokKind::Str(s) => {
                    // bare string label is a TITLE-like attribute for buttons/labels
                    let lit = Expr::StrLit(s.clone(), Span { line: self.peek().line, col: self.peek().col });
                    self.advance();
                    attrs.push(("TEXT".to_string(), lit));
                    self.eat_newline_or_eof()?;
                    continue;
                }
                _ => return Err(self.err("expected attribute or child element")),
            };
            // event handlers
            if matches!(k2.as_str(), "ONCLICK"|"ONCHANGE"|"ONSUBMIT"|"ONCLOSE"|"ONSELECT"|"ONDOUBLECLICK") {
                self.advance();
                let fname = match &self.peek().kind {
                    TokKind::Ident(n) => n.clone(),
                    _ => return Err(self.err("expected handler name after event")),
                };
                self.advance();
                let mut args = Vec::new();
                if matches!(self.peek().kind, TokKind::LParen) {
                    self.advance();
                    if !matches!(self.peek().kind, TokKind::RParen) {
                        loop {
                            self.skip_newlines();
                            args.push(self.expression()?);
                            self.skip_newlines();
                            if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
                        }
                    }
                    if !matches!(self.peek().kind, TokKind::RParen) { return Err(self.err("expected ')'")); }
                    self.advance();
                }
                self.eat_newline_or_eof()?;
                events.push((k2, fname, args));
                continue;
            }
            // is it a nested GUI element keyword?
            if is_gui_element(&k2) {
                // Leaf widgets (LABEL, HEADING, etc.) take a single value and have no END.
                if is_leaf_gui_element(&k2) {
                    let leaf_kind = k2.clone();
                    // consume the keyword
                    self.advance();
                    let mut leaf_attrs: Vec<(String, Expr)> = Vec::new();
                    let mut leaf_name: Option<String> = None;
                    // optional name/text
                    if let TokKind::Str(s) = &self.peek().kind {
                        leaf_attrs.push(("TEXT".to_string(), Expr::StrLit(s.clone(), Span { line: self.peek().line, col: self.peek().col })));
                        self.advance();
                    } else if let TokKind::Ident(n) = &self.peek().kind {
                        leaf_name = Some(n.clone());
                        self.advance();
                    }
                    self.eat_newline_or_eof()?;
                    children.push(GuiNode { kind: leaf_kind, name: leaf_name, span: Span { line: t.line, col: t.col }, attrs: leaf_attrs, children: Vec::new(), events: Vec::new() });
                    continue;
                }
                let child = self.gui_node()?;
                children.push(child);
                continue;
            }
            // otherwise treat as attribute: ATTR value [value...]  (or ATTR name = value)
            self.advance(); // consume attr keyword
            // special-case: SIZE 800, 600  -> tuple-as-list
            if k2 == "SIZE" || k2 == "GRID" {
                let mut vals = Vec::new();
                loop {
                    let v = self.expression()?;
                    vals.push(v);
                    if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
                }
                attrs.push((k2, Expr::ListLit(vals, Span { line: t.line, col: t.col })));
                self.eat_newline_or_eof()?;
                continue;
            }
            // LAYOUT VERTICAL / LAYOUT HORIZONTAL
            if k2 == "LAYOUT" {
                let dir = self.advance();
                let dir_s = match &dir.kind {
                    TokKind::Keyword(s) => s.clone(),
                    TokKind::Ident(s) => s.to_uppercase(),
                    _ => return Err(self.err_at(&dir, "expected VERTICAL/HORIZONTAL")),
                };
                attrs.push(("DIRECTION".to_string(), Expr::StrLit(dir_s, Span { line: dir.line, col: dir.col })));
                self.eat_newline_or_eof()?;
                continue;
            }
            // generic: a single expression value
            if self.check_newline() || self.at_end() {
                attrs.push((k2, Expr::BoolLit(true, Span { line: t.line, col: t.col })));
                self.eat_newline_or_eof()?;
                continue;
            }
            let v = self.expression()?;
            // multi-value attrs (COLS a, b, c) - keep as list
            if matches!(self.peek().kind, TokKind::Comma) {
                let mut all = vec![v];
                while matches!(self.peek().kind, TokKind::Comma) {
                    self.advance();
                    all.push(self.expression()?);
                }
                attrs.push((k2.clone(), Expr::ListLit(all, Span { line: t.line, col: t.col })));
            } else {
                attrs.push((k2.clone(), v));
            }
            self.eat_newline_or_eof()?;
        }
        Ok(GuiNode { kind, name, span: Span { line: t.line, col: t.col }, attrs, children, events })
    }

    // ---------- Expressions ----------
    fn expression(&mut self) -> Result<Expr, ParseError> { self.or_expr() }

    fn or_expr(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.and_expr()?;
        while self.is_kw("OR") || matches!(self.peek().kind, TokKind::Or) {
            self.advance();
            let right = self.and_expr()?;
            let s = Span { line: self.peek().line, col: self.peek().col };
            left = Expr::Binary("OR".into(), Box::new(left), Box::new(right), s);
        }
        Ok(left)
    }
    fn and_expr(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.not_expr()?;
        while self.is_kw("AND") || matches!(self.peek().kind, TokKind::And) {
            self.advance();
            let right = self.not_expr()?;
            let s = Span { line: self.peek().line, col: self.peek().col };
            left = Expr::Binary("AND".into(), Box::new(left), Box::new(right), s);
        }
        Ok(left)
    }
    fn not_expr(&mut self) -> Result<Expr, ParseError> {
        if self.is_kw("NOT") || matches!(self.peek().kind, TokKind::Not) {
            let t = self.advance();
            let e = self.not_expr()?;
            return Ok(Expr::Unary("NOT".into(), Box::new(e), Span { line: t.line, col: t.col }));
        }
        self.cmp_expr()
    }
    fn cmp_expr(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.add_expr()?;
        loop {
            let op = match &self.peek().kind {
                TokKind::Eq => "==", TokKind::Assign => "==",
                TokKind::Neq => "<>", TokKind::Lt => "<",
                TokKind::Gt => ">", TokKind::Le => "<=", TokKind::Ge => ">=",
                _ => break,
            };
            let t = self.advance();
            let right = self.add_expr()?;
            left = Expr::Binary(op.into(), Box::new(left), Box::new(right), Span { line: t.line, col: t.col });
        }
        Ok(left)
    }
    fn add_expr(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.mul_expr()?;
        loop {
            let op = match &self.peek().kind {
                TokKind::Plus => "+", TokKind::Minus => "-",
                _ => break,
            };
            let t = self.advance();
            let right = self.mul_expr()?;
            left = Expr::Binary(op.into(), Box::new(left), Box::new(right), Span { line: t.line, col: t.col });
        }
        Ok(left)
    }
    fn mul_expr(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.unary_expr()?;
        loop {
            let op = match &self.peek().kind {
                TokKind::Star => "*", TokKind::Slash => "/", TokKind::Percent => "%",
                _ => break,
            };
            // MOD keyword
            let t = self.advance();
            let right = self.unary_expr()?;
            left = Expr::Binary(op.into(), Box::new(left), Box::new(right), Span { line: t.line, col: t.col });
        }
        // MOD keyword
        if self.is_kw("MOD") {
            let t = self.advance();
            let right = self.unary_expr()?;
            left = Expr::Binary("MOD".into(), Box::new(left), Box::new(right), Span { line: t.line, col: t.col });
        }
        Ok(left)
    }
    fn unary_expr(&mut self) -> Result<Expr, ParseError> {
        if matches!(self.peek().kind, TokKind::Minus) {
            let t = self.advance();
            let e = self.unary_expr()?;
            return Ok(Expr::Unary("-".into(), Box::new(e), Span { line: t.line, col: t.col }));
        }
        if matches!(self.peek().kind, TokKind::Plus) {
            self.advance();
            return self.unary_expr();
        }
        self.postfix_expr()
    }
    fn postfix_expr(&mut self) -> Result<Expr, ParseError> {
        let mut e = self.primary()?;
        loop {
            match &self.peek().kind {
                TokKind::Dot => {
                    self.advance();
                    let m = self.advance();
                    let name = match &m.kind {
                        TokKind::Ident(n) => n.clone(),
                        TokKind::Keyword(k) => k.to_lowercase(),
                        _ => return Err(self.err_at(&m, "expected member name after '.'")),
                    };
                    if matches!(self.peek().kind, TokKind::LParen) {
                        self.advance();
                        let mut args = Vec::new();
                        if !matches!(self.peek().kind, TokKind::RParen) {
                            loop {
                                self.skip_newlines();
                                args.push(self.expression()?);
                                self.skip_newlines();
                                if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
                            }
                        }
                        if !matches!(self.peek().kind, TokKind::RParen) { return Err(self.err("expected ')'")); }
                        self.advance();
                        e = Expr::MethodCall(Box::new(e), name, args, Span { line: m.line, col: m.col });
                    } else {
                        e = Expr::Member(Box::new(e), name, Span { line: m.line, col: m.col });
                    }
                }
                TokKind::LBrack => {
                    self.advance();
                    let idx = self.expression()?;
                    if !matches!(self.peek().kind, TokKind::RBrack) { return Err(self.err("expected ']'")); }
                    self.advance();
                    let s = Span { line: self.peek().line, col: self.peek().col };
                    e = Expr::Index(Box::new(e), Box::new(idx), s);
                }
                TokKind::LParen => {
                    // bare call on an identifier (must be Ident)
                    if let Expr::Ident(n, s) = &e {
                        let name = n.clone(); let span = s.clone();
                        self.advance();
                        let mut args = Vec::new();
                        if !matches!(self.peek().kind, TokKind::RParen) {
                            loop {
                                self.skip_newlines();
                                args.push(self.expression()?);
                                self.skip_newlines();
                                if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
                            }
                        }
                        if !matches!(self.peek().kind, TokKind::RParen) { return Err(self.err("expected ')'")); }
                        self.advance();
                        e = Expr::Call(name, args, span);
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        let t = self.peek().clone();
        match &t.kind {
            TokKind::Int(v) => { self.advance(); Ok(Expr::IntLit(*v, Span { line: t.line, col: t.col })) }
            TokKind::Float(v) => { self.advance(); Ok(Expr::FloatLit(*v, Span { line: t.line, col: t.col })) }
            TokKind::Str(s) => {
                self.advance();
                // detect string interpolation: contains "{...}"
                if s.contains('{') && s.contains('}') && has_interp(s) {
                    Ok(Expr::InterpStr(s.clone(), Span { line: t.line, col: t.col }))
                } else {
                    Ok(Expr::StrLit(s.clone(), Span { line: t.line, col: t.col }))
                }
            }
            TokKind::Keyword(k) => {
                // Allow type keywords (STRING, INT, etc.) to be used as library
                // names when followed by '.' — e.g. STRING.UPPER(...)
                if matches!(k.as_str(), "STRING"|"INT"|"FLOAT"|"BOOL"|"LIST"|"DICT") && matches!(self.peek_at(1).kind, TokKind::Dot) {
                    self.advance();
                    return Ok(Expr::Ident(k.clone(), Span { line: t.line, col: t.col }));
                }
                match k.as_str() {
                    "TRUE" => { self.advance(); Ok(Expr::BoolLit(true, Span { line: t.line, col: t.col })) }
                    "FALSE" => { self.advance(); Ok(Expr::BoolLit(false, Span { line: t.line, col: t.col })) }
                    "NULL" | "NOTHING" => { self.advance(); Ok(Expr::NullLit(Span { line: t.line, col: t.col })) }
                    "NEW" => {
                        // NEW ClassName(args)
                        self.advance();
                        let cn = self.advance();
                        let cname = match &cn.kind { TokKind::Ident(n) => n.clone(), _ => return Err(self.err_at(&cn, "expected class name after NEW")) };
                        let mut args = Vec::new();
                        if matches!(self.peek().kind, TokKind::LParen) {
                            self.advance();
                            if !matches!(self.peek().kind, TokKind::RParen) {
                                loop {
                                    self.skip_newlines();
                                    args.push(self.expression()?);
                                    self.skip_newlines();
                                    if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
                                }
                            }
                            if !matches!(self.peek().kind, TokKind::RParen) { return Err(self.err("expected ')'")); }
                            self.advance();
                        }
                        // represent as Call("__new__<ClassName>", args)
                        Ok(Expr::Call(format!("__new__{}", cname), args, Span { line: t.line, col: t.col }))
                    }
                    _ => Err(self.err_at(&t, &format!("unexpected keyword '{}'", k))),
                }
            }
            TokKind::Ident(_) => { self.advance(); Ok(Expr::Ident(match &t.kind { TokKind::Ident(n) => n.clone(), _ => unreachable!() }, Span { line: t.line, col: t.col })) }
            TokKind::LParen => {
                self.advance();
                let e = self.expression()?;
                if !matches!(self.peek().kind, TokKind::RParen) { return Err(self.err("expected ')'")); }
                self.advance();
                Ok(Expr::Paren(Box::new(e), Span { line: t.line, col: t.col }))
            }
            TokKind::LBrack => {
                self.advance();
                let mut items = Vec::new();
                self.skip_newlines();
                if !matches!(self.peek().kind, TokKind::RBrack) {
                    loop {
                        self.skip_newlines();
                        items.push(self.expression()?);
                        self.skip_newlines();
                        if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
                    }
                }
                self.skip_newlines();
                if !matches!(self.peek().kind, TokKind::RBrack) { return Err(self.err("expected ']'")); }
                self.advance();
                Ok(Expr::ListLit(items, Span { line: t.line, col: t.col }))
            }
            TokKind::LBrace => {
                self.advance();
                let mut pairs = Vec::new();
                self.skip_newlines();
                if !matches!(self.peek().kind, TokKind::RBrace) {
                    loop {
                        self.skip_newlines();
                        let kt = self.advance();
                        let key = match &kt.kind {
                            TokKind::Str(s) => s.clone(),
                            TokKind::Ident(n) => n.clone(),
                            TokKind::Keyword(k) => k.to_lowercase(),
                            _ => return Err(self.err_at(&kt, "expected dictionary key")),
                        };
                        if !matches!(self.peek().kind, TokKind::Colon) { return Err(self.err("expected ':' in dict literal")); }
                        self.advance();
                        let v = self.expression()?;
                        pairs.push((key, v));
                        self.skip_newlines();
                        if matches!(self.peek().kind, TokKind::Comma) { self.advance(); } else { break; }
                    }
                }
                self.skip_newlines();
                if !matches!(self.peek().kind, TokKind::RBrace) { return Err(self.err("expected '}'")); }
                self.advance();
                Ok(Expr::DictLit(pairs, Span { line: t.line, col: t.col }))
            }
            _ => Err(self.err_at(&t, &format!("unexpected token {}", t.kind))),
        }
    }
}

fn has_interp(s: &str) -> bool {
    // true if string contains a "{expr}" interpolation segment where expr
    // starts with an identifier character (letter or underscore). This avoids
    // treating JSON-like content such as {"key":"value"} as interpolation.
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' && i + 1 < bytes.len() {
            let next = bytes[i + 1] as char;
            if next.is_alphabetic() || next == '_' {
                // find the closing }
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b'}' { j += 1; }
                if j < bytes.len() && j > i + 1 { return true; }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    false
}

pub fn is_gui_element(kw: &str) -> bool {
    matches!(kw,
        "WINDOW"|"DIALOG"|"PANEL"|"GROUP"|"TABCONTROL"|"SPLITTER"|
        "ROW"|"COLUMN"|"GRID"|"STACK"|"LAYOUT"|
        "LABEL"|"HEADING"|"TEXTAREA"|"TEXTBOX"|"PASSWORD"|"NUMBERBOX"|
        "CHECKBOX"|"RADIOGROUP"|"DROPDOWN"|"LISTBOX"|
        "DATEBOX"|"TIMEBOX"|"BUTTON"|"SLIDER"|"SPINBOX"|
        "IMAGE"|"ICON"|"PROGRESSBAR"|"BADGE"|
        "TABLEVIEW"|"TREEVIEW"|"LISTVIEW"|
        "MENUBAR"|"TOOLBAR"|"CONTEXTMENU"|"MENU"|"MENUITEM"|
        "FILEPICKER"|"FOLDERPICKER"|"COLORPICKER"|
        "ALERT"|"NOTIFICATION"|"TOOLTIP"|"CHART"|"TAB"
    )
}

/// Leaf GUI elements that take a single value (or name) and have no END marker.
pub fn is_leaf_gui_element(kw: &str) -> bool {
    matches!(kw,
        "LABEL"|"HEADING"|"BADGE"|"ICON"|"ALERT"|"NOTIFICATION"|"TOOLTIP"|"MENUITEM"|
        "TABLEVIEW"|"LISTVIEW"|"IMAGE"|"PROGRESSBAR"|"CHART"|
        "DATEBOX"|"TIMEBOX"|"DROPDOWN"|"LISTBOX"|"SLIDER"|"SPINBOX"|"CHECKBOX"|
        "FILEPICKER"|"FOLDERPICKER"|"COLORPICKER"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_dim() {
        let m = Parser::parse_file("t.bas", "DIM x AS INT = 10\n").unwrap();
        assert_eq!(m.statements.len(), 1);
    }
    #[test]
    fn parse_if_block() {
        let src = "IF x > 5 THEN\n  PRINT \"big\"\nELSE\n  PRINT \"small\"\nEND IF\n";
        let m = Parser::parse_file("t.bas", src).unwrap();
        assert!(matches!(m.statements[0], Stmt::If { .. }));
    }
    #[test]
    fn parse_function() {
        let src = "FUNCTION ADD(a AS INT, b AS INT) AS INT\n  RETURN a + b\nEND FUNCTION\n";
        let m = Parser::parse_file("t.bas", src).unwrap();
        assert!(matches!(m.statements[0], Stmt::FunctionDef(_)));
    }
    #[test]
    fn parse_class() {
        let src = "CLASS Patient\n  DIM name AS STRING\n  FUNCTION IS_ADULT() AS BOOL\n    RETURN age >= 18\n  END FUNCTION\nEND CLASS\n";
        let m = Parser::parse_file("t.bas", src).unwrap();
        assert!(matches!(m.statements[0], Stmt::ClassDef(_)));
    }
    #[test]
    fn parse_gui() {
        let src = "WINDOW Main\n  TITLE \"Hi\"\n  SIZE 800, 600\n  LAYOUT VERTICAL\n    HEADING \"Hello\"\n    TEXTBOX patient_name\n      LABEL \"Name\"\n    END TEXTBOX\n    BUTTON \"Save\"\n      ONCLICK SAVE_PATIENT()\n    END BUTTON\n  END LAYOUT\nEND WINDOW\n";
        let m = Parser::parse_file("t.bas", src).unwrap();
        assert!(matches!(m.statements[0], Stmt::GuiBlock(_)));
    }
}
