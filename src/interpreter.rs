//! QBX interpreter: evaluates the AST.
//!
//! The interpreter owns:
//! - a `ScopeStack` for variables,
//! - tables of user functions, subs, and classes,
//! - a registry of builtin libraries (MATH/STRING/DATE/FILE/JSON/HTTP/SYSTEM/DB),
//! - a queue of pending GUI windows (consumed by the GUI runtime).

use crate::ast::*;
use crate::database;
use crate::scope::ScopeStack;
use crate::stdlib;
use crate::stdlib_dispatch::MethodContext;
use crate::value::{default_for, Value, as_int, as_float, as_str, as_bool, Callable, CallableKind, Object, BuiltinFn};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct RuntimeError {
    pub line: usize,
    pub col: usize,
    pub category: String,
    pub msg: String,
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{} ERROR [{}]: {}", self.line, self.col, self.category, self.msg)
    }
}

/// Control-flow signals used to unwind RETURN / EXIT out of nested statement blocks.
enum Signal {
    None,
    Return(Value),
    ExitFor,
    ExitWhile,
    ExitDo,
    Error(RuntimeError),
}

/// A scheduled GUI window parsed from the source, to be realised by the GUI runtime.
#[derive(Clone)]
pub struct PendingWindow {
    pub node: GuiNode,
}

pub struct Interpreter {
    pub scopes: ScopeStack,
    pub functions: HashMap<String, FunctionDef>,    // upper-cased name
    pub subs: HashMap<String, SubDef>,
    pub classes: HashMap<String, ClassDef>,
    pub windows: Vec<PendingWindow>,
    pub filename: String,
    pub stdout: Rc<RefCell<String>>, // captured PRINT output for tests / console mode
    pub stdin_lines: Rc<RefCell<Vec<String>>>,
    pub use_stdout: bool,
    pub max_steps: Rc<RefCell<usize>>,
}

impl Interpreter {
    pub fn new(filename: &str) -> Self {
        Interpreter {
            scopes: ScopeStack::new(),
            functions: HashMap::new(),
            subs: HashMap::new(),
            classes: HashMap::new(),
            windows: Vec::new(),
            filename: filename.to_string(),
            stdout: Rc::new(RefCell::new(String::new())),
            stdin_lines: Rc::new(RefCell::new(Vec::new())),
            use_stdout: false,
            max_steps: Rc::new(RefCell::new(0)),
        }
    }

    pub fn with_stdout(mut self) -> Self { self.use_stdout = true; self }

