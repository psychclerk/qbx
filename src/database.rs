//! QBX SQLite interface. Exposes DB.OPEN / EXECUTE / QUERY / BEGIN / COMMIT /
//! ROLLBACK / CLOSE / BACKUP / RESTORE, plus a small connection pool keyed by
//! file path. Queries return rows as LIST<DICT>.

use crate::value::{Value, as_str, as_int, as_float};
use rusqlite::{Connection, params};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// One open connection per database path. We keep them in a global map behind
/// a Mutex; the interpreter borrows them briefly during DB.* calls.
static CONNECTIONS: Mutex<Option<HashMap<String, Connection>>> = Mutex::new(None);

fn with_conn<F, R>(path: &str, f: F) -> Result<R, String>
where F: FnOnce(&Connection) -> Result<R, String> {
    let mut map = CONNECTIONS.lock().map_err(|_| "DB lock poisoned".to_string())?;
    if map.is_none() { *map = Some(HashMap::new()); }
    let map = map.as_mut().unwrap();
    let key = path.to_lowercase();
    if !map.contains_key(&key) {
        let conn = if path.eq_ignore_ascii_case(":memory:") {
            Connection::open_in_memory().map_err(|e| format!("DB.OPEN failed: {}", e))?
        } else {
            Connection::open(Path::new(path)).map_err(|e| format!("DB.OPEN failed: {}", e))?
        };
        map.insert(key.clone(), conn);
    }
    let conn = map.get(&key).unwrap();
    f(conn)
}

pub fn open(args: &[Value]) -> Result<Value, String> {
    let path = as_str(&args.get(0).cloned().ok_or("DB.OPEN expects a path")?)?;
    // ensure connection exists
    with_conn(&path, |_| Ok(()))?;
    Ok(Value::Null)
}

pub fn close(args: &[Value]) -> Result<Value, String> {
    let path = as_str(&args.get(0).cloned().ok_or("DB.CLOSE expects a path")?)?;
    let mut map = CONNECTIONS.lock().map_err(|_| "DB lock poisoned".to_string())?;
    if let Some(map) = map.as_mut() {
        map.remove(&path.to_lowercase());
    }
    Ok(Value::Null)
}

/// Convert a QBX value into a rusqlite ToSql-compatible owned value.
enum SqlVal {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
    Bytes(Vec<u8>),
}
impl rusqlite::ToSql for SqlVal {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        use rusqlite::types::{ToSqlOutput, Value as V};
        use rusqlite::types::ValueRef;
        let out = match self {
            SqlVal::Null => ToSqlOutput::Owned(V::Null),
            SqlVal::Int(i) => ToSqlOutput::Owned(V::Integer(*i)),
            SqlVal::Float(f) => ToSqlOutput::Owned(V::Real(*f)),
            SqlVal::Text(s) => ToSqlOutput::Owned(V::Text(s.clone())),
            SqlVal::Bool(b) => ToSqlOutput::Owned(V::Integer(if *b { 1 } else { 0 })),
            SqlVal::Bytes(b) => ToSqlOutput::Borrowed(ValueRef::Blob(b.as_slice())),
        };
        Ok(out)
    }
}
fn to_sql_val(v: &Value) -> SqlVal {
    match v {
        Value::Null => SqlVal::Null,
        Value::Int(i) => SqlVal::Int(*i),
        Value::Float(f) => SqlVal::Float(*f),
        Value::Str(s) => SqlVal::Text(s.clone()),
        Value::Bool(b) => SqlVal::Bool(*b),
        Value::List(l) => {
            // serialise lists/dicts to JSON text
            SqlVal::Text(serde_json::to_string(&v.to_json()).unwrap_or_default())
        }
        Value::Dict(d) => SqlVal::Text(serde_json::to_string(&v.to_json()).unwrap_or_default()),
        Value::Class(_) => SqlVal::Null,
        Value::Func(_) | Value::Builtin(_) => SqlVal::Null,
    }
}

pub fn execute(args: &[Value]) -> Result<Value, String> {
    if args.is_empty() { return Err("DB.EXECUTE expects SQL".into()); }
    let path = if args.len() >= 3 { as_str(&args[args.len()-1])? } else { ":memory:".to_string() };
    // Try to detect a path argument. Convention: DB.EXECUTE(sql [, params] [, path]).
    // We default to ":memory:" unless a path was previously OPENed. If exactly one
    // connection is open we use it implicitly.
    let (path, sql_idx) = resolve_path(args)?;
    let _ = path;
    let sql = as_str(&args[sql_idx])?;
    let param_start = sql_idx + 1;
    let params_vals: Vec<Value> = if args.len() > param_start {
        // The parameters can be passed as a LIST literal or as individual args.
        match &args[param_start] {
            Value::List(_) => {
                if let Value::List(l) = &args[param_start] { l.borrow().clone() } else { Vec::new() }
            }
            _ => args[param_start..].to_vec(),
        }
    } else { Vec::new() };
    let path = resolve_path_str(args)?;
    with_conn(&path, |conn| {
        if params_vals.is_empty() {
            conn.execute(sql.as_str(), []).map_err(|e| format!("DB.EXECUTE failed: {}", e))?;
        } else {
            let binds: Vec<SqlVal> = params_vals.iter().map(to_sql_val).collect();
            let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b as &dyn rusqlite::ToSql).collect();
            conn.execute(sql.as_str(), refs.as_slice()).map_err(|e| format!("DB.EXECUTE failed: {}", e))?;
        }
        Ok(Value::Int(conn.changes() as i64))
    })
}

