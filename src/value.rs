//! QBX value and type system.

use crate::ast::{ClassDef, TypeAnno};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

#[derive(Clone)]
pub enum Value {
    Null,
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    List(Rc<RefCell<Vec<Value>>>),
    Dict(Rc<RefCell<Vec<(String, Value)>>>), // ordered, last-wins semantics enforced on insert
    Class(Rc<RefCell<Object>>),
    Func(Rc<Callable>),
    Builtin(BuiltinFn),
}

pub struct Object {
    pub class_name: String,
    pub fields: BTreeMap<String, Value>,
}

#[derive(Clone)]
pub struct Callable {
    pub name: String,
    pub params: Vec<String>,
    pub param_types: Vec<TypeAnno>,
    pub ret: TypeAnno,
    pub kind: CallableKind,
}

#[derive(Clone)]
pub enum CallableKind {
    /// Index into interpreter function table.
    UserFunc,
    Sub,
    /// Native builtin closure.
    Native(Rc<dyn Fn(&[Value]) -> Result<Value, String>>),
}

#[derive(Clone)]
pub struct BuiltinFn {
    pub name: String,
    pub func: Rc<dyn Fn(&[Value]) -> Result<Value, String>>,
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "Null"),
            Value::Int(v) => write!(f, "Int({})", v),
            Value::Float(v) => write!(f, "Float({})", v),
            Value::Str(s) => write!(f, "Str({:?})", s),
            Value::Bool(b) => write!(f, "Bool({})", b),
            Value::List(_) => write!(f, "List(..)"),
            Value::Dict(_) => write!(f, "Dict(..)"),
            Value::Class(_) => write!(f, "Class(..)"),
            Value::Func(_) => write!(f, "Func(..)"),
            Value::Builtin(_) => write!(f, "Builtin(..)"),
        }
    }
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "NULL",
            Value::Int(_) => "INT",
            Value::Float(_) => "FLOAT",
            Value::Str(_) => "STRING",
            Value::Bool(_) => "BOOL",
            Value::List(_) => "LIST",
            Value::Dict(_) => "DICT",
            Value::Class(_) => "CLASS",
            Value::Func(_) => "FUNCTION",
            Value::Builtin(_) => "BUILTIN",
        }
    }

    pub fn is_truthy(&self) -> Result<bool, String> {
        match self {
            Value::Null => Ok(false),
            Value::Int(v) => Ok(*v != 0),
            Value::Float(v) => Ok(*v != 0.0),
            Value::Str(s) => Ok(!s.is_empty()),
            Value::Bool(b) => Ok(*b),
            Value::List(l) => Ok(!l.borrow().is_empty()),
            Value::Dict(d) => Ok(!d.borrow().is_empty()),
            Value::Class(_) => Ok(true),
            Value::Func(_) | Value::Builtin(_) => Ok(true),
        }
    }

    pub fn to_display(&self) -> String {
        match self {
            Value::Null => "NULL".to_string(),
            Value::Int(v) => v.to_string(),
            Value::Float(v) => {
                if v.fract() == 0.0 { format!("{:.1}", v) } else { format!("{}", v) }
            }
            Value::Str(s) => s.clone(),
            Value::Bool(b) => if *b { "TRUE".to_string() } else { "FALSE".to_string() },
            Value::List(l) => {
                let items: Vec<String> = l.borrow().iter().map(|v| v.to_display()).collect();
                format!("[{}]", items.join(", "))
            }
            Value::Dict(d) => {
                let items: Vec<String> = d.borrow().iter().map(|(k, v)| format!("{}: {}", k, v.to_display())).collect();
                format!("{{{}}}", items.join(", "))
            }
            Value::Class(o) => {
                let o = o.borrow();
                let items: Vec<String> = o.fields.iter().map(|(k, v)| format!("{}: {}", k, v.to_display())).collect();
                format!("{}{{{}}}", o.class_name, items.join(", "))
            }
            Value::Func(c) => format!("<function {}>", c.name),
            Value::Builtin(b) => format!("<builtin {}>", b.name),
        }
    }

    /// Convert to a JSON value (used by JSON library and DB query binding).
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Int(v) => {
                serde_json::Number::from(*v).into()
            }
            Value::Float(v) => serde_json::Number::from_f64(*v).map(serde_json::Value::Number).unwrap_or(serde_json::Value::Null),
            Value::Str(s) => serde_json::Value::String(s.clone()),
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::List(l) => serde_json::Value::Array(l.borrow().iter().map(|v| v.to_json()).collect()),
            Value::Dict(d) => {
                let mut m = serde_json::Map::new();
                for (k, v) in d.borrow().iter() { m.insert(k.clone(), v.to_json()); }
                serde_json::Value::Object(m)
            }
            Value::Class(o) => {
                let o = o.borrow();
                let mut m = serde_json::Map::new();
                m.insert("__class__".to_string(), serde_json::Value::String(o.class_name.clone()));
                for (k, v) in o.fields.iter() { m.insert(k.clone(), v.to_json()); }
                serde_json::Value::Object(m)
            }
            Value::Func(_) | Value::Builtin(_) => serde_json::Value::Null,
        }
    }

    pub fn from_json(j: serde_json::Value) -> Value {
        match j {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() { Value::Int(i) }
                else { Value::Float(n.as_f64().unwrap_or(0.0)) }
            }
            serde_json::Value::String(s) => Value::Str(s),
            serde_json::Value::Array(a) => Value::List(Rc::new(RefCell::new(a.into_iter().map(Value::from_json).collect()))),
            serde_json::Value::Object(o) => {
                let pairs: Vec<(String, Value)> = o.into_iter().map(|(k, v)| (k, Value::from_json(v))).collect();
                Value::Dict(Rc::new(RefCell::new(pairs)))
            }
        }
    }

    pub fn matches_type(&self, anno: &TypeAnno) -> bool {
        match anno {
            TypeAnno::Any => true,
            TypeAnno::Int => matches!(self, Value::Int(_)),
            TypeAnno::Float => matches!(self, Value::Float(_) | Value::Int(_)),
            TypeAnno::String => matches!(self, Value::Str(_)),
            TypeAnno::Bool => matches!(self, Value::Bool(_)),
            TypeAnno::List => matches!(self, Value::List(_)),
            TypeAnno::Dict => matches!(self, Value::Dict(_) | Value::Class(_)),
            TypeAnno::Class(name) => {
                matches!(self, Value::Class(o) if o.borrow().class_name.eq_ignore_ascii_case(name))
            }
        }
    }
}