    /// Run the whole module: register top-level defs, run module-level code.
    pub fn run(&mut self, module: &Module) -> Result<(), RuntimeError> {
        // First pass: register functions, subs, classes; collect windows; queue module-level statements.
        let mut top_stmts = Vec::new();
        for s in &module.statements {
            match s {
                Stmt::FunctionDef(fd) => { self.functions.insert(fd.name.to_uppercase(), fd.clone()); }
                Stmt::SubDef(sd) => { self.subs.insert(sd.name.to_uppercase(), sd.clone()); }
                Stmt::ClassDef(cd) => { self.classes.insert(cd.name.to_uppercase(), cd.clone()); }
                Stmt::GuiBlock(node) => {
                    if node.kind == "WINDOW" || node.kind == "DIALOG" {
                        self.windows.push(PendingWindow { node: node.clone() });
                    }
                }
                other => top_stmts.push(other.clone()),
            }
        }
        // Execute module-level statements.
        for s in &top_stmts {
            match self.exec_stmt(s) {
                Signal::None => {}
                Signal::Return(_) => break,
                Signal::Error(e) => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn borrow_stdout(&self) -> String { self.stdout.borrow().clone() }
    pub fn feed_stdin(&self, lines: Vec<String>) { *self.stdin_lines.borrow_mut() = lines; }

    /// Public entry point used by the GUI runtime to dispatch an event handler.
    pub fn call_handler(&mut self, name: &str, args: &[Value]) -> Result<Value, RuntimeError> {
        call_user(self, name, args)
    }
    pub fn invoke_func_pub(&mut self, fd: &FunctionDef, args: &[Value]) -> Result<Value, RuntimeError> {
        self.invoke_func(fd, args, &Span { line: 0, col: 0 })
    }
    pub fn invoke_sub_pub(&mut self, sd: &SubDef, args: &[Value]) -> Result<(), RuntimeError> {
        self.invoke_sub(sd, args, &Span { line: 0, col: 0 })
    }

    // ---------------- statements ----------------
    fn exec_stmt(&mut self, s: &Stmt) -> Signal {
        match s {
            Stmt::Dim { name, ty, init, is_global, span } => {
                let v = match init {
                    Some(e) => match self.eval(e) {
                        Ok(v) => v,
                        Err(e) => return Signal::Error(e),
                    },
                    None => {
                        // Auto-instantiate class types with no initialiser.
                        if let TypeAnno::Class(cn) = ty {
                            match self.instantiate(cn, &[], span) {
                                Ok(v) => v,
                                Err(e) => return Signal::Error(e),
                            }
                        } else {
                            default_for(ty)
                        }
                    }
                };
                // type-check (lenient: only flag obvious mismatches); allow Null for class types
                if !matches!(ty, TypeAnno::Any) && !v.matches_type(ty) && !matches!(v, Value::Null) {
                    return Signal::Error(rt(span, "TypeError", format!("Expected {} but received {}", ty.name(), v.type_name())));
                }
                if *is_global {
                    // GLOBAL inside a function re-binds to existing global (no re-init),
                    // and marks it writable from this routine.
                    if self.scopes.in_call() {
                        if self.scopes.global.has(name) {
                            self.scopes.allow_global_write(name);
                        } else {
                            // declaring a new global from inside a routine
                            self.scopes.declare_global(name, v);
                            self.scopes.allow_global_write(name);
                        }
                    } else {
                        self.scopes.declare_global(name, v);
                    }
                } else {
                    // shadowing warning
                    if self.scopes.has(name) && self.scopes.in_call() {
                        eprintln!("warning: {}:{} local variable '{}' shadows an outer variable", span.line, span.col, name);
                    }
                    self.scopes.declare(name, v, false);
                }
                Signal::None
            }
            Stmt::Assign(lhs, rhs, span) => {
                let v = match self.eval(rhs) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                match self.assign_lvalue(lhs, v.clone()) {
                    Ok(()) => Signal::None,
                    Err(e) => Signal::Error(e),
                }
            }
            Stmt::ExprStmt(e, _) => {
                match self.eval(e) { Ok(_) => (), Err(e) => return Signal::Error(e) }
                Signal::None
            }
            Stmt::Print(args, _) => {
                let mut out = String::new();
                for (i, a) in args.iter().enumerate() {
                    if i > 0 { out.push(' '); }
                    match self.eval(a) {
                        Ok(v) => out.push_str(&v.to_display()),
                        Err(e) => return Signal::Error(e),
                    }
                }
                if self.use_stdout { println!("{}", out); }
                {
                    let mut buf = self.stdout.borrow_mut();
                    buf.push_str(&out); buf.push('\n');
                }
                Signal::None
            }
            Stmt::Input(var, prompt, span) => {
                if let Some(p) = prompt {
                    if let Ok(v) = self.eval(p) {
                        let s = v.to_display();
                        if self.use_stdout { print!("{}", s); }
                        let mut buf = self.stdout.borrow_mut(); buf.push_str(&s);
                    }
                }
                let line = if !self.stdin_lines.borrow().is_empty() {
                    self.stdin_lines.borrow_mut().remove(0)
                } else if self.use_stdout {
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                    let mut s = String::new();
                    if std::io::stdin().read_line(&mut s).is_ok() { s.trim_end_matches('\n').to_string() } else { String::new() }
                } else { String::new() };
                let v = if let Ok(i) = line.parse::<i64>() { Value::Int(i) }
                    else if let Ok(f) = line.parse::<f64>() { Value::Float(f) }
                    else { Value::Str(line) };
                let _: Result<(), String> = self.scopes.assign(var, v.clone()).or_else(|_| { self.scopes.declare(var, v, false); Ok(()) });
                let _ = span; Signal::None
            }
            Stmt::If { branches, else_body, .. } => {
                for (cond, body) in branches {
                    match self.eval(cond) {
                        Ok(v) => {
                            if v.is_truthy().unwrap_or(false) {
                                return self.exec_block(body);
                            }
                        }
                        Err(e) => return Signal::Error(e),
                    }
                }
                if let Some(b) = else_body { return self.exec_block(b); }
                Signal::None
            }
            Stmt::For { var, from, to, step, body, .. } => {
                let start = match self.eval(from) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                let end = match self.eval(to) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                let st = match step { Some(e) => match self.eval(e) { Ok(v) => v, Err(e) => return Signal::Error(e) }, None => Value::Int(1) };
                let mut i = as_float(&start).unwrap_or(0.0);
                let endv = as_float(&end).unwrap_or(0.0);
                let stepv = as_float(&st).unwrap_or(1.0);
                // initialise loop var
                let _: Result<(), String> = self.scopes.assign(var, start.clone()).or_else(|_| { self.scopes.declare(var, start.clone(), false); Ok(()) });
                while (stepv > 0.0 && i <= endv) || (stepv < 0.0 && i >= endv) {
                    let _ = self.scopes.assign(var, Value::Float(i));
                    match self.exec_block(body) {
                        Signal::None => {}
                        Signal::ExitFor => return Signal::None,
                        Signal::ExitWhile | Signal::ExitDo => return Signal::None,
                        Signal::Return(v) => return Signal::Return(v),
                        Signal::Error(e) => return Signal::Error(e),
                    }
                    i += stepv;
                }
                Signal::None
            }
            Stmt::ForEach { var, coll, body, .. } => {
                let c = match self.eval(coll) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                let items: Vec<Value> = match &c {
                    Value::List(l) => l.borrow().clone(),
                    Value::Dict(d) => d.borrow().iter().map(|(k, _)| Value::Str(k.clone())).collect(),
                    _ => return Signal::Error(RuntimeError { line: 0, col: 0, category: "TypeError".to_string(), msg: format!("FOR EACH expects LIST or DICT, got {}", c.type_name()) }),
                };
                for it in items {
                    let _: Result<(), String> = self.scopes.assign(var, it.clone()).or_else(|_| { self.scopes.declare(var, it.clone(), false); Ok(()) });
                    match self.exec_block(body) {
                        Signal::None => {}
                        Signal::ExitFor => return Signal::None,
                        Signal::Return(v) => return Signal::Return(v),
                        Signal::Error(e) => return Signal::Error(e),
                        _ => {}
                    }
                }
                Signal::None
            }
            Stmt::While { cond, body, .. } => {
                loop {
                    let v = match self.eval(cond) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                    if !v.is_truthy().unwrap_or(false) { break; }
                    match self.exec_block(body) {
                        Signal::None => {}
                        Signal::ExitWhile => return Signal::None,
                        Signal::Return(v) => return Signal::Return(v),
                        Signal::Error(e) => return Signal::Error(e),
                        _ => {}
                    }
                }
                Signal::None
            }
            Stmt::DoLoop { cond, cond_is_pre, until, body, .. } => {
                loop {
                    if *cond_is_pre {
                        if let Some(c) = cond {
                            let v = match self.eval(c) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                            let t = v.is_truthy().unwrap_or(false);
                            if (*until && t) || (!*until && !t) { break; }
                        }
                    }
                    match self.exec_block(body) {
                        Signal::None => {}
                        Signal::ExitDo => return Signal::None,
                        Signal::Return(v) => return Signal::Return(v),
                        Signal::Error(e) => return Signal::Error(e),
                        _ => {}
                    }
                    if !*cond_is_pre {
                        if let Some(c) = cond {
                            let v = match self.eval(c) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                            let t = v.is_truthy().unwrap_or(false);
                            if (*until && t) || (!*until && !t) { break; }
                        }
                    }
                }
                Signal::None
            }
            Stmt::Select { subject, cases, default, .. } => {
                let s = match self.eval(subject) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                for (vals, body) in cases {
                    for v in vals {
                        let cv = match self.eval(v) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                        if stdlib::value_eq(&s, &cv) {
                            return self.exec_block(body);
                        }
                    }
                }
                if let Some(b) = default { return self.exec_block(b); }
                Signal::None
            }
            Stmt::ExitFor(_) => Signal::ExitFor,
            Stmt::ExitWhile(_) => Signal::ExitWhile,
            Stmt::ExitDo(_) => Signal::ExitDo,
            Stmt::Return(e, _) => {
                let v = match e { Some(e) => match self.eval(e) { Ok(v) => v, Err(e) => return Signal::Error(e) }, None => Value::Null };
                Signal::Return(v)
            }
            Stmt::FunctionDef(_) | Stmt::SubDef(_) | Stmt::ClassDef(_) | Stmt::GuiBlock(_) => Signal::None,
            Stmt::TryCatch { body, catch_var, catch_body, finally_body, .. } => {
                let sig = self.exec_block(body);
                match sig {
                    Signal::Error(e) => {
                        // bind caught value
                        if let Some(name) = catch_var {
                            self.scopes.declare(name, Value::Str(e.msg.clone()), false);
                        }
                        let sig2 = self.exec_block(catch_body);
                        if let Some(fb) = finally_body {
                            let _ = self.exec_block(fb);
                        }
                        sig2
                    }
                    other => {
                        if let Some(fb) = finally_body {
                            let _ = self.exec_block(fb);
                        }
                        other
                    }
                }
            }
            Stmt::Throw(e, span) => {
                let v = match self.eval(e) { Ok(v) => v, Err(e) => return Signal::Error(e) };
                let msg = as_str(&v).unwrap_or_else(|_| v.to_display());
                Signal::Error(rt_span(span, "UserError", msg))
            }
        }
    }

    fn exec_block(&mut self, body: &[Stmt]) -> Signal {
        for s in body {
            match self.exec_stmt(s) {
                Signal::None => {}
                other => return other,
            }
        }
        Signal::None
    }

    // ---------------- assignment ----------------
    fn assign_lvalue(&mut self, lhs: &Expr, v: Value) -> Result<(), RuntimeError> {
        let span = expr_span(lhs);
        match lhs {
            Expr::Ident(name, _) => {
                self.scopes.assign(name, v).map_err(|e| rt_span(&span, "AssignmentError", e))
            }
            Expr::Index(obj, idx, _) => {
                let target = self.eval(obj)?;
                let i = self.eval(idx)?;
                match &target {
                    Value::List(l) => {
                        let mut list = l.borrow_mut();
                        let n = as_int(&i).map_err(|e| rt_span(&span, "TypeError", e))? as usize;
                        if n >= list.len() { return Err(rt_span(&span, "IndexError", format!("index {} out of range (len {})", n, list.len()))); }
                        list[n] = v;
                        Ok(())
                    }
                    Value::Dict(d) => {
                        let key = as_str(&i).map_err(|e| rt_span(&span, "TypeError", e))?;
                        let mut dict = d.borrow_mut();
                        if let Some(p) = dict.iter_mut().find(|(k, _)| *k == key) { p.1 = v; }
                        else { dict.push((key, v)); }
                        Ok(())
                    }
                    _ => Err(rt_span(&span, "TypeError", format!("cannot index {}", target.type_name()))),
                }
            }
            Expr::Member(obj, name, _) => {
                let target = self.eval(obj)?;
                match &target {
                    Value::Dict(d) => {
                        let mut dict = d.borrow_mut();
                        if let Some(p) = dict.iter_mut().find(|(k, _)| k == name) { p.1 = v; }
                        else { dict.push((name.clone(), v)); }
                        Ok(())
                    }
                    Value::Class(o) => {
                        o.borrow_mut().fields.insert(name.to_uppercase(), v);
                        Ok(())
                    }
                    _ => Err(rt_span(&span, "TypeError", format!("cannot set member on {}", target.type_name()))),
                }
            }
            _ => Err(rt_span(&span, "AssignmentError", "invalid assignment target".into())),
        }
    }

    // ---------------- expressions ----------------
    fn eval(&mut self, e: &Expr) -> Result<Value, RuntimeError> {
        match e {
            Expr::IntLit(v, _) => Ok(Value::Int(*v)),
            Expr::FloatLit(v, _) => Ok(Value::Float(*v)),
            Expr::StrLit(s, _) => Ok(Value::Str(s.clone())),
            Expr::BoolLit(b, _) => Ok(Value::Bool(*b)),
            Expr::NullLit(_) => Ok(Value::Null),
            Expr::InterpStr(tpl, span) => self.eval_interp(tpl, span),
            Expr::Ident(name, span) => {
                if let Some(v) = self.scopes.get(name) { Ok(v) }
                else { Err(rt_span(span, "NameError", format!("Undefined variable '{}'", name))) }
            }
            Expr::Paren(e, _) => self.eval(e),
            Expr::ListLit(items, _) => {
                let mut out = Vec::new();
                for it in items { out.push(self.eval(it)?); }
                Ok(Value::List(Rc::new(RefCell::new(out))))
            }
            Expr::DictLit(pairs, _) => {
                let mut out: Vec<(String, Value)> = Vec::new();
                for (k, e) in pairs {
                    let v = self.eval(e)?;
                    if let Some(p) = out.iter_mut().find(|(ek, _)| ek == k) { p.1 = v; }
                    else { out.push((k.clone(), v)); }
                }
                Ok(Value::Dict(Rc::new(RefCell::new(out))))
            }
            Expr::Index(obj, idx, span) => {
                let o = self.eval(obj)?;
                let i = self.eval(idx)?;
                match &o {
                    Value::List(l) => {
                        let n = as_int(&i).map_err(|e| rt_span(span, "TypeError", e))? as i64;
                        let list = l.borrow();
                        let len = list.len() as i64;
                        let idx = if n < 0 { n + len } else { n };
                        if idx < 0 || idx >= len { return Err(rt_span(span, "IndexError", format!("list index {} out of range (len {})", n, len))); }
                        Ok(list[idx as usize].clone())
                    }
                    Value::Dict(d) => {
                        let key = as_str(&i).map_err(|e| rt_span(span, "TypeError", e))?;
                        Ok(d.borrow().iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or(Value::Null))
                    }
                    Value::Str(s) => {
                        let n = as_int(&i).map_err(|e| rt_span(span, "TypeError", e))? as i64;
                        let chars: Vec<char> = s.chars().collect();
                        if n < 0 || n >= chars.len() as i64 { return Err(rt_span(span, "IndexError", "string index out of range".into())); }
                        Ok(Value::Str(chars[n as usize].to_string()))
                    }
                    _ => Err(rt_span(span, "TypeError", format!("cannot index {}", o.type_name()))),
                }
            }
            Expr::Member(obj, name, span) => {
                let o = self.eval(obj)?;
                // First try collection property access (COUNT, KEYS, VALUES, etc.)
                let mup = name.to_uppercase();
                match &o {
                    Value::List(l) => {
                        match mup.as_str() {
                            "COUNT" => return Ok(Value::Int(l.borrow().len() as i64)),
                            _ => {}
                        }
                    }
                    Value::Dict(d) => {
                        match mup.as_str() {
                            "COUNT" => return Ok(Value::Int(d.borrow().len() as i64)),
                            "KEYS" => {
                                let keys: Vec<Value> = d.borrow().iter().map(|(k, _)| Value::Str(k.clone())).collect();
                                return Ok(Value::List(Rc::new(RefCell::new(keys))));
                            }
                            "VALUES" => {
                                let vals: Vec<Value> = d.borrow().iter().map(|(_, v)| v.clone()).collect();
                                return Ok(Value::List(Rc::new(RefCell::new(vals))));
                            }
                            _ => {}
                        }
                    }
                    Value::Str(s) => {
                        match mup.as_str() {
                            "LEN" => return Ok(Value::Int(s.chars().count() as i64)),
                            _ => {}
                        }
                    }
                    _ => {}
                }
                match &o {
                    Value::Dict(d) => {
                        Ok(d.borrow().iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone()).unwrap_or(Value::Null))
                    }
                    Value::Class(c) => {
                        Ok(c.borrow().fields.get(&name.to_uppercase()).cloned().unwrap_or(Value::Null))
                    }
                    _ => Err(rt_span(span, "TypeError", format!("cannot access member '{}' on {}", name, o.type_name()))),
                }
            }
            Expr::MethodCall(recv, method, args, span) => {
                // First try to evaluate receiver; if it's a special "module" like DB/FILE/JSON/HTTP/MATH/STRING/DATE/SYSTEM/CHART,
                // dispatch into the stdlib table.
                // Special-case: receiver is an Ident with a known library name.
                if let Expr::Ident(libname, _) = recv.as_ref() {
                    let up = libname.to_uppercase();
                    if is_library(&up) {
                        let mut argv: Vec<Value> = Vec::new();
                        for a in args { argv.push(self.eval(a)?); }
                        return self.call_library(&up, method, &argv, span);
                    }
                    // Could also be a class method call on a variable: dispatch via collection/method dispatcher
                    let v = self.eval(recv)?;
                    let mut argv: Vec<Value> = Vec::new();
                    for a in args { argv.push(self.eval(a)?); }
                    return self.dispatch_method(&v, method, &argv, span);
                }
                let v = self.eval(recv)?;
                let mut argv: Vec<Value> = Vec::new();
                for a in args { argv.push(self.eval(a)?); }
                self.dispatch_method(&v, method, &argv, span)
            }
            Expr::Call(name, args, span) => {
                // Special: NEW ClassName(args) -> __new__ClassName
                if name.starts_with("__new__") {
                    let cn = name.trim_start_matches("__new__");
                    let mut argv: Vec<Value> = Vec::new();
                    for a in args { argv.push(self.eval(a)?); }
                    return self.instantiate(cn, &argv, span);
                }
                // bare call: user function/sub/builtin
                let mut argv: Vec<Value> = Vec::new();
                for a in args { argv.push(self.eval(a)?); }
                self.call_named(name, &argv, span)
            }
            Expr::Unary(op, e, span) => {
                let v = self.eval(e)?;
                match op.as_str() {
                    "-" => match v {
                        Value::Int(i) => Ok(Value::Int(-i)),
                        Value::Float(f) => Ok(Value::Float(-f)),
                        _ => Err(rt_span(span, "TypeError", format!("cannot negate {}", v.type_name()))),
                    },
                    "NOT" => {
                        let b = as_bool(&v).map_err(|e| rt_span(span, "TypeError", e))?;
                        Ok(Value::Bool(!b))
                    }
                    "+" => Ok(v),
                    _ => Err(rt_span(span, "TypeError", format!("unknown unary {}", op))),
                }
            }
            Expr::Binary(op, a, b, span) => {
                let av = self.eval(a)?;
                let bv = self.eval(b)?;
                self.eval_binary(op, av, bv, span)
            }
            Expr::Assign(lhs, rhs, span) => {
                let v = self.eval(rhs)?;
                self.assign_lvalue(lhs, v.clone())?;
                Ok(v)
            }
        }
    }

    fn eval_binary(&self, op: &str, av: Value, bv: Value, span: &Span) -> Result<Value, RuntimeError> {
        match op {
            "+" => {
                match (&av, &bv) {
                    (Value::Int(x), Value::Int(y)) => Ok(Value::Int(x + y)),
                    (Value::Float(x), Value::Float(y)) => Ok(Value::Float(x + y)),
                    (Value::Int(x), Value::Float(y)) => Ok(Value::Float(*x as f64 + y)),
                    (Value::Float(x), Value::Int(y)) => Ok(Value::Float(x + *y as f64)),
                    (Value::Str(_), _) => Ok(Value::Str(format!("{}{}", av.to_display(), bv.to_display()))),
                    (_, Value::Str(_)) => Ok(Value::Str(format!("{}{}", av.to_display(), bv.to_display()))),
                    (Value::List(a), Value::List(b)) => {
                        let mut v = a.borrow().clone(); v.extend(b.borrow().iter().cloned());
                        Ok(Value::List(Rc::new(RefCell::new(v))))
                    }
                    _ => Err(rt_span(span, "TypeError", format!("cannot add {} and {}", av.type_name(), bv.type_name()))),
                }
            }
            "-" => arith(&av, &bv, |x,y| Value::Int(x-y), |x,y| Value::Float(x-y)).ok_or_else(|| rt_span(span, "TypeError", format!("cannot subtract {} and {}", av.type_name(), bv.type_name()))),
            "*" => arith(&av, &bv, |x,y| Value::Int(x*y), |x,y| Value::Float(x*y)).ok_or_else(|| rt_span(span, "TypeError", format!("cannot multiply {} and {}", av.type_name(), bv.type_name()))),
            "/" => {
                match (&av, &bv) {
                    (Value::Int(x), Value::Int(y)) if *y != 0 => Ok(Value::Float(*x as f64 / *y as f64)),
                    (Value::Float(x), Value::Float(y)) if *y != 0.0 => Ok(Value::Float(x / y)),
                    (Value::Int(x), Value::Float(y)) if *y != 0.0 => Ok(Value::Float(*x as f64 / y)),
                    (Value::Float(x), Value::Int(y)) if *y != 0 => Ok(Value::Float(x / *y as f64)),
                    _ => Err(rt_span(span, "RuntimeError", "division by zero".into())),
                }
            }
            "%" | "MOD" => {
                let x = as_int(&av).map_err(|e| rt_span(span, "TypeError", e))?;
                let y = as_int(&bv).map_err(|e| rt_span(span, "TypeError", e))?;
                if y == 0 { return Err(rt_span(span, "RuntimeError", "modulo by zero".into())); }
                Ok(Value::Int(x % y))
            }
            "==" | "=" => Ok(Value::Bool(stdlib::value_eq(&av, &bv))),
            "<>" | "!=" => Ok(Value::Bool(!stdlib::value_eq(&av, &bv))),
            "<" => cmp_op(&av, &bv, |a,b| a < b).ok_or_else(|| rt_span(span, "TypeError", format!("cannot compare {} and {}", av.type_name(), bv.type_name()))),
            ">" => cmp_op(&av, &bv, |a,b| a > b).ok_or_else(|| rt_span(span, "TypeError", format!("cannot compare {} and {}", av.type_name(), bv.type_name()))),
            "<=" => cmp_op(&av, &bv, |a,b| a <= b).ok_or_else(|| rt_span(span, "TypeError", format!("cannot compare {} and {}", av.type_name(), bv.type_name()))),
            ">=" => cmp_op(&av, &bv, |a,b| a >= b).ok_or_else(|| rt_span(span, "TypeError", format!("cannot compare {} and {}", av.type_name(), bv.type_name()))),
            "AND" => {
                let a = as_bool(&av).map_err(|e| rt_span(span, "TypeError", e))?;
                let b = as_bool(&bv).map_err(|e| rt_span(span, "TypeError", e))?;
                Ok(Value::Bool(a && b))
            }
            "OR" => {
                let a = as_bool(&av).map_err(|e| rt_span(span, "TypeError", e))?;
                let b = as_bool(&bv).map_err(|e| rt_span(span, "TypeError", e))?;
                Ok(Value::Bool(a || b))
            }
            _ => Err(rt_span(span, "TypeError", format!("unknown operator {}", op))),
        }
    }

    fn eval_interp(&mut self, tpl: &str, span: &Span) -> Result<Value, RuntimeError> {
        // Parse "{...}" segments; support identifier, dotted member, and index access.
        let mut out = String::new();
        let bytes = tpl.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                let mut j = i + 1;
                let mut depth = 1;
                while j < bytes.len() && depth > 0 {
                    if bytes[j] == b'{' { depth += 1; }
                    else if bytes[j] == b'}' { depth -= 1; if depth == 0 { break; } }
                    j += 1;
                }
                if j >= bytes.len() { out.push('{'); i += 1; continue; }
                let expr_str = &tpl[i+1..j];
                // Build a tiny expression by re-parsing the substring
                let e = crate::parser::Parser::parse_file("<interp>", &format!("__x_ = {}\n", expr_str));
                if let Ok(m) = e {
                    if let Stmt::Assign(_, rhs, _) = &m.statements[0] {
                        let v = self.eval(rhs)?;
                        out.push_str(&v.to_display());
                    }
                }
                i = j + 1;
            } else {
                out.push(bytes[i] as char);
                i += 1;
            }
        }
        let _ = span;
        Ok(Value::Str(out))
    }

