//! QBX egui/eframe GUI runtime.
//!
//! Renders the parsed GuiNode tree inside an `eframe::App`. The first WINDOW
//! node is the application's main window and fills the native viewport;
//! additional WINDOW nodes are rendered as floating egui dialogs. Widgets bind
//! to BASIC variables through the interpreter's
//! scope stack. Events (ONCLICK / ONCHANGE / ONSUBMIT / ONCLOSE) are dispatched
//! back into the interpreter by name.
//!
//! Because egui is immediate-mode, we keep per-widget mutable state (text
//! buffers, slider positions, etc.) in a `WidgetState` map keyed by a stable
//! path string derived from the widget's position in the tree.

use crate::ast::GuiNode;
use crate::interpreter::Interpreter;
use crate::value::{Value, as_str, as_int};
use eframe::egui;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;

/// Mutable per-widget state. Indexed by a stable path like "/Main/TEXTBOX:0".
pub type StateMap = Rc<RefCell<HashMap<String, WidgetState>>>;

#[derive(Clone)]
pub enum WidgetState {
    Text(String),
    Number(f64),
    Bool(bool),
    Selected(String),
    SelectedIndex(i64),
    Progress(f32),
}

pub struct QbxApp {
    pub interp: Rc<RefCell<Interpreter>>,
    pub windows: Vec<GuiNode>,
    pub state: StateMap,
    pub alerts: Rc<RefCell<Vec<String>>>,
    pub notifications: Rc<RefCell<Vec<String>>>,
    pub close_requested: Rc<RefCell<bool>>,
    /// Ensures the main window's ONCLOSE handlers fire only once per close.
    pub close_dispatched: Rc<RefCell<bool>>,
    pub frame_count: usize,
    /// Pending events to dispatch on the interpreter. Each is (handler_name, args).
    pub event_queue: Rc<RefCell<Vec<(String, Vec<Value>)>>>,
}

impl QbxApp {
    pub fn new(interp: Rc<RefCell<Interpreter>>, windows: Vec<GuiNode>) -> Self {
        // Seed state from the interpreter's current variable values for any
        // named widgets whose binding variable already exists.
        let state: StateMap = Rc::new(RefCell::new(HashMap::new()));
        let app = QbxApp {
            interp,
            windows,
            state,
            alerts: Rc::new(RefCell::new(Vec::new())),
            notifications: Rc::new(RefCell::new(Vec::new())),
            close_requested: Rc::new(RefCell::new(false)),
            close_dispatched: Rc::new(RefCell::new(false)),
            frame_count: 0,
            event_queue: Rc::new(RefCell::new(Vec::new())),
        };
        app
    }

    fn drain_side_effects(&self) {
        let effs = crate::gui_api::take_effects();
        for e in effs {
            match e {
                crate::gui_api::GuiSideEffect::Alert(m) => self.alerts.borrow_mut().push(m),
                crate::gui_api::GuiSideEffect::Notify(m) => self.notifications.borrow_mut().push(m),
                crate::gui_api::GuiSideEffect::CloseWindow(_) => *self.close_requested.borrow_mut() = true,
                crate::gui_api::GuiSideEffect::Quit => *self.close_requested.borrow_mut() = true,
            }
        }
    }

    fn dispatch_events(&self) {
        let queue: Vec<(String, Vec<Value>)> = self.event_queue.borrow_mut().drain(..).collect();
        for (name, args) in queue {
            let mut it = self.interp.borrow_mut();
            // synthesize a Call expr at runtime by calling call_named directly.
            // call_named is private; expose a helper.
            let _ = it.call_user(name.as_str(), &args);
        }
    }
}

