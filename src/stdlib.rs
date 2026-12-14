//! QBX standard library: MATH, STRING, DATE, FILE, JSON, HTTP, SYSTEM, CHART helpers.
//!
//! Each builtin is registered into the interpreter as a `Builtin` callable,
//! reachable through the `LIB.FUNC(args)` method-call form. We also register
//! a small number of bare-name builtins (LEN, ABS, etc.) for convenience.

use crate::value::{Value, as_int, as_float, as_str, as_bool};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use crate::stdlib_dispatch::MethodContext;

pub fn math_abs(args: &[Value]) -> Result<Value, String> {
    let v = arg1(args)?;
    match v {
        Value::Int(i) => Ok(Value::Int(i.abs())),
        Value::Float(f) => Ok(Value::Float(f.abs())),
        _ => Err("ABS expects INT or FLOAT".into()),
    }
}
pub fn math_round(args: &[Value]) -> Result<Value, String> {
    let v = arg1(args)?;
    let f = as_float(&v)?;
    Ok(Value::Int(f.round() as i64))
}
pub fn math_floor(args: &[Value]) -> Result<Value, String> {
    let v = arg1(args)?; let f = as_float(&v)?; Ok(Value::Int(f.floor() as i64))
}
pub fn math_ceil(args: &[Value]) -> Result<Value, String> {
    let v = arg1(args)?; let f = as_float(&v)?; Ok(Value::Int(f.ceil() as i64))
}
pub fn math_sqrt(args: &[Value]) -> Result<Value, String> {
    let v = arg1(args)?; let f = as_float(&v)?; Ok(Value::Float(f.sqrt()))
}
pub fn math_power(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("POWER expects 2 args".into()); }
    let b = as_float(&args[0])?; let e = as_float(&args[1])?;
    Ok(Value::Float(b.powf(e)))
}
pub fn math_min(args: &[Value]) -> Result<Value, String> {
    if args.is_empty() { return Err("MIN expects at least 1 arg".into()); }
    let mut best = args[0].clone();
    for v in &args[1..] {
        if cmp_lt(v, &best)? { best = v.clone(); }
    }
    Ok(best)
}
pub fn math_max(args: &[Value]) -> Result<Value, String> {
    if args.is_empty() { return Err("MAX expects at least 1 arg".into()); }
    let mut best = args[0].clone();
    for v in &args[1..] {
        if cmp_lt(&best, v)? { best = v.clone(); }
    }
    Ok(best)
}
pub fn math_mod(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("MOD expects 2 args".into()); }
    let a = as_int(&args[0])?; let b = as_int(&args[1])?;
    if b == 0 { return Err("MOD by zero".into()); }
    Ok(Value::Int(a % b))
}
pub fn math_rand(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    let r = simple_rand();
    Ok(Value::Float(r))
}
pub fn math_randint(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("RANDINT expects (min, max)".into()); }
    let lo = as_int(&args[0])?; let hi = as_int(&args[1])?;
    if hi < lo { return Err("RANDINT max < min".into()); }
    let span = (hi - lo + 1) as u64;
    let r = (simple_rand() * span as f64) as i64;
    Ok(Value::Int(lo + r))
}

fn simple_rand() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) as u64;
    // xorshift over a static state
    use std::sync::Mutex;
    static STATE: Mutex<u64> = Mutex::new(0);
    let mut s = STATE.lock().unwrap();
    if *s == 0 { *s = nanos.wrapping_mul(2654435761) | 1; }
    let mut x = *s;
    x ^= x << 13; x ^= x >> 7; x ^= x << 17;
    *s = x;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