    fn dispatch_method(&mut self, recv: &Value, method: &str, args: &[Value], span: &Span) -> Result<Value, RuntimeError> {
        // class method call?
        if let Value::Class(o) = recv {
            let cname = o.borrow().class_name.clone();
            if let Some(cd) = self.classes.get(&cname.to_uppercase()).cloned() {
                // bind `this` as the object accessible inside the method via fields
                let m = cd.methods.iter().find(|m| m.name.eq_ignore_ascii_case(method));
                if let Some(m) = m {
                    return self.invoke_class_method(&cd, m, recv.clone(), args, span);
                }
            }
            // fall through to dispatcher (might be a Dict-style method on the object's fields)
        }
        // collection / string methods
        let mc = MethodContext::new();
        stdlib::dispatch_collection_method(&mc, recv, method, args).map_err(|e| rt_span(span, "MethodError", e))
    }

    fn invoke_class_method(&mut self, _cd: &ClassDef, m: &FunctionDef, this: Value, args: &[Value], span: &Span) -> Result<Value, RuntimeError> {
        // Push a frame; bind parameters and the special "this" variable.
        self.scopes.push_frame();
        // bind this
        self.scopes.declare("this", this.clone(), false);
        if let Value::Class(o) = &this {
            // also expose each field as a local variable mirroring the object's fields
            let oref = o.borrow();
            for (k, v) in oref.fields.iter() {
                self.scopes.declare(k, v.clone(), false);
            }
        }
        // bind params
        if args.len() != m.params.len() {
            self.scopes.pop_frame();
            return Err(rt_span(span, "ArgError", format!("method {} expects {} args, got {}", m.name, m.params.len(), args.len())));
        }
        for (p, a) in m.params.iter().zip(args.iter()) {
            self.scopes.declare(&p.name, a.clone(), false);
        }
        let sig = self.exec_block(&m.body);
        // write back fields from local scope to the object
        if let Value::Class(o) = &this {
            let mut oref = o.borrow_mut();
            let fields: Vec<String> = oref.fields.keys().cloned().collect();
            // we need a snapshot of local scope values; read from top frame before pop
            if let Some(f) = self.scopes.frames.last() {
                for k in fields {
                    let up = k.to_uppercase();
                    if let Some(v) = f.get(&up) {
                        oref.fields.insert(k, v.clone());
                    }
                }
            }
        }
        self.scopes.pop_frame();
        match sig {
            Signal::Return(v) => Ok(v),
            Signal::Error(e) => Err(e),
            _ => Ok(Value::Null),
        }
    }