impl eframe::App for QbxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_count += 1;
        self.drain_side_effects();
        self.dispatch_events();

        // Render the parsed GuiNode tree. The first WINDOW node is the
        // application's main window and fills the native viewport; any
        // additional WINDOW nodes are rendered as floating dialogs.
        let windows_clone = self.windows.clone();
        let (main_window, extra_windows) = match windows_clone.split_first() {
            Some(split) => split,
            None => return,
        };
        {
            let title = string_attr(main_window, "TITLE")
                .or_else(|| main_window.name.clone())
                .unwrap_or_else(|| "Main Window".to_string());
            let main_name = main_window.name.clone().unwrap_or_else(|| "main".to_string());
            let mut main_node = main_window.clone();
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.heading(&title);
                self.render_node(ui, &mut main_node, &format!("/{}", main_name));
            });
        }
        for (i, w) in extra_windows.iter().enumerate() {
            let title = string_attr(w, "TITLE").unwrap_or_else(|| w.name.clone().unwrap_or_else(|| format!("Window {}", i+1)));
            let open = Rc::new(RefCell::new(true));
            let mut open_val = true;
            let win_id = format!("/{}", w.name.clone().unwrap_or_else(|| format!("win{}", i)));
            let mut w_clone = w.clone();
            let mut window = egui::Window::new(title)
                .id(egui::Id::new(win_id.clone()))
                .open(&mut open_val)
                .resizable(true)
                .default_width(640.0)
                .default_height(480.0);
            if let Some(sz) = list_attr(w, "SIZE") {
                if sz.len() >= 2 {
                    let ww = as_int(&sz[0]).unwrap_or(800) as f32;
                    let hh = as_int(&sz[1]).unwrap_or(600) as f32;
                    window = window.default_size([ww, hh]);
                }
            }
            window.show(ctx, |ui| {
                let path = win_id.clone();
                self.render_node(ui, &mut w_clone, &path);
            });
            *open.borrow_mut() = open_val;
            // ONCLOSE event
            if !open_val {
                for (kind, fname, args) in &w.events {
                    if kind == "ONCLOSE" {
                        let mut a = Vec::new();
                        for _ in args { a.push(Value::Null); }
                        self.event_queue.borrow_mut().push((fname.clone(), a));
                    }
                }
                *self.close_requested.borrow_mut() = true;
            }
        }

        // Alerts
        let alerts: Vec<String> = self.alerts.borrow_mut().drain(..).collect();
        for msg in &alerts {
            egui::Window::new("Alert")
                .id(egui::Id::new(format!("alert_{}", msg.len())))
                .show(ctx, |ui| { ui.label(msg); });
        }
        let notifs: Vec<String> = self.notifications.borrow_mut().drain(..).collect();
        for msg in &notifs {
            ctx.request_repaint();
            egui::Window::new("Notification").id(egui::Id::new(format!("noti_{}", msg.len()))).show(ctx, |ui| { ui.label(msg); });
        }

        if *self.close_requested.borrow() {
            // The main window fills the viewport, so its ONCLOSE handlers are
            // fired once when the application is asked to close.
            if !*self.close_dispatched.borrow() {
                *self.close_dispatched.borrow_mut() = true;
                for (kind, fname, args) in &main_window.events {
                    if kind == "ONCLOSE" {
                        let mut a = Vec::new();
                        for _ in args { a.push(Value::Null); }
                        self.event_queue.borrow_mut().push((fname.clone(), a));
                    }
                }
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            // keep repainting while there are pending events
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

impl QbxApp {
    /// Resolve a node's display text: an explicit TEXT attribute wins, then a
    /// name-bound variable's current value, then the raw name.
    fn bound_or_static_text(&self, node: &GuiNode) -> String {
        let raw = string_attr(node, "TEXT").or_else(|| node.name.clone()).unwrap_or_default();
        match self.interp.borrow().scopes.get(&raw) {
            Some(v) => v.to_display(),
            None => raw,
        }
    }

    fn render_node(&self, ui: &mut egui::Ui, node: &mut GuiNode, path: &str) {
        let k = node.kind.as_str();
        match k {
            "LAYOUT" => {
                let dir = string_attr(node, "DIRECTION").unwrap_or_else(|| "VERTICAL".into());
                if dir == "HORIZONTAL" {
                    ui.horizontal_wrapped(|ui| {
                        for (i, c) in node.children.iter_mut().enumerate() {
                            let p = format!("{}/H{}", path, i);
                            self.render_node(ui, c, &p);
                        }
                    });
                } else {
                    ui.vertical(|ui| {
                        for (i, c) in node.children.iter_mut().enumerate() {
                            let p = format!("{}/V{}", path, i);
                            self.render_node(ui, c, &p);
                        }
                    });
                }
            }
            "ROW" => {
                ui.horizontal_wrapped(|ui| {
                    for (i, c) in node.children.iter_mut().enumerate() {
                        let p = format!("{}/R{}", path, i);
                        self.render_node(ui, c, &p);
                    }
                });
            }
            "COLUMN" => {
                ui.vertical(|ui| {
                    for (i, c) in node.children.iter_mut().enumerate() {
                        let p = format!("{}/C{}", path, i);
                        self.render_node(ui, c, &p);
                    }
                });
            }
            "PANEL" | "GROUP" => {
                let title = string_attr(node, "TITLE").unwrap_or_default();
                let id = egui::Id::new(format!("{}_{}", path, title));
                egui::CollapsingHeader::new(title).id_source(id).show(ui, |ui| {
                    for (i, c) in node.children.iter_mut().enumerate() {
                        let p = format!("{}/G{}", path, i);
                        self.render_node(ui, c, &p);
                    }
                });
            }
            "STACK" => {
                ui.vertical(|ui| {
                    for (i, c) in node.children.iter_mut().enumerate() {
                        let p = format!("{}/S{}", path, i);
                        self.render_node(ui, c, &p);
                    }
                });
            }
            "HEADING" => {
                let txt = self.bound_or_static_text(node);
                ui.heading(&txt);
            }
            "LABEL" => {
                let txt = self.bound_or_static_text(node);
                ui.label(&txt);
            }
            "TEXTBOX" | "PASSWORD" | "TEXTAREA" => {
                let var = node.name.clone().unwrap_or_default();
                let label = string_attr(node, "LABEL");
                let placeholder = string_attr(node, "PLACEHOLDER");
                let key = format!("{}:{}", path, var.to_uppercase());
                // initialise from bound variable
                if !self.state.borrow().contains_key(&key) {
                    let init = self.interp.borrow().scopes.get(&var).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_default();
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Text(init));
                }
                if let Some(l) = &label { ui.label(l); }
                let mut buf = match self.state.borrow().get(&key) { Some(WidgetState::Text(s)) => s.clone(), _ => String::new() };
                let response = if k == "TEXTAREA" {
                    ui.text_edit_multiline(&mut buf)
                } else if k == "PASSWORD" {
                    ui.add(egui::TextEdit::singleline(&mut buf).password(true))
                } else {
                    let mut te = egui::TextEdit::singleline(&mut buf);
                    if let Some(p) = &placeholder { te = te.hint_text(p); }
                    ui.add(te)
                };
                let changed = response.changed();
                if !response.has_focus() {
                    if let Some(v) = self.interp.borrow().scopes.get(&var) {
                        buf = as_str(&v).unwrap_or_default();
                    }
                }
                self.state.borrow_mut().insert(key.clone(), WidgetState::Text(buf.clone()));
                // push back to interpreter variable
                self.interp.borrow_mut().scopes.assign(&var, Value::Str(buf.clone())).ok();
                if changed {
                    for (kind, fname, _) in &node.events {
                        if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); }
                    }
                }
            }
            "NUMBERBOX" | "SPINBOX" => {
                let var = node.name.clone().unwrap_or_default();
                let label = string_attr(node, "LABEL");
                let min = num_attr(node, "MIN").unwrap_or(0.0);
                let max = num_attr(node, "MAX").unwrap_or(1e9);
                let key = format!("{}:{}", path, var.to_uppercase());
                if let Some(l) = &label { ui.label(l); }
                let mut changed = false;
                if k == "SPINBOX" {
                    if !self.state.borrow().contains_key(&key) {
                        let init = self.interp.borrow().scopes.get(&var).map(|v| as_int(&v).unwrap_or(0) as f64).unwrap_or(0.0);
                        self.state.borrow_mut().insert(key.clone(), WidgetState::Number(init));
                    }
                    let mut n = match self.state.borrow().get(&key) { Some(WidgetState::Number(x)) => *x, _ => 0.0 };
                    let resp = ui.add(egui::DragValue::new(&mut n).clamp_range(min..=max).speed(0.1));
                    changed = resp.changed();
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Number(n));
                    self.interp.borrow_mut().scopes.assign(&var, Value::Int(n as i64)).ok();
                } else {
                    if !self.state.borrow().contains_key(&key) {
                        let init = self.interp.borrow().scopes.get(&var).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_default();
                        self.state.borrow_mut().insert(key.clone(), WidgetState::Text(init));
                    }
                    let mut s = match self.state.borrow().get(&key) { Some(WidgetState::Text(t)) => t.clone(), _ => String::new() };
                    let resp = ui.add(egui::TextEdit::singleline(&mut s).desired_width(80.0));
                    if resp.changed() {
                        if let Ok(v) = s.trim().parse::<f64>() {
                            let clamped = v.max(min).min(max);
                            self.interp.borrow_mut().scopes.assign(&var, Value::Int(clamped as i64)).ok();
                            changed = true;
                        }
                    }
                    if !resp.has_focus() {
                        let cur = self.interp.borrow().scopes.get(&var).map(|v| as_int(&v).unwrap_or(0)).unwrap_or(0);
                        s = format!("{}", cur);
                    }
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Text(s));
                }
                if changed {
                    for (kind, fname, _) in &node.events { if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } }
                }
            }
            "CHECKBOX" => {
                let var = node.name.clone().unwrap_or_default();
                let label = string_attr(node, "LABEL").or_else(|| string_attr(node, "TEXT")).unwrap_or_default();
                let key = format!("{}:{}", path, var.to_uppercase());
                if !self.state.borrow().contains_key(&key) {
                    let init = self.interp.borrow().scopes.get(&var).map(|v| matches!(v, Value::Bool(true))).unwrap_or(false);
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Bool(init));
                }
                let mut b = match self.state.borrow().get(&key) { Some(WidgetState::Bool(x)) => *x, _ => false };
                let resp = ui.checkbox(&mut b, &label);
                let changed = resp.changed();
                self.state.borrow_mut().insert(key.clone(), WidgetState::Bool(b));
                self.interp.borrow_mut().scopes.assign(&var, Value::Bool(b)).ok();
                if changed { for (kind, fname, _) in &node.events { if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } } }
            }
            "BUTTON" => {
                let label = string_attr(node, "TEXT").or_else(|| node.name.clone()).unwrap_or_default();
                let clicked = ui.button(&label).clicked();
                if clicked {
                    for (kind, fname, args) in &node.events {
                        if kind == "ONCLICK" {
                            // evaluate args through the interpreter
                            let argv: Vec<Value> = args.iter().map(|e| {
                                self.interp.borrow_mut().eval_pub(e).unwrap_or(Value::Null)
                            }).collect();
                            self.event_queue.borrow_mut().push((fname.clone(), argv));
                        }
                    }
                }
            }
            "SLIDER" => {
                let var = node.name.clone().unwrap_or_default();
                let min = num_attr(node, "MIN").unwrap_or(0.0);
                let max = num_attr(node, "MAX").unwrap_or(100.0);
                let key = format!("{}:{}", path, var.to_uppercase());
                if !self.state.borrow().contains_key(&key) {
                    let init = self.interp.borrow().scopes.get(&var).map(|v| as_int(&v).unwrap_or(0) as f64).unwrap_or(0.0);
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Number(init));
                }
                let mut n = match self.state.borrow().get(&key) { Some(WidgetState::Number(x)) => *x, _ => 0.0 };
                let resp = ui.add(egui::Slider::new(&mut n, min..=max));
                let changed = resp.changed();
                self.state.borrow_mut().insert(key.clone(), WidgetState::Number(n));
                self.interp.borrow_mut().scopes.assign(&var, Value::Int(n as i64)).ok();
                if changed { for (kind, fname, _) in &node.events { if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } } }
            }
            "PROGRESSBAR" => {
                let var = node.name.clone().unwrap_or_default();
                let mut frac = self.interp.borrow().scopes.get(&var).map(|v| as_int(&v).unwrap_or(0) as f32 / 100.0).unwrap_or(0.0);
                if frac < 0.0 { frac = 0.0; } if frac > 1.0 { frac = 1.0; }
                ui.add(egui::ProgressBar::new(frac));
            }
            "DROPDOWN" | "LISTBOX" => {
                let var = node.name.clone().unwrap_or_default();
                let label = string_attr(node, "LABEL");
                let items: Vec<String> = list_attr(node, "ITEMS").map(|vs| vs.iter().map(|v| as_str(v).unwrap_or_default()).collect()).unwrap_or_default();
                let key = format!("{}:{}", path, var.to_uppercase());
                if !self.state.borrow().contains_key(&key) {
                    let init = self.interp.borrow().scopes.get(&var).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_default();
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Selected(init));
                }
                if let Some(l) = &label { ui.label(l); }
                let mut cur = match self.state.borrow().get(&key) { Some(WidgetState::Selected(s)) => s.clone(), _ => String::new() };
                let resp = egui::ComboBox::from_id_source(&key).selected_text(&cur).show_ui(ui, |ui| {
                    for it in &items { ui.selectable_value(&mut cur, it.clone(), it); }
                });
                let changed = resp.response.changed();
                self.state.borrow_mut().insert(key.clone(), WidgetState::Selected(cur.clone()));
                self.interp.borrow_mut().scopes.assign(&var, Value::Str(cur)).ok();
                if changed { for (kind, fname, _) in &node.events { if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } } }
            }
            "DATEBOX" => {
                let var = node.name.clone().unwrap_or_default();
                let label = string_attr(node, "LABEL");
                let key = format!("{}:{}", path, var.to_uppercase());
                if !self.state.borrow().contains_key(&key) {
                    let init = self.interp.borrow().scopes.get(&var).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_else(|| crate::stdlib::date_today(&[]).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_default());
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Text(init));
                }
                if let Some(l) = &label { ui.label(l); }
                let mut s = match self.state.borrow().get(&key) { Some(WidgetState::Text(s)) => s.clone(), _ => String::new() };
                let resp = ui.add(egui::TextEdit::singleline(&mut s).hint_text("YYYY-MM-DD"));
                let changed = resp.changed();
                self.state.borrow_mut().insert(key.clone(), WidgetState::Text(s.clone()));
                self.interp.borrow_mut().scopes.assign(&var, Value::Str(s)).ok();
                if changed { for (kind, fname, _) in &node.events { if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } } }
            }
            "TIMEBOX" => {
                let var = node.name.clone().unwrap_or_default();
                let label = string_attr(node, "LABEL");
                let key = format!("{}:{}", path, var.to_uppercase());
                if !self.state.borrow().contains_key(&key) {
                    let init = self.interp.borrow().scopes.get(&var).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_else(|| crate::stdlib::date_time(&[]).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_default());
                    self.state.borrow_mut().insert(key.clone(), WidgetState::Text(init));
                }
                if let Some(l) = &label { ui.label(l); }
                let mut s = match self.state.borrow().get(&key) { Some(WidgetState::Text(s)) => s.clone(), _ => String::new() };
                let resp = ui.add(egui::TextEdit::singleline(&mut s).hint_text("HH:MM:SS"));
                let changed = resp.changed();
                self.state.borrow_mut().insert(key.clone(), WidgetState::Text(s.clone()));
                self.interp.borrow_mut().scopes.assign(&var, Value::Str(s)).ok();
                if changed { for (kind, fname, _) in &node.events { if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } } }
            }
            "IMAGE" => {
                let _src = string_attr(node, "SRC");
                ui.label("[image]");
            }
            "TABLEVIEW" => {
                let var = node.name.clone().unwrap_or_default();
                let v = self.interp.borrow().scopes.get(&var).unwrap_or(Value::Null);
                if let Value::List(l) = v {
                    let rows = l.borrow().clone();
                    if !rows.is_empty() {
                        // collect columns from first row
                        let cols: Vec<String> = match rows.first() {
                            Some(Value::Dict(d)) => d.borrow().iter().map(|(k, _)| k.clone()).collect(),
                            _ => Vec::new(),
                        };
                        let mut t = egui::Grid::new(format!("{}_grid", path)).striped(true).num_columns(cols.len());
                        t.show(ui, |ui| {
                            for c in &cols { ui.strong(c); }
                            ui.end_row();
                            for row in &rows {
                                if let Value::Dict(d) = row {
                                    let d = d.borrow();
                                    for c in &cols {
                                        let v = d.iter().find(|(k, _)| k == c).map(|(_, v)| v.clone()).unwrap_or(Value::Null);
                                        ui.label(v.to_display());
                                    }
                                    ui.end_row();
                                }
                            }
                        });
                    } else {
                        ui.label("(no rows)");
                    }
                } else {
                    ui.label("(empty table)");
                }
            }
            "LISTVIEW" => {
                let var = node.name.clone().unwrap_or_default();
                let v = self.interp.borrow().scopes.get(&var).unwrap_or(Value::Null);
                if let Value::List(l) = v {
                    let items = l.borrow().clone();
                    let key = format!("{}:sel", path);
                    if !self.state.borrow().contains_key(&key) {
                        self.state.borrow_mut().insert(key.clone(), WidgetState::SelectedIndex(0));
                    }
                    let mut sel = match self.state.borrow().get(&key) { Some(WidgetState::SelectedIndex(i)) => *i, _ => 0 };
                    for (i, it) in items.iter().enumerate() {
                        let selected = i as i64 == sel;
                        let resp = ui.selectable_label(selected, it.to_display());
                        if resp.clicked() { sel = i as i64; self.state.borrow_mut().insert(key.clone(), WidgetState::SelectedIndex(sel));
                            // bind to var as the selected value
                            self.interp.borrow_mut().scopes.assign(&var, it.clone()).ok();
                            for (kind, fname, _) in &node.events { if kind == "ONCHANGE" || kind == "ONSELECT" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } }
                        }
                    }
                }
            }
            "CHART" => {
                let var = node.name.clone().unwrap_or_default();
                let v = self.interp.borrow().scopes.get(&var).unwrap_or(Value::Null);
                if let Value::Dict(d) = v {
                    let d = d.borrow();
                    let kind = d.iter().find(|(k, _)| k == "kind").map(|(_, v)| as_str(v).unwrap_or_default()).unwrap_or_default();
                    let title = d.iter().find(|(k, _)| k == "title").map(|(_, v)| as_str(v).unwrap_or_default()).unwrap_or_default();
                    let labels: Vec<String> = match d.iter().find(|(k, _)| k == "labels").map(|(_, v)| v.clone()) { Some(Value::List(l)) => l.borrow().iter().map(|v| as_str(v).unwrap_or_default()).collect(), _ => vec![] };
                    let values: Vec<f64> = match d.iter().find(|(k, _)| k == "values").map(|(_, v)| v.clone()) { Some(Value::List(l)) => l.borrow().iter().map(|v| crate::value::as_float(v).unwrap_or(0.0)).collect(), _ => vec![] };
                    ui.label(format!("{}: {}", kind, title));
                    let maxv = values.iter().cloned().fold(0.0f64, f64::max).max(1.0);
                    let avail = ui.available_size();
                    let w = avail.x;
                    let bw = (w / labels.len().max(1) as f32).max(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (lab, val) in labels.iter().zip(values.iter()) {
                            let frac = (*val as f32 / maxv as f32).max(0.0).min(1.0);
                            ui.vertical(|ui| {
                                ui.add(egui::ProgressBar::new(frac).desired_width(bw).text(format!("{}", val)));
                                ui.label(lab);
                            });
                        }
                    });
                } else {
                    ui.label("(no chart data)");
                }
            }
            "TABCONTROL" => {
                let id = egui::Id::new(format!("{}_tab", path));
                let mut selected = ui.memory_mut(|m| *m.data.get_temp_mut_or(id, 0usize));
                let labels: Vec<String> = node.children.iter().map(|c| string_attr(c, "TITLE").or_else(|| c.name.clone()).unwrap_or_else(|| "Tab".into())).collect();
                ui.horizontal(|ui| {
                    for (i, l) in labels.iter().enumerate() {
                        if ui.selectable_label(selected == i, l).clicked() { selected = i; }
                    }
                });
                ui.memory_mut(|m| m.data.insert_temp(id, selected));
                if let Some(child) = node.children.get(selected) {
                    let p = format!("{}/T{}", path, selected);
                    let mut child = child.clone();
                    self.render_node(ui, &mut child, &p);
                }
            }
            "ALERT" | "NOTIFICATION" | "TOOLTIP" | "BADGE" | "ICON" => {
                let txt = string_attr(node, "TEXT").or_else(|| node.name.clone()).unwrap_or_default();
                ui.label(format!("[{}] {}", k, txt));
            }
            "FILEPICKER" | "FOLDERPICKER" | "COLORPICKER" => {
                let var = node.name.clone().unwrap_or_default();
                let label = string_attr(node, "LABEL");
                if let Some(l) = &label { ui.label(l); }
                let cur = self.interp.borrow().scopes.get(&var).map(|v| as_str(&v).unwrap_or_default()).unwrap_or_default();
                ui.label(&cur);
                if ui.button("Browse...").clicked() {
                    let picked = if k == "FOLDERPICKER" {
                        rfd::FileDialog::new().pick_folder()
                    } else if k == "COLORPICKER" {
                        None // colors handled differently; placeholder
                    } else {
                        rfd::FileDialog::new().pick_file()
                    };
                    if let Some(p) = picked {
                        let s = p.to_string_lossy().to_string();
                        self.interp.borrow_mut().scopes.assign(&var, Value::Str(s)).ok();
                        for (kind, fname, _) in &node.events { if kind == "ONCHANGE" { self.event_queue.borrow_mut().push((fname.clone(), vec![])); } }
                    }
                }
            }
            "GRID" => {
                // children laid out in a grid of N columns
                let cols = num_attr(node, "COLS").unwrap_or(2.0) as usize;
                let mut grid = egui::Grid::new(format!("{}_grid", path)).num_columns(cols.max(1)).striped(true);
                grid.show(ui, |ui| {
                    for (i, c) in node.children.iter_mut().enumerate() {
                        let p = format!("{}/G{}", path, i);
                        self.render_node(ui, c, &p);
                        if cols > 0 && (i + 1) % cols == 0 { ui.end_row(); }
                    }
                });
            }
            "MENU" | "MENUBAR" | "TOOLBAR" | "CONTEXTMENU" => {
                ui.label(format!("[{}]", k));
                for (i, c) in node.children.iter_mut().enumerate() {
                    let p = format!("{}/M{}", path, i);
                    self.render_node(ui, c, &p);
                }
            }
            "MENUITEM" => {
                let label = string_attr(node, "TEXT").or_else(|| node.name.clone()).unwrap_or_default();
                if ui.button(&label).clicked() {
                    for (kind, fname, args) in &node.events {
                        if kind == "ONCLICK" {
                            let argv: Vec<Value> = args.iter().map(|e| self.interp.borrow_mut().eval_pub(e).unwrap_or(Value::Null)).collect();
                            self.event_queue.borrow_mut().push((fname.clone(), argv));
                        }
                    }
                }
            }
            "TAB" => {
                // standalone tab inside a stack — render its children inline
                for (i, c) in node.children.iter_mut().enumerate() {
                    let p = format!("{}/TB{}", path, i);
                    self.render_node(ui, c, &p);
                }
            }
            "SPLITTER" | "TREEVIEW" | "DIALOG" | "WINDOW" => {
                // nested windows not directly supported in egui's child ui; render children inline
                for (i, c) in node.children.iter_mut().enumerate() {
                    let p = format!("{}/X{}", path, i);
                    self.render_node(ui, c, &p);
                }
            }
            _ => {
                ui.label(format!("[unknown widget: {}]", k));
            }
        }
    }
}