// ---------- STRING ----------
pub fn str_len(args: &[Value]) -> Result<Value, String> { let v = arg1(args)?; Ok(Value::Int(as_str(&v)?.chars().count() as i64)) }
pub fn str_left(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("LEFT expects 2 args".into()); }
    let s = as_str(&args[0])?; let n = as_int(&args[1])? as usize;
    let chars: Vec<char> = s.chars().collect();
    let take = n.min(chars.len());
    Ok(Value::Str(chars[..take].iter().collect()))
}
pub fn str_right(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("RIGHT expects 2 args".into()); }
    let s = as_str(&args[0])?; let n = as_int(&args[1])? as usize;
    let chars: Vec<char> = s.chars().collect();
    let take = n.min(chars.len());
    let start = chars.len() - take;
    Ok(Value::Str(chars[start..].iter().collect()))
}
pub fn str_mid(args: &[Value]) -> Result<Value, String> {
    if args.len() < 2 { return Err("MID expects at least 2 args".into()); }
    let s = as_str(&args[0])?; let start = as_int(&args[1])? as usize;
    let chars: Vec<char> = s.chars().collect();
    let start0 = start.saturating_sub(1).min(chars.len());
    let len = if args.len() >= 3 { as_int(&args[2])? as usize } else { chars.len() - start0 };
    let end = (start0 + len).min(chars.len());
    Ok(Value::Str(chars[start0..end].iter().collect()))
}
pub fn str_trim(args: &[Value]) -> Result<Value, String> { let v = arg1(args)?; Ok(Value::Str(as_str(&v)?.trim().to_string())) }
pub fn str_upper(args: &[Value]) -> Result<Value, String> { let v = arg1(args)?; Ok(Value::Str(as_str(&v)?.to_uppercase())) }
pub fn str_lower(args: &[Value]) -> Result<Value, String> { let v = arg1(args)?; Ok(Value::Str(as_str(&v)?.to_lowercase())) }
pub fn str_replace(args: &[Value]) -> Result<Value, String> {
    if args.len() != 3 { return Err("REPLACE expects 3 args".into()); }
    let s = as_str(&args[0])?; let from = as_str(&args[1])?; let to = as_str(&args[2])?;
    Ok(Value::Str(s.replace(&from, &to)))
}
pub fn str_split(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("SPLIT expects 2 args".into()); }
    let s = as_str(&args[0])?; let sep = as_str(&args[1])?;
    let parts: Vec<Value> = if sep.is_empty() {
        s.chars().map(|c| Value::Str(c.to_string())).collect()
    } else {
        s.split(sep.as_str()).map(|p| Value::Str(p.to_string())).collect()
    };
    Ok(Value::List(Rc::new(RefCell::new(parts))))
}
pub fn str_join(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("JOIN expects 2 args".into()); }
    let list = match &args[0] { Value::List(l) => l.clone(), _ => return Err("JOIN expects LIST".into()) };
    let sep = as_str(&args[1])?;
    let parts: Vec<String> = list.borrow().iter().map(as_str).collect::<Result<_, _>>()?;
    Ok(Value::Str(parts.join(&sep)))
}
pub fn str_instr(args: &[Value]) -> Result<Value, String> {
    if args.len() < 2 { return Err("INSTR expects at least 2 args".into()); }
    let (haystack, needle) = if args.len() == 2 {
        (as_str(&args[0])?, as_str(&args[1])?)
    } else {
        (as_str(&args[1])?, as_str(&args[2])?)
    };
    match haystack.find(&needle) {
        Some(byte_idx) => Ok(Value::Int(haystack[..byte_idx].chars().count() as i64 + 1)),
        None => Ok(Value::Int(0)),
    }
}
pub fn str_to_int(args: &[Value]) -> Result<Value, String> { let v = arg1(args)?; as_int(&v).map(Value::Int) }
pub fn str_to_float(args: &[Value]) -> Result<Value, String> { let v = arg1(args)?; as_float(&v).map(Value::Float) }
pub fn str_to_string(args: &[Value]) -> Result<Value, String> { let v = arg1(args)?; Ok(Value::Str(as_str(&v)?)) }
pub fn str_contains(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("CONTAINS expects 2 args".into()); }
    let s = as_str(&args[0])?; let sub = as_str(&args[1])?;
    Ok(Value::Bool(s.contains(&sub)))
}
pub fn str_starts(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("STARTSWITH expects 2 args".into()); }
    let s = as_str(&args[0])?; let p = as_str(&args[1])?;
    Ok(Value::Bool(s.starts_with(&p)))
}
pub fn str_ends(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("ENDSWITH expects 2 args".into()); }
    let s = as_str(&args[0])?; let p = as_str(&args[1])?;
    Ok(Value::Bool(s.ends_with(&p)))
}