    fn instantiate(&mut self, class_name: &str, args: &[Value], span: &Span) -> Result<Value, RuntimeError> {
        let cd = self.classes.get(&class_name.to_uppercase()).cloned()
            .ok_or_else(|| rt_span(span, "NameError", format!("Undefined class '{}'", class_name)))?;
        let mut fields: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
        for (fname, ty, init) in &cd.fields {
            let v = match init {
                Some(e) => self.eval(e).unwrap_or_else(|_| default_for(ty)),
                None => default_for(ty),
            };
            fields.insert(fname.to_uppercase(), v);
        }
        let obj = Object { class_name: cd.name.clone(), fields };
        let v = Value::Class(Rc::new(RefCell::new(obj)));
        // call constructor if present (NEW)
        if let Some(m) = cd.methods.iter().find(|m| m.name.eq_ignore_ascii_case("NEW")) {
            let _ = self.invoke_class_method(&cd, m, v.clone(), args, span);
        }
        Ok(v)
    }

    fn call_named(&mut self, name: &str, args: &[Value], span: &Span) -> Result<Value, RuntimeError> {
        let up = name.to_uppercase();
        // user function?
        if let Some(fd) = self.functions.get(&up).cloned() {
            return self.invoke_func(&fd, args, span);
        }
        if let Some(sd) = self.subs.get(&up).cloned() {
            self.invoke_sub(&sd, args, span)?;
            return Ok(Value::Null);
        }
        // builtin libraries? Bare names like LEN/ABS map to STRING.LEN / MATH.ABS
        if let Some((lib, fn_)) = find_builtin(&up) {
            return self.call_library(lib, fn_, args, span);
        }
        Err(rt_span(span, "NameError", format!("Undefined function or sub '{}'", name)))
    }

