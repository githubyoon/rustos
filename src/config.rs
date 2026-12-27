//! Per-user persistent configuration stored under `/config/<username>`.
//!
//! Stores display resolution (`res`), shell command history (`history`), and
//! the internal terminal clipboard (`clipboard`) in RSFS with owner-only
//! permissions (`0o700` directory, `0o600` files). Because RustOS has no
//! process isolation, kernel code and root can still access these files.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::{display, rsfs, users};

const CONFIG_ROOT: &str = "/config";
static RELOAD_PENDING: AtomicBool = AtomicBool::new(false);

pub fn user_dir(name: &str) -> String {
    format!("{}/{}", CONFIG_ROOT, name)
}

pub fn user_file(name: &str, key: &str) -> String {
    format!("{}/{}/{}", CONFIG_ROOT, name, key)
}

/// Ensure `/config` (`0o755`, `0:0`) and `/config/<name>` (`0o700`, `uid:gid`) exist.
pub fn ensure_for(name: &str, uid: u32, gid: u32) -> Result<(), &'static str> {
    rsfs::mkdir_all_kernel(CONFIG_ROOT).map_err(|_| "cannot create /config")?;
    let _ = rsfs::set_metadata_kernel(CONFIG_ROOT, Some(0o755), Some(0), Some(0));
    let dir = user_dir(name);
    rsfs::mkdir_all_kernel(&dir).map_err(|_| "cannot create user config directory")?;
    let _ = rsfs::set_metadata_kernel(&dir, Some(0o700), Some(uid), Some(gid));
    Ok(())
}

/// Ensure the active user's `/config/<username>` directory exists.
pub fn ensure_current() {
    let uid = users::current_uid();
    let gid = users::current_gid();
    let name = users::current_name();
    let _ = ensure_for(&name, uid, gid);
}

fn read_bytes(key: &str) -> Option<Vec<u8>> {
    let path = user_file(&users::current_name(), key);
    rsfs::read_vec_kernel(&path).ok()
}

fn write_bytes(key: &str, data: &[u8]) -> bool {
    let uid = users::current_uid();
    let gid = users::current_gid();
    let name = users::current_name();
    if ensure_for(&name, uid, gid).is_err() {
        return false;
    }
    let path = user_file(&name, key);
    if rsfs::write_file_kernel(&path, data).is_err() {
        return false;
    }
    let _ = rsfs::set_metadata_kernel(&path, Some(0o600), Some(uid), Some(gid));
    true
}

/// Load saved display resolution from `/config/<username>/res`.
pub fn load_res() -> Option<(u32, u32)> {
    let bytes = read_bytes("res")?;
    let text = core::str::from_utf8(&bytes).ok()?;
    let (w, h) = display::parse_mode(text.trim())?;
    display::validate_basic(w, h).ok()?;
    Some((w, h))
}

/// Save display resolution to `/config/<username>/res` if it changed.
pub fn save_res(w: usize, h: usize) {
    if load_res() == Some((w as u32, h as u32)) {
        return;
    }
    let text = format!("{}x{}\n", w, h);
    let _ = write_bytes("res", text.as_bytes());
}

/// Queue a display mode switch to the active user's saved resolution if it
/// exists, is supported by the active backend, and differs from the current
/// framebuffer size.
pub fn apply_saved_res() {
    if let Some((w, h)) = load_res() {
        let (cw, ch) = crate::fb::screen_size();
        if (cw as u32, ch as u32) != (w, h) && display::check_mode(w, h).is_ok() {
            display::request(w, h);
        }
    }
}

/// Load shell command history bytes from `/config/<username>/history`.
pub fn load_history() -> Option<Vec<u8>> {
    read_bytes("history")
}

/// Save newline-separated shell command history to `/config/<username>/history`.
pub fn save_history(data: &[u8]) {
    let _ = write_bytes("history", data);
}

/// Load internal terminal clipboard bytes from `/config/<username>/clipboard`.
pub fn load_clipboard() -> Option<Vec<u8>> {
    read_bytes("clipboard")
}

/// Save internal terminal clipboard bytes to `/config/<username>/clipboard`.
pub fn save_clipboard(data: &[u8]) {
    let _ = write_bytes("clipboard", data);
}

/// Request reloading per-user config after switching accounts via `su`.
pub fn request_reload() {
    RELOAD_PENDING.store(true, Ordering::Release);
}

pub fn take_reload_request() -> bool {
    RELOAD_PENDING.swap(false, Ordering::AcqRel)
}
