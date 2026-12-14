//! Variable scope management for QBX.
//!
//! Three scopes: GLOBAL (top-level GLOBAL declarations), MODULE (top-level DIM),
//! and LOCAL (per function/sub call frame).
//!
//! Lookups: LOCAL -> MODULE -> GLOBAL.
//! Writes: a `DIM name` declares in the current frame (LOCAL if inside a call,
//! MODULE otherwise). An `GLOBAL name` always targets GLOBAL. Plain assignment
//! writes to the first frame that already has the name (LOCAL first, then
//! MODULE, then GLOBAL), or raises "undefined variable".

use crate::value::Value;
use std::collections::HashMap;
use std::cell::RefCell;

#[derive(Default, Debug)]
pub struct Scope {
    pub vars: HashMap<String, Value>, // upper-cased name -> value
    pub original_names: HashMap<String, String>, // upper -> original spelling
}

impl Scope {
    pub fn new() -> Self { Self::default() }
    pub fn declare(&mut self, name: &str, v: Value) {
        let up = name.to_uppercase();
        self.original_names.insert(up.clone(), name.to_string());
        self.vars.insert(up, v);
    }
    pub fn get(&self, name: &str) -> Option<&Value> { self.vars.get(&name.to_uppercase()) }
    pub fn set(&mut self, name: &str, v: Value) -> bool {
        let up = name.to_uppercase();
        if self.vars.contains_key(&up) { self.vars.insert(up, v); true } else { false }
    }
    pub fn has(&self, name: &str) -> bool { self.vars.contains_key(&name.to_uppercase()) }
}

pub struct ScopeStack {
    pub global: Scope,
    pub module: Scope,
    pub frames: Vec<Scope>, // local call frames; empty when at module level
    /// When set, GLOBAL declarations from inside a function are routed here.
    pub allow_global_write_from_call: bool,
    /// Names that have been re-declared via `GLOBAL name` inside the current
    /// call frame and are therefore writable from within the routine.
    pub writable_globals: std::collections::HashSet<String>,
}

impl ScopeStack {
    pub fn new() -> Self {
        ScopeStack { global: Scope::new(), module: Scope::new(), frames: Vec::new(), allow_global_write_from_call: true, writable_globals: Default::default() }
    }

    pub fn push_frame(&mut self) { self.frames.push(Scope::new()); }
    pub fn pop_frame(&mut self) {
        self.frames.pop();
        // If we've returned to module level, clear writable globals.
        if self.frames.is_empty() {
            self.writable_globals.clear();
        }
    }
    pub fn in_call(&self) -> bool { !self.frames.is_empty() }

    /// Declare a variable in the current effective frame.
    /// Module-level DIM -> module scope. Local DIM -> topmost frame. GLOBAL -> global.
    pub fn declare(&mut self, name: &str, v: Value, is_global: bool) {
        if is_global {
            self.global.declare(name, v);
        } else if let Some(f) = self.frames.last_mut() {
            f.declare(name, v);
        } else {
            self.module.declare(name, v);
        }
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        let up = name.to_uppercase();
        if let Some(f) = self.frames.last() {
            if let Some(v) = f.get(&up) { return Some(v.clone()); }
        }
        if let Some(v) = self.module.get(&up) { return Some(v.clone()); }
        if let Some(v) = self.global.get(&up) { return Some(v.clone()); }
        None
    }

    pub fn has(&self, name: &str) -> bool {
        let up = name.to_uppercase();
        if let Some(f) = self.frames.last() { if f.has(&up) { return true; } }
        if self.module.has(&up) { return true; }
        self.global.has(&up)
    }

    /// Assign to an existing variable. Returns Err(name) if undefined.
    pub fn assign(&mut self, name: &str, v: Value) -> Result<(), String> {
        let up = name.to_uppercase();
        if let Some(f) = self.frames.last_mut() {
            if f.has(&up) { f.set(&up, v); return Ok(()); }
        }
        if self.module.has(&up) { self.module.set(&up, v); return Ok(()); }
        if self.global.has(&up) {
            // Writes to globals from inside a call require the variable to be re-declared via GLOBAL.
            // We allow it if the name is in `writable_globals` (set by `GLOBAL name` inside the call).
            if self.in_call() && !self.writable_globals.contains(&up) {
                return Err(format!("Cannot modify global '{}' from inside a routine without a GLOBAL declaration", name));
            }
            self.global.set(&up, v); return Ok(());
        }
        Err(format!("Undefined variable '{}'", name))
    }

    /// Mark a global as writable from the current call frame (called when
    /// `GLOBAL name` appears inside a function/sub body).
    pub fn allow_global_write(&mut self, name: &str) {
        self.writable_globals.insert(name.to_uppercase());
    }

    /// Declare (or re-declare) a global explicitly from within a routine.
    pub fn declare_global_from_call(&mut self, name: &str) -> Result<&mut Value, String> {
        let up = name.to_uppercase();
        if !self.global.has(&up) {
            // auto-create null global? Spec: GLOBAL declaration required. We allow binding to existing.
            return Err(format!("Global variable '{}' is not declared at module level", name));
        }
        // Return mutable ref into global map.
        // (Cannot return &mut Value while borrowing self mutably in same call chain; caller must use set/get.)
        // We instead expose a helper:
        let _ = up;
        Err("use set_global instead".into())
    }

    pub fn set_global(&mut self, name: &str, v: Value) -> bool {
        let up = name.to_uppercase();
        if self.global.has(&up) { self.global.set(&up, v); true } else { false }
    }

    pub fn declare_global(&mut self, name: &str, v: Value) {
        self.global.declare(name, v);
    }

    pub fn declare_module(&mut self, name: &str, v: Value) {
        self.module.declare(name, v);
    }
}

/// Shared wrapper used so GUI runtime and interpreter can share scope.
pub type SharedScope = RefCell<ScopeStack>;