// ---------- DATE ----------
use chrono::Datelike;
pub fn date_now(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    let now = chrono::Local::now();
    Ok(Value::Str(now.format("%Y-%m-%d %H:%M:%S").to_string()))
}
pub fn date_today(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    Ok(Value::Str(chrono::Local::now().format("%Y-%m-%d").to_string()))
}
pub fn date_time(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    Ok(Value::Str(chrono::Local::now().format("%H:%M:%S").to_string()))
}
pub fn date_year(args: &[Value]) -> Result<Value, String> { let _ = arg1(args)?; Ok(Value::Int(chrono::Local::now().year() as i64)) }
pub fn date_month(args: &[Value]) -> Result<Value, String> { let _ = arg1(args)?; Ok(Value::Int(chrono::Local::now().month() as i64)) }
pub fn date_day(args: &[Value]) -> Result<Value, String> { let _ = arg1(args)?; Ok(Value::Int(chrono::Local::now().day() as i64)) }
pub fn date_format(args: &[Value]) -> Result<Value, String> {
    if args.len() < 1 { return Err("FORMAT expects a date string".into()); }
    let s = as_str(&args[0])?;
    let fmt = if args.len() >= 2 { as_str(&args[1])? } else { "%Y-%m-%d".to_string() };
    let d = chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").map(|d| d.and_hms_opt(0,0,0).unwrap()))
        .map_err(|e| format!("bad date: {}", e))?;
    Ok(Value::Str(d.format(&fmt).to_string()))
}
pub fn date_add_days(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("ADDDAYS expects 2 args".into()); }
    let s = as_str(&args[0])?; let n = as_int(&args[1])?;
    let d = chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").map_err(|e| format!("bad date: {}", e))?;
    let nd = d + chrono::Duration::days(n);
    Ok(Value::Str(nd.format("%Y-%m-%d").to_string()))
}

// ---------- FILE ----------
pub fn file_read(args: &[Value]) -> Result<Value, String> {
    let path = as_str(&arg1(args)?)?;
    std::fs::read_to_string(&path).map(Value::Str).map_err(|e| format!("FILE.READ failed: {}", e))
}
pub fn file_write(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("FILE.WRITE expects 2 args".into()); }
    let path = as_str(&args[0])?; let content = as_str(&args[1])?;
    std::fs::write(&path, content).map_err(|e| format!("FILE.WRITE failed: {}", e))?;
    Ok(Value::Null)
}
pub fn file_append(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("FILE.APPEND expects 2 args".into()); }
    let path = as_str(&args[0])?; let content = as_str(&args[1])?;
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&path).map_err(|e| format!("FILE.APPEND failed: {}", e))?;
    f.write_all(content.as_bytes()).map_err(|e| format!("FILE.APPEND failed: {}", e))?;
    Ok(Value::Null)
}
pub fn file_exists(args: &[Value]) -> Result<Value, String> {
    let path = as_str(&arg1(args)?)?;
    Ok(Value::Bool(std::path::Path::new(&path).exists()))
}
pub fn file_delete(args: &[Value]) -> Result<Value, String> {
    let path = as_str(&arg1(args)?)?;
    std::fs::remove_file(&path).map_err(|e| format!("FILE.DELETE failed: {}", e))?;
    Ok(Value::Null)
}
pub fn file_listdir(args: &[Value]) -> Result<Value, String> {
    let path = as_str(&arg1(args)?)?;
    let mut items = Vec::new();
    for e in std::fs::read_dir(&path).map_err(|e| format!("FILE.LISTDIR failed: {}", e))? {
        if let Ok(entry) = e {
            items.push(Value::Str(entry.file_name().to_string_lossy().to_string()));
        }
    }
    Ok(Value::List(Rc::new(RefCell::new(items))))
}
pub fn file_copy(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("FILE.COPY expects 2 args".into()); }
    let from = as_str(&args[0])?; let to = as_str(&args[1])?;
    std::fs::copy(&from, &to).map_err(|e| format!("FILE.COPY failed: {}", e))?;
    Ok(Value::Null)
}
pub fn file_move(args: &[Value]) -> Result<Value, String> {
    if args.len() != 2 { return Err("FILE.MOVE expects 2 args".into()); }
    let from = as_str(&args[0])?; let to = as_str(&args[1])?;
    std::fs::rename(&from, &to).map_err(|e| format!("FILE.MOVE failed: {}", e))?;
    Ok(Value::Null)
}
pub fn file_mkdir(args: &[Value]) -> Result<Value, String> {
    let path = as_str(&arg1(args)?)?;
    std::fs::create_dir_all(&path).map_err(|e| format!("FILE.MKDIR failed: {}", e))?;
    Ok(Value::Null)
}

