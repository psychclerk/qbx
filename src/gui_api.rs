//! GUI.* API callable from BASIC code (GUI.ALERT, GUI.NOTIFY, GUI.CLOSE, ...).
//! These queue side-effects that the egui runtime drains each frame.

use crate::interpreter::Interpreter;
use crate::value::{Value, as_str};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Debug)]
pub enum GuiSideEffect {
    Alert(String),
    Notify(String),
    CloseWindow(String),
    Quit,
}

pub fn dispatch(fn_: &str, args: &[Value], it: &Interpreter) -> Result<Value, String> {
    let up = fn_.to_uppercase();
    match up.as_str() {
        "ALERT" => {
            let msg = if args.is_empty() { String::new() } else { as_str(&args[0])? };
            push_effect(it, GuiSideEffect::Alert(msg));
            Ok(Value::Null)
        }
        "NOTIFY" | "NOTIFICATION" => {
            let msg = if args.is_empty() { String::new() } else { as_str(&args[0])? };
            push_effect(it, GuiSideEffect::Notify(msg));
            Ok(Value::Null)
        }
        "CLOSE" => {
            let name = if args.is_empty() { "Main".to_string() } else { as_str(&args[0])? };
            push_effect(it, GuiSideEffect::CloseWindow(name));
            Ok(Value::Null)
        }
        "QUIT" => {
            push_effect(it, GuiSideEffect::Quit);
            Ok(Value::Null)
        }
        _ => Err(format!("GUI has no method '{}'", fn_)),
    }
}

fn push_effect(it: &Interpreter, eff: GuiSideEffect) {
    let q = gui_effects(it);
    q.borrow_mut().push(eff);
}

/// Each interpreter has an attached side-effect queue, lazily created via a
/// thread-local pattern. We store it inside the interpreter through a global
/// registry keyed by interpreter id.
thread_local! {
    static EFFECT_QUEUES: RefCell<std::collections::HashMap<usize, Rc<RefCell<Vec<GuiSideEffect>>>>> = RefCell::new(Default::default());
}

pub fn gui_effects(_it: &Interpreter) -> Rc<RefCell<Vec<GuiSideEffect>>> {
    // Use a stable id for this interpreter instance.
    let id = it_id(_it);
    EFFECT_QUEUES.with(|q| {
        let mut q = q.borrow_mut();
        q.entry(id).or_insert_with(|| Rc::new(RefCell::new(Vec::new()))).clone()
    })
}

fn it_id(_it: &Interpreter) -> usize {
    // We cannot take a stable address through &Interpreter easily without unsafe.
    // Use a process-wide singleton queue instead.
    0
}

pub fn take_effects() -> Vec<GuiSideEffect> {
    EFFECT_QUEUES.with(|q| {
        let mut q = q.borrow_mut();
        if let Some(v) = q.get_mut(&0) { std::mem::take(&mut *v.borrow_mut()) } else { Vec::new() }
    })
}