    fn invoke_func(&mut self, fd: &FunctionDef, args: &[Value], span: &Span) -> Result<Value, RuntimeError> {
        if args.len() != fd.params.len() {
            return Err(rt_span(span, "ArgError", format!("function {} expects {} args, got {}", fd.name, fd.params.len(), args.len())));
        }
        self.scopes.push_frame();
        for (p, a) in fd.params.iter().zip(args.iter()) {
            self.scopes.declare(&p.name, a.clone(), false);
        }
        let sig = self.exec_block(&fd.body);
        self.scopes.pop_frame();
        match sig {
            Signal::Return(v) => Ok(v),
            Signal::Error(e) => Err(e),
            _ => Ok(Value::Null),
        }
    }
    fn invoke_sub(&mut self, sd: &SubDef, args: &[Value], span: &Span) -> Result<(), RuntimeError> {
        if args.len() != sd.params.len() {
            return Err(rt_span(span, "ArgError", format!("sub {} expects {} args, got {}", sd.name, sd.params.len(), args.len())));
        }
        self.scopes.push_frame();
        for (p, a) in sd.params.iter().zip(args.iter()) {
            self.scopes.declare(&p.name, a.clone(), false);
        }
        let sig = self.exec_block(&sd.body);
        self.scopes.pop_frame();
        match sig {
            Signal::Error(e) => Err(e),
            _ => Ok(()),
        }
    }

