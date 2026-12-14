//! QBX executable builder.
//!
//! `qbx build foo.bas` produces a standalone executable by embedding the
//! `.BAS` source as a payload appended to a copy of the `qbx` runtime binary.
//! At runtime the binary detects the payload via a fixed-size trailer at the
//! very end of the file and runs the embedded source directly.
//!
//! The payload trailer is 32 bytes:
//!   bytes  0..24  : magic  "QBX_EMBEDDED_PAYLOAD_TRAILER"
//!   bytes 24..32  : little-endian u64 payload length
//! The payload itself (raw UTF-8 .BAS source) is written immediately before
//! the trailer. The host binary is copied verbatim before the payload.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const TRAILER_MAGIC: &[u8; 28] = b"QBX_EMBEDDED_PAYLOAD_TRAILER";

/// Read the embedded payload from the current executable, if present.
pub fn embedded_payload() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let data = fs::read(&exe).ok()?;
    if data.len() < 36 { return None; }
    let trailer = &data[data.len() - 36..];
    if &trailer[0..28] != TRAILER_MAGIC { return None; }
    let payload_len = u64::from_le_bytes(trailer[28..36].try_into().unwrap()) as usize;
    if data.len() < 36 + payload_len { return None; }
    let start = data.len() - 36 - payload_len;
    let payload = &data[start..start + payload_len];
    String::from_utf8(payload.to_vec()).ok()
}

/// Build an executable from `bas_path` into `out_path`.
/// Returns the path to the produced executable.
pub fn build_executable(bas_path: &Path, out_path: &Path) -> Result<PathBuf, String> {
    let src = fs::read(bas_path).map_err(|e| format!("cannot read {}: {}", bas_path.display(), e))?;
    // Locate the host qbx binary (the currently running exe).
    let host = std::env::current_exe().map_err(|e| format!("cannot locate host binary: {}", e))?;
    let host_data = fs::read(&host).map_err(|e| format!("cannot read host binary: {}", e))?;
    // Strip any previous payload from the host (idempotent builds).
    let base = strip_payload(&host_data);
    let mut out = Vec::with_capacity(base.len() + src.len() + 36);
    out.extend_from_slice(&base);
    out.extend_from_slice(&src);
    out.extend_from_slice(TRAILER_MAGIC);
    out.extend_from_slice(&(src.len() as u64).to_le_bytes());
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create output dir: {}", e))?;
    }
    let mut f = fs::File::create(out_path).map_err(|e| format!("cannot create output file: {}", e))?;
    f.write_all(&out).map_err(|e| format!("cannot write output file: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(out_path).map_err(|e| e.to_string())?.permissions();
        perms.set_mode(0o755);
        let _ = fs::set_permissions(out_path, perms);
    }
    Ok(out_path.to_path_buf())
}

fn strip_payload(data: &[u8]) -> Vec<u8> {
    if data.len() < 36 { return data.to_vec(); }
    let trailer = &data[data.len() - 36..];
    if &trailer[0..28] != TRAILER_MAGIC { return data.to_vec(); }
    let payload_len = u64::from_le_bytes(trailer[28..36].try_into().unwrap()) as usize;
    if data.len() < 36 + payload_len { return data.to_vec(); }
    let base_end = data.len() - 36 - payload_len;
    data[..base_end].to_vec()
}