// ---------- JSON ----------
pub fn json_parse(args: &[Value]) -> Result<Value, String> {
    let s = as_str(&arg1(args)?)?;
    let j: serde_json::Value = serde_json::from_str(&s).map_err(|e| format!("JSON.PARSE failed: {}", e))?;
    Ok(Value::from_json(j))
}
pub fn json_stringify(args: &[Value]) -> Result<Value, String> {
    let v = arg1(args)?;
    let j = v.to_json();
    Ok(Value::Str(serde_json::to_string_pretty(&j).unwrap_or_default()))
}

// ---------- HTTP ----------
pub fn http_get(args: &[Value]) -> Result<Value, String> {
    let url = as_str(&arg1(args)?)?;
    let body = reqwest::blocking::get(&url).map_err(|e| format!("HTTP.GET failed: {}", e))?
        .text().map_err(|e| format!("HTTP.GET body failed: {}", e))?;
    Ok(Value::Str(body))
}
pub fn http_post(args: &[Value]) -> Result<Value, String> {
    if args.len() < 2 { return Err("HTTP.POST expects url and body".into()); }
    let url = as_str(&args[0])?; let body = as_str(&args[1])?;
    let client = reqwest::blocking::Client::new();
    let resp = client.post(&url).body(body).send().map_err(|e| format!("HTTP.POST failed: {}", e))?
        .text().map_err(|e| format!("HTTP.POST body failed: {}", e))?;
    Ok(Value::Str(resp))
}
pub fn http_post_json(args: &[Value]) -> Result<Value, String> {
    if args.len() < 2 { return Err("HTTP.POSTJSON expects url and value".into()); }
    let url = as_str(&args[0])?; let v = &args[1];
    let client = reqwest::blocking::Client::new();
    let resp = client.post(&url).json(&v.to_json()).send().map_err(|e| format!("HTTP.POSTJSON failed: {}", e))?
        .text().map_err(|e| format!("HTTP.POSTJSON body failed: {}", e))?;
    Ok(Value::Str(resp))
}
pub fn http_get_json(args: &[Value]) -> Result<Value, String> {
    let url = as_str(&arg1(args)?)?;
    let body = reqwest::blocking::get(&url).map_err(|e| format!("HTTP.GETJSON failed: {}", e))?
        .text().map_err(|e| format!("HTTP.GETJSON body failed: {}", e))?;
    let j: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("HTTP.GETJSON parse failed: {}", e))?;
    Ok(Value::from_json(j))
}
pub fn http_put(args: &[Value]) -> Result<Value, String> {
    if args.len() < 2 { return Err("HTTP.PUT expects url and body".into()); }
    let url = as_str(&args[0])?; let body = as_str(&args[1])?;
    let client = reqwest::blocking::Client::new();
    let resp = client.put(&url).body(body).send().map_err(|e| format!("HTTP.PUT failed: {}", e))?
        .text().map_err(|e| format!("HTTP.PUT body failed: {}", e))?;
    Ok(Value::Str(resp))
}
pub fn http_delete(args: &[Value]) -> Result<Value, String> {
    let url = as_str(&arg1(args)?)?;
    let client = reqwest::blocking::Client::new();
    let resp = client.delete(&url).send().map_err(|e| format!("HTTP.DELETE failed: {}", e))?
        .text().map_err(|e| format!("HTTP.DELETE body failed: {}", e))?;
    Ok(Value::Str(resp))
}