    fn call_library(&mut self, lib: &str, fn_: &str, args: &[Value], span: &Span) -> Result<Value, RuntimeError> {
        // DB.* is special-cased
        if lib == "DB" {
            let r = match fn_.to_uppercase().as_str() {
                "OPEN" => database::open(args),
                "CLOSE" => database::close(args),
                "EXECUTE" => database::execute(args),
                "QUERY" => database::query(args),
                "BEGIN" => database::begin(args),
                "COMMIT" => database::commit(args),
                "ROLLBACK" => database::rollback(args),
                "BACKUP" => database::backup(args),
                "RESTORE" => database::restore(args),
                other => Err(format!("DB has no method '{}'", other)),
            };
            return r.map_err(|e| rt_span(span, "DBError", e));
        }
        if lib == "CHART" {
            return crate::chartlib::dispatch(fn_, args).map_err(|e| rt_span(span, "ChartError", e));
        }
        if lib == "GUI" {
            // GUI methods (alert, etc.)
            return crate::gui_api::dispatch(fn_, args, self).map_err(|e| rt_span(span, "GuiError", e));
        }
        // search stdlib table
        for (l, fns) in stdlib::lib_table() {
            if l == lib {
                for (fname, f) in fns {
                    if fname == fn_.to_uppercase() {
                        return f(args).map_err(|e| rt_span(span, &format!("{}Error", l), e));
                    }
                }
            }
        }
        Err(rt_span(span, "NameError", format!("Unknown library function {}.{}", lib, fn_)))
    }
}