fn string_attr(node: &GuiNode, name: &str) -> Option<String> {
    for (k, v) in &node.attrs {
        if k.eq_ignore_ascii_case(name) {
            // value might be a StrLit or other expr — evaluate statically if possible
            match v {
                Expr2::StrLit(s, _) => return Some(s.clone()),
                Expr2::IntLit(i, _) => return Some(i.to_string()),
                Expr2::FloatLit(f, _) => return Some(f.to_string()),
                Expr2::BoolLit(b, _) => return Some(if *b { "TRUE".into() } else { "FALSE".into() }),
                _ => return None,
            }
        }
    }
    None
}
fn num_attr(node: &GuiNode, name: &str) -> Option<f64> {
    for (k, v) in &node.attrs {
        if k.eq_ignore_ascii_case(name) {
            match v {
                Expr2::IntLit(i, _) => return Some(*i as f64),
                Expr2::FloatLit(f, _) => return Some(*f),
                _ => return None,
            }
        }
    }
    None
}
fn list_attr(node: &GuiNode, name: &str) -> Option<Vec<Value>> {
    for (k, v) in &node.attrs {
        if k.eq_ignore_ascii_case(name) {
            if let Expr2::ListLit(items, _) = v {
                let mut out = Vec::new();
                for it in items {
                    match it {
                        Expr2::StrLit(s, _) => out.push(Value::Str(s.clone())),
                        Expr2::IntLit(i, _) => out.push(Value::Int(*i)),
                        Expr2::FloatLit(f, _) => out.push(Value::Float(*f)),
                        Expr2::BoolLit(b, _) => out.push(Value::Bool(*b)),
                        _ => {}
                    }
                }
                return Some(out);
            }
        }
    }
    None
}

// avoid name clash with crate::ast::Expr — re-alias for readability
use crate::ast::Expr as Expr2;

// Public helpers used by QbxApp for interpreter access (kept private in interpreter.rs otherwise)
impl Interpreter {
    pub fn eval_pub(&mut self, e: &Expr2) -> Result<Value, crate::interpreter::RuntimeError> {
        // call private eval via a public shim: re-implement by delegating
        self.eval_pub_inner(e)
    }
    fn eval_pub_inner(&mut self, e: &Expr2) -> Result<Value, crate::interpreter::RuntimeError> {
        // The interpreter's `eval` is private; we expose it through a method.
        // To keep things simple, we re-evaluate via call_user -> but eval is needed for args.
        // We mark a public shim in interpreter.rs that calls eval.
        crate::interpreter::eval_pub(self, e)
    }
    pub fn call_user(&mut self, name: &str, args: &[Value]) -> Result<Value, crate::interpreter::RuntimeError> {
        crate::interpreter::call_user(self, name, args)
    }
}

// Re-export a single Mutex so unused import warnings don't appear.
#[allow(unused_imports)]
use std::sync::Mutex as _Mutex;
