//! QBX CHART library. Builds simple chart specs (bar/line/pie) as DICT values
//! that the GUI runtime renders. CHART.BAR(title, labels, values) -> DICT spec.

use crate::value::{Value, as_str};
use std::cell::RefCell;
use std::rc::Rc;

pub fn dispatch(fn_: &str, args: &[Value]) -> Result<Value, String> {
    let up = fn_.to_uppercase();
    match up.as_str() {
        "BAR" | "LINE" | "PIE" => {
            if args.len() < 3 { return Err(format!("CHART.{} expects (title, labels, values)", up)); }
            let title = as_str(&args[0])?;
            let labels = match &args[1] { Value::List(l) => l.borrow().clone(), _ => return Err("labels must be LIST".into()) };
            let values = match &args[2] { Value::List(l) => l.borrow().clone(), _ => return Err("values must be LIST".into()) };
            let spec = vec![
                ("kind".to_string(), Value::Str(up.to_lowercase())),
                ("title".to_string(), Value::Str(title)),
                ("labels".to_string(), Value::List(Rc::new(RefCell::new(labels)))),
                ("values".to_string(), Value::List(Rc::new(RefCell::new(values)))),
            ];
            Ok(Value::Dict(Rc::new(RefCell::new(spec))))
        }
        _ => Err(format!("CHART has no method '{}'", fn_)),
    }
}