fn arith(av: &Value, bv: &Value, fi: fn(i64,i64)->Value, ff: fn(f64,f64)->Value) -> Option<Value> {
    match (av, bv) {
        (Value::Int(x), Value::Int(y)) => Some(fi(*x, *y)),
        (Value::Float(x), Value::Float(y)) => Some(ff(*x, *y)),
        (Value::Int(x), Value::Float(y)) => Some(ff(*x as f64, *y)),
        (Value::Float(x), Value::Int(y)) => Some(ff(*x, *y as f64)),
        _ => None,
    }
}
fn cmp_op(av: &Value, bv: &Value, cmp: impl Fn(f64,f64)->bool) -> Option<Value> {
    match (av, bv) {
        (Value::Int(x), Value::Int(y)) => Some(Value::Bool(cmp(*x as f64, *y as f64))),
        (Value::Float(x), Value::Float(y)) => Some(Value::Bool(cmp(*x, *y))),
        (Value::Int(x), Value::Float(y)) => Some(Value::Bool(cmp(*x as f64, *y))),
        (Value::Float(x), Value::Int(y)) => Some(Value::Bool(cmp(*x, *y as f64))),
        (Value::Str(x), Value::Str(y)) => Some(Value::Bool(x < y)), // only meaningful for <, >, etc.
        _ => None,
    }
}

fn rt(span: &Span, cat: &str, msg: String) -> RuntimeError {
    RuntimeError { line: span.line, col: span.col, category: cat.to_string(), msg }
}
fn rt_span(span: &Span, cat: &str, msg: String) -> RuntimeError {
    RuntimeError { line: span.line, col: span.col, category: cat.to_string(), msg }
}

/// Extract a span from an expression for error reporting.
fn expr_span(e: &Expr) -> Span {
    match e {
        Expr::IntLit(_, s) | Expr::FloatLit(_, s) | Expr::StrLit(_, s) | Expr::BoolLit(_, s)
        | Expr::NullLit(s) | Expr::Ident(_, s) | Expr::ListLit(_, s) | Expr::DictLit(_, s)
        | Expr::Index(_, _, s) | Expr::Member(_, _, s) | Expr::MethodCall(_, _, _, s)
        | Expr::Call(_, _, s) | Expr::Unary(_, _, s) | Expr::Binary(_, _, _, s)
        | Expr::Assign(_, _, s) | Expr::Paren(_, s) | Expr::InterpStr(_, s) => s.clone(),
    }
}

pub fn is_library(name: &str) -> bool {
    matches!(name, "MATH"|"STRING"|"DATE"|"FILE"|"JSON"|"HTTP"|"SYSTEM"|"DB"|"CHART"|"GUI")
}