pub fn query(args: &[Value]) -> Result<Value, String> {
    if args.is_empty() { return Err("DB.QUERY expects SQL".into()); }
    let path = resolve_path_str(args)?;
    let sql_idx = resolve_sql_idx(args)?;
    let sql = as_str(&args[sql_idx])?;
    let param_start = sql_idx + 1;
    let params_vals: Vec<Value> = if args.len() > param_start {
        match &args[param_start] {
            Value::List(_) => { if let Value::List(l) = &args[param_start] { l.borrow().clone() } else { Vec::new() } }
            _ => args[param_start..].to_vec(),
        }
    } else { Vec::new() };
    with_conn(&path, |conn| {
        let binds: Vec<SqlVal> = params_vals.iter().map(to_sql_val).collect();
        let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b as &dyn rusqlite::ToSql).collect();
        let mut stmt = conn.prepare(sql.as_str()).map_err(|e| format!("DB.QUERY prepare failed: {}", e))?;
        let col_count = stmt.column_count();
        let col_names: Vec<String> = (0..col_count).map(|i| stmt.column_name(i).unwrap_or("").to_string()).collect();
        let rows = stmt.query_map(refs.as_slice(), |row| {
            let mut pairs: Vec<(String, Value)> = Vec::new();
            for i in 0..col_count {
                let v: rusqlite::Result<rusqlite::types::Value> = row.get(i);
                let val = match v {
                    Ok(rusqlite::types::Value::Null) => Value::Null,
                    Ok(rusqlite::types::Value::Integer(x)) => Value::Int(x),
                    Ok(rusqlite::types::Value::Real(x)) => Value::Float(x),
                    Ok(rusqlite::types::Value::Text(s)) => Value::Str(s),
                    Ok(rusqlite::types::Value::Blob(b)) => Value::Str(String::from_utf8_lossy(&b).to_string()),
                    Err(_) => Value::Null,
                };
                pairs.push((col_names[i].clone(), val));
            }
            Ok(Value::Dict(std::rc::Rc::new(std::cell::RefCell::new(pairs))))
        }).map_err(|e| format!("DB.QUERY failed: {}", e))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("DB.QUERY row failed: {}", e))?);
        }
        Ok(Value::List(std::rc::Rc::new(std::cell::RefCell::new(out))))
    })
}

pub fn begin(args: &[Value]) -> Result<Value, String> {
    let path = resolve_path_str(args)?;
    with_conn(&path, |c| { c.execute("BEGIN", []).map_err(|e| format!("DB.BEGIN failed: {}", e))?; Ok(Value::Null) })
}
pub fn commit(args: &[Value]) -> Result<Value, String> {
    let path = resolve_path_str(args)?;
    with_conn(&path, |c| { c.execute("COMMIT", []).map_err(|e| format!("DB.COMMIT failed: {}", e))?; Ok(Value::Null) })
}
pub fn rollback(args: &[Value]) -> Result<Value, String> {
    let path = resolve_path_str(args)?;
    with_conn(&path, |c| { c.execute("ROLLBACK", []).map_err(|e| format!("DB.ROLLBACK failed: {}", e))?; Ok(Value::Null) })
}

pub fn backup(args: &[Value]) -> Result<Value, String> {
    if args.len() < 2 { return Err("DB.BACKUP expects (src_path, dest_path)".into()); }
    let src = as_str(&args[0])?; let dst = as_str(&args[1])?;
    std::fs::copy(&src, &dst).map_err(|e| format!("DB.BACKUP failed: {}", e))?;
    Ok(Value::Null)
}
pub fn restore(args: &[Value]) -> Result<Value, String> {
    if args.len() < 2 { return Err("DB.RESTORE expects (backup_path, dest_path)".into()); }
    let src = as_str(&args[0])?; let dst = as_str(&args[1])?;
    std::fs::copy(&src, &dst).map_err(|e| format!("DB.RESTORE failed: {}", e))?;
    Ok(Value::Null)
}

/// Choose which DB connection to use. Strategy:
/// - If args end with a STRING that looks like a path (last arg is a string and a path arg was passed),
///   treat the LAST string as the path.
/// - Otherwise use the single open connection (or ":memory:" if exactly one is open).
fn resolve_path_str(args: &[Value]) -> Result<String, String> {
    // 1) explicit path arg
    if args.len() >= 2 {
        if let Value::Str(s) = &args[args.len()-1] {
            // only treat as path if it ends with .db/.sqlite/.sqlite3 or is ":memory:"
            let low = s.to_lowercase();
            if low == ":memory:" || low.ends_with(".db") || low.ends_with(".sqlite") || low.ends_with(".sqlite3") {
                return Ok(s.clone());
            }
        }
    }
    // 2) single open connection?
    let map = CONNECTIONS.lock().map_err(|_| "DB lock poisoned".to_string())?;
    if let Some(map) = map.as_ref() {
        if map.len() == 1 { return Ok(map.keys().next().unwrap().clone()); }
        if map.is_empty() {
            // auto-open :memory:
            return Ok(":memory:".to_string());
        }
        return Err(format!("Multiple DB connections open; pass the path as the last argument. Open: {:?}", map.keys().collect::<Vec<_>>()));
    }
    Ok(":memory:".to_string())
}
fn resolve_path(args: &[Value]) -> Result<(String, usize), String> {
    let p = resolve_path_str(args)?;
    Ok((p, 0))
}
fn resolve_sql_idx(args: &[Value]) -> Result<usize, String> {
    // sql is the first STRING argument
    for (i, a) in args.iter().enumerate() {
        if let Value::Str(_) = a { return Ok(i); }
    }
    Err("DB.QUERY expects a SQL string".into())
}

// keep helper imports used
#[allow(unused_imports)]
use std::cell::RefCell as _RefCell;
#[allow(unused_imports)]
use std::collections::HashMap as _HashMap;