// ---------- SYSTEM ----------
pub fn sys_appdir(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    let dir = std::env::current_exe().map(|p| p.parent().unwrap_or(std::path::Path::new(".")).to_string_lossy().to_string()).unwrap_or_else(|_| ".".to_string());
    Ok(Value::Str(dir))
}
pub fn sys_cwd(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    let dir = std::env::current_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| ".".to_string());
    Ok(Value::Str(dir))
}
pub fn sys_env(args: &[Value]) -> Result<Value, String> {
    let name = as_str(&arg1(args)?)?;
    Ok(Value::Str(std::env::var(&name).unwrap_or_default()))
}
pub fn sys_os(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    Ok(Value::Str(std::env::consts::OS.to_string()))
}
pub fn sys_args(args: &[Value]) -> Result<Value, String> {
    let _ = args;
    let items: Vec<Value> = std::env::args().map(Value::Str).collect();
    Ok(Value::List(Rc::new(RefCell::new(items))))
}
pub fn sys_exit(args: &[Value]) -> Result<Value, String> {
    let code = if args.is_empty() { 0 } else { as_int(&args[0]).unwrap_or(0) };
    std::process::exit(code as i32);
}
pub fn sys_log(args: &[Value]) -> Result<Value, String> {
    let parts: Vec<String> = args.iter().map(|v| v.to_display()).collect();
    eprintln!("{}", parts.join(" "));
    Ok(Value::Null)
}

// ---------- helpers ----------
pub fn arg1(args: &[Value]) -> Result<Value, String> {
    if args.is_empty() { return Err("expected 1 argument, got 0".into()); }
    Ok(args[0].clone())
}
pub fn cmp_lt(a: &Value, b: &Value) -> Result<bool, String> {
    use Value::*;
    match (a, b) {
        (Int(x), Int(y)) => Ok(x < y),
        (Float(x), Float(y)) => Ok(x < y),
        (Int(x), Float(y)) => Ok((*x as f64) < *y),
        (Float(x), Int(y)) => Ok(*x < (*y as f64)),
        (Str(x), Str(y)) => Ok(x < y),
        _ => Err(format!("cannot compare {} with {}", a.type_name(), b.type_name())),
    }
}