/// Public shim so the GUI runtime can evaluate expression arguments to event
/// handlers (e.g. ONCLICK SAVE_PATIENT(patient_name) needs patient_name evaluated).
pub fn eval_pub(it: &mut Interpreter, e: &Expr) -> Result<Value, RuntimeError> {
    it.eval(e)
}

/// Public shim so the GUI runtime can dispatch events to user functions/subs.
pub fn call_user(it: &mut Interpreter, name: &str, args: &[Value]) -> Result<Value, RuntimeError> {
    let up = name.to_uppercase();
    if let Some(fd) = it.functions.get(&up).cloned() {
        return it.invoke_func_pub(&fd, args);
    }
    if let Some(sd) = it.subs.get(&up).cloned() {
        it.invoke_sub_pub(&sd, args)?;
        return Ok(Value::Null);
    }
    // Fall back to library/builtin lookup (e.g. SYSTEM.EXIT, GUI.ALERT)
    if let Some((lib, fn_)) = find_builtin(&up) {
        return it.call_library(lib, fn_, args, &Span { line: 0, col: 0 });
    }
    // Also try DB/GUI/CHART libs by name
    if up.starts_with("DB.") || up.starts_with("GUI.") || up.starts_with("CHART.") {
        let parts: Vec<&str> = up.splitn(2, '.').collect();
        if parts.len() == 2 {
            return it.call_library(parts[0], parts[1], args, &Span { line: 0, col: 0 });
        }
    }
    Err(RuntimeError { line: 0, col: 0, category: "NameError".to_string(), msg: format!("Undefined function or sub '{}'", name) })
}

/// Find a builtin by its bare name (LEN, ABS, ...). Returns (Library, FnName).
pub fn find_builtin(up: &str) -> Option<(&'static str, &'static str)> {
    for (lib, fns) in stdlib::lib_table() {
        for (fname, _) in fns {
            if fname == up { return Some((lib, fname)); }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(src: &str) -> (Interpreter, Result<(), RuntimeError>) {
        let m = crate::parser::Parser::parse_file("t.bas", src).unwrap();
        let mut it = Interpreter::new("t.bas");
        let r = it.run(&m);
        (it, r)
    }
    #[test]
    fn hello_world() {
        let (it, r) = run("PRINT \"Hello from QBX\"\n");
        assert!(r.is_ok());
        assert_eq!(it.borrow_stdout(), "Hello from QBX\n");
    }
    #[test]
    fn arithmetic() {
        let (it, _) = run("DIM a AS INT = 10\nDIM b AS INT = 3\nPRINT a + b\nPRINT a * b\nPRINT a / b\n");
        assert!(it.borrow_stdout().contains("13"));
        assert!(it.borrow_stdout().contains("30"));
    }
    #[test]
    fn function_call() {
        let src = "FUNCTION ADD(a AS INT, b AS INT) AS INT\n  RETURN a + b\nEND FUNCTION\nPRINT ADD(3, 4)\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("7"));
    }
    #[test]
    fn recursion() {
        let src = "FUNCTION FACT(n AS INT) AS INT\n  IF n <= 1 THEN\n    RETURN 1\n  ELSE\n    RETURN n * FACT(n - 1)\n  END IF\nEND FUNCTION\nPRINT FACT(5)\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("120"));
    }
    #[test]
    fn list_ops() {
        let src = "DIM m AS LIST = [3, 1, 2]\nm.SORT()\nm.ADD(4)\nPRINT m.COUNT\nPRINT m[0]\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("4"));
    }
    #[test]
    fn dict_ops() {
        let src = "DIM p AS DICT = {\"name\":\"Amit\", \"age\":25}\nPRINT p.name\nPRINT p[\"age\"]\np.city = \"Anand\"\nPRINT p.city\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("Amit"));
        assert!(it.borrow_stdout().contains("Anand"));
    }
    #[test]
    fn class_basic() {
        let src = "CLASS Patient\n  DIM name AS STRING\n  DIM age AS INT\n  FUNCTION IS_ADULT() AS BOOL\n    RETURN age >= 18\n  END FUNCTION\nEND CLASS\nDIM p AS CLASS Patient\np.name = \"Amit\"\np.age = 25\nPRINT p.IS_ADULT()\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("TRUE"));
    }
    #[test]
    fn interp_string() {
        let src = "DIM name AS STRING = \"Jagdish\"\nPRINT \"Hello {name}\"\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("Hello Jagdish"));
    }
    #[test]
    fn for_loop() {
        let src = "DIM sum AS INT = 0\nFOR i = 1 TO 10\n  sum = sum + i\nNEXT\nPRINT sum\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("55"));
    }
    #[test]
    fn while_loop() {
        let src = "DIM i AS INT = 0\nDIM s AS INT = 0\nWHILE i < 5\n  s = s + i\n  i = i + 1\nWEND\nPRINT s\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("10"));
    }
    #[test]
    fn select_case() {
        let src = "DIM x AS INT = 2\nSELECT CASE x\n  CASE 1\n    PRINT \"one\"\n  CASE 2\n    PRINT \"two\"\n  CASE ELSE\n    PRINT \"other\"\nEND SELECT\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        assert!(it.borrow_stdout().contains("two"));
    }
    #[test]
    fn global_scope() {
        let src = "GLOBAL counter AS INT = 0\nFUNCTION INC() AS INT\n  GLOBAL counter\n  counter = counter + 1\n  RETURN counter\nEND FUNCTION\nPRINT INC()\nPRINT INC()\n";
        let (it, r) = run(src);
        assert!(r.is_ok());
        let out = it.borrow_stdout();
        assert!(out.contains("1"));
        assert!(out.contains("2"));
    }
}