/// Coerce a value to an i64 (used by DB binding and indexing).
pub fn as_int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Int(i) => Ok(*i),
        Value::Float(f) => Ok(*f as i64),
        Value::Bool(b) => Ok(if *b { 1 } else { 0 }),
        Value::Str(s) => s.parse::<i64>().map_err(|_| format!("cannot convert '{}' to INT", s)),
        _ => Err(format!("cannot convert {} to INT", v.type_name())),
    }
}

pub fn as_float(v: &Value) -> Result<f64, String> {
    match v {
        Value::Int(i) => Ok(*i as f64),
        Value::Float(f) => Ok(*f),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Str(s) => s.parse::<f64>().map_err(|_| format!("cannot convert '{}' to FLOAT", s)),
        _ => Err(format!("cannot convert {} to FLOAT", v.type_name())),
    }
}

pub fn as_str(v: &Value) -> Result<String, String> {
    match v {
        Value::Null => Ok(String::new()),
        Value::Str(s) => Ok(s.clone()),
        _ => Ok(v.to_display()),
    }
}

pub fn as_bool(v: &Value) -> Result<bool, String> {
    v.is_truthy()
}

/// Helper: create a default value for a given type annotation (used for class fields and uninitialised DIM).
pub fn default_for(anno: &TypeAnno) -> Value {
    match anno {
        TypeAnno::Any | TypeAnno::Int => Value::Int(0),
        TypeAnno::Float => Value::Float(0.0),
        TypeAnno::String => Value::Str(String::new()),
        TypeAnno::Bool => Value::Bool(false),
        TypeAnno::List => Value::List(Rc::new(RefCell::new(Vec::new()))),
        TypeAnno::Dict => Value::Dict(Rc::new(RefCell::new(Vec::new()))),
        TypeAnno::Class(_) => Value::Null,
    }
}

/// Convert ClassDef to a Callable-like descriptor used by interpreter.
pub fn class_callable(_c: &ClassDef) -> () { () }