// ---------- Collection method dispatcher ----------
/// Methods called as `list.METHOD(args)` or `dict.METHOD(args)`.
pub fn dispatch_collection_method(mc: &MethodContext, recv: &Value, method: &str, args: &[Value]) -> Result<Value, String> {
    let _ = mc;
    let mup = method.to_uppercase();
    match recv {
        Value::List(l) => {
            let mut list = l.borrow_mut();
            match mup.as_str() {
                "ADD" | "APPEND" => { for a in args { list.push(a.clone()); } Ok(Value::Null) }
                "INSERT" => {
                    if args.len() < 2 { return Err("INSERT expects (index, value)".into()); }
                    let idx = as_int(&args[0])? as usize;
                    let idx = idx.min(list.len());
                    list.insert(idx, args[1].clone());
                    Ok(Value::Null)
                }
                "REMOVE" => {
                    if args.is_empty() { return Err("REMOVE expects a value".into()); }
                    let target = &args[0];
                    let before = list.len();
                    list.retain(|v| !value_eq(v, target));
                    Ok(Value::Bool(list.len() < before))
                }
                "REMOVEAT" => {
                    let idx = as_int(&args[0])? as usize;
                    if idx >= list.len() { return Err("REMOVEAT index out of range".into()); }
                    list.remove(idx);
                    Ok(Value::Null)
                }
                "POP" => {
                    if list.is_empty() { return Err("POP on empty list".into()); }
                    Ok(list.pop().unwrap())
                }
                "CLEAR" => { list.clear(); Ok(Value::Null) }
                "COUNT" => Ok(Value::Int(list.len() as i64)),
                "CONTAINS" => { let t = &args[0]; Ok(Value::Bool(list.iter().any(|v| value_eq(v, t)))) }
                "SORT" => {
                    list.sort_by(|a, b| cmp_order(a, b));
                    Ok(Value::Null)
                }
                "REVERSE" => { list.reverse(); Ok(Value::Null) }
                "INDEXOF" => {
                    let t = &args[0];
                    let idx = list.iter().position(|v| value_eq(v, t)).map(|i| i as i64).unwrap_or(-1);
                    Ok(Value::Int(idx))
                }
                "JOIN" => {
                    let sep = as_str(&args[0])?;
                    let parts: Vec<String> = list.iter().map(as_str).collect::<Result<_, _>>()?;
                    Ok(Value::Str(parts.join(&sep)))
                }
                _ => Err(format!("LIST has no method '{}'", method)),
            }
        }
        Value::Dict(d) => {
            let mut dict = d.borrow_mut();
            match mup.as_str() {
                "ADD" | "SET" => {
                    if args.len() != 2 { return Err("ADD expects (key, value)".into()); }
                    let key = as_str(&args[0])?;
                    let val = args[1].clone();
                    if let Some(p) = dict.iter_mut().find(|(k, _)| *k == key) { p.1 = val; }
                    else { dict.push((key, val)); }
                    Ok(Value::Null)
                }
                "REMOVE" => {
                    let key = as_str(&args[0])?;
                    let before = dict.len();
                    dict.retain(|(k, _)| *k != key);
                    Ok(Value::Bool(dict.len() < before))
                }
                "CONTAINS" => { let key = as_str(&args[0])?; Ok(Value::Bool(dict.iter().any(|(k, _)| *k == key))) }
                "KEYS" => {
                    let keys: Vec<Value> = dict.iter().map(|(k, _)| Value::Str(k.clone())).collect();
                    Ok(Value::List(Rc::new(RefCell::new(keys))))
                }
                "VALUES" => {
                    let vals: Vec<Value> = dict.iter().map(|(_, v)| v.clone()).collect();
                    Ok(Value::List(Rc::new(RefCell::new(vals))))
                }
                "COUNT" => Ok(Value::Int(dict.len() as i64)),
                "CLEAR" => { dict.clear(); Ok(Value::Null) }
                "GET" => {
                    let key = as_str(&args[0])?;
                    Ok(dict.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or(Value::Null))
                }
                "HAS" => { let key = as_str(&args[0])?; Ok(Value::Bool(dict.iter().any(|(k, _)| *k == key))) }
                _ => Err(format!("DICT has no method '{}'", method)),
            }
        }
        Value::Str(s) => {
            // string methods invoked as "hello".UPPER()
            let sm = s.clone();
            match mup.as_str() {
                "UPPER" => Ok(Value::Str(sm.to_uppercase())),
                "LOWER" => Ok(Value::Str(sm.to_lowercase())),
                "TRIM" => Ok(Value::Str(sm.trim().to_string())),
                "LEN" => Ok(Value::Int(sm.chars().count() as i64)),
                "CONTAINS" => { let needle = as_str(&args[0])?; Ok(Value::Bool(sm.contains(&needle))) }
                "REPLACE" => { let from = as_str(&args[0])?; let to = as_str(&args[1])?; Ok(Value::Str(sm.replace(&from, &to))) }
                "SPLIT" => { let sep = as_str(&args[0])?; let parts: Vec<Value> = sm.split(&sep.as_str()).map(|p| Value::Str(p.to_string())).collect(); Ok(Value::List(Rc::new(RefCell::new(parts)))) }
                _ => Err(format!("STRING has no method '{}'", method)),
            }
        }
        _ => Err(format!("cannot call method '{}' on {}", method, recv.type_name())),
    }
}

pub fn value_eq(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (Null, Null) => true,
        (Int(x), Int(y)) => x == y,
        (Float(x), Float(y)) => x == y,
        (Int(x), Float(y)) => (*x as f64) == *y,
        (Float(x), Int(y)) => *x == (*y as f64),
        (Str(x), Str(y)) => x == y,
        (Bool(x), Bool(y)) => x == y,
        _ => false,
    }
}

pub fn cmp_order(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    use Value::*;
    match (a, b) {
        (Int(x), Int(y)) => x.cmp(y),
        (Float(x), Float(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Int(x), Float(y)) => (*x as f64).partial_cmp(y).unwrap_or(Ordering::Equal),
        (Float(x), Int(y)) => x.partial_cmp(&(*y as f64)).unwrap_or(Ordering::Equal),
        (Str(x), Str(y)) => x.cmp(y),
        (Bool(x), Bool(y)) => x.cmp(y),
        _ => Ordering::Equal,
    }
}

/// Static registry of `LIB.FUNC` names. Each entry is (lib_upper, fn_upper).
pub fn lib_table() -> Vec<(&'static str, Vec<(&'static str, fn(&[Value]) -> Result<Value, String>)>)> {
    vec![
        ("MATH", vec![
            ("ABS", math_abs), ("ROUND", math_round), ("FLOOR", math_floor), ("CEIL", math_ceil),
            ("SQRT", math_sqrt), ("POWER", math_power), ("MIN", math_min), ("MAX", math_max),
            ("MOD", math_mod), ("RAND", math_rand), ("RANDINT", math_randint),
        ]),
        ("STRING", vec![
            ("LEN", str_len), ("LEFT", str_left), ("RIGHT", str_right), ("MID", str_mid),
            ("TRIM", str_trim), ("UPPER", str_upper), ("LOWER", str_lower),
            ("REPLACE", str_replace), ("SPLIT", str_split), ("JOIN", str_join), ("INSTR", str_instr),
            ("TOINT", str_to_int), ("TOFLOAT", str_to_float), ("TOSTRING", str_to_string),
            ("CONTAINS", str_contains), ("STARTSWITH", str_starts), ("ENDSWITH", str_ends),
        ]),
        ("DATE", vec![
            ("NOW", date_now), ("TODAY", date_today), ("TIME", date_time),
            ("YEAR", date_year), ("MONTH", date_month), ("DAY", date_day),
            ("FORMAT", date_format), ("ADDDAYS", date_add_days),
        ]),
        ("FILE", vec![
            ("READ", file_read), ("WRITE", file_write), ("APPEND", file_append),
            ("EXISTS", file_exists), ("DELETE", file_delete), ("LISTDIR", file_listdir),
            ("COPY", file_copy), ("MOVE", file_move), ("MKDIR", file_mkdir),
        ]),
        ("JSON", vec![
            ("PARSE", json_parse), ("STRINGIFY", json_stringify),
        ]),
        ("HTTP", vec![
            ("GET", http_get), ("POST", http_post), ("POSTJSON", http_post_json),
            ("GETJSON", http_get_json), ("PUT", http_put), ("DELETE", http_delete),
        ]),
        ("SYSTEM", vec![
            ("APPDIR", sys_appdir), ("CWD", sys_cwd), ("ENV", sys_env), ("OS", sys_os),
            ("ARGS", sys_args), ("EXIT", sys_exit), ("LOG", sys_log),
        ]),
    ]
}
