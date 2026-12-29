//! Per-user persistent configuration stored under `/config/<username>`.
//!
//! Stores display resolution (`res`), UI scale (`scale`), desktop wallpaper
//! (`wallpaper`), shell aliases (`aliases`), shell command history (`history`),
//! and the internal terminal clipboard (`clipboard`) in RSFS with owner-only
//! permissions (`0o700` directory, `0o600` files). Because RustOS has no
//! process isolation, kernel code and root can still access these files.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::{display, rsfs, users};

const CONFIG_ROOT: &str = "/config";
static RELOAD_PENDING: AtomicBool = AtomicBool::new(false);
static WALLPAPER: AtomicUsize = AtomicUsize::new(0);

/// Desktop wallpaper presets selectable from Settings or `/config/<user>/wallpaper`.
pub const WALLPAPER_NAMES: [&str; 4] = ["Midnight", "Aurora", "Sunset", "Graphite"];
pub const WALLPAPER_PALETTES: [[u32; 3]; 4] = [
    [0x070B17, 0x0D1730, 0x1B2145],
    [0x06181C, 0x0B2B31, 0x16414A],
    [0x170B20, 0x2A1532, 0x3B1D2E],
    [0x0B0D12, 0x141820, 0x202531],
];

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

/// Parse a scale specification into per-mille (`None` = `auto`).
/// Accepts `auto`, `reset`, percentages (`150%`, `50..400`), or multipliers
/// (`1.5`, `2`, `0.75`, `0.5..4.0`).
pub fn parse_scale(s: &str) -> Result<Option<i32>, &'static str> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("reset") {
        return Ok(None);
    }
    let milli = if let Some(pct) = s.strip_suffix('%') {
        let p = pct.trim().parse::<i32>().map_err(|_| "invalid scale percentage")?;
        p.saturating_mul(10)
    } else if let Some((whole, frac)) = s.split_once('.') {
        let w = whole.trim().parse::<i32>().map_err(|_| "invalid scale number")?;
        let f = frac.trim();
        if f.is_empty() || f.len() > 3 || !f.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid scale decimal (up to 3 digits)");
        }
        let mut mul = 100i32;
        let mut frac_milli = 0i32;
        for b in f.bytes() {
            frac_milli += (b - b'0') as i32 * mul;
            mul /= 10;
        }
        w.saturating_mul(1000).saturating_add(frac_milli)
    } else {
        let n = s.parse::<i32>().map_err(|_| "invalid scale value")?;
        if n <= 10 {
            n.saturating_mul(1000)
        } else {
            n.saturating_mul(10)
        }
    };
    if !(500..=4000).contains(&milli) {
        return Err("scale must be between 50% (0.5) and 400% (4.0)");
    }
    Ok(Some(milli))
}

/// Load saved UI scale override from `/config/<username>/scale`.
pub fn load_scale() -> Option<i32> {
    let bytes = read_bytes("scale")?;
    let text = core::str::from_utf8(&bytes).ok()?;
    parse_scale(text).ok().flatten()
}

/// Save UI scale setting (`None` = auto) to `/config/<username>/scale`.
pub fn save_scale(scale_milli: Option<i32>) {
    let text = match scale_milli {
        None => String::from("auto\n"),
        Some(m) => {
            if m % 10 == 0 {
                format!("{}%\n", m / 10)
            } else {
                format!("{}.{:03}\n", m / 1000, m % 1000)
            }
        }
    };
    let _ = write_bytes("scale", text.as_bytes());
}

/// Apply the active user's saved scale override and request a GUI relayout if
/// the effective scale changed.
pub fn apply_saved_scale() {
    let desired = load_scale();
    if desired != crate::fb::scale_override() {
        crate::fb::set_scale_override(desired);
        crate::fb::request_relayout();
    }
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

/// Clear the saved manual display resolution so future boots follow the
/// monitor/driver auto-detected mode again.
pub fn clear_res() {
    let _ = write_bytes("res", b"auto\n");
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

/// Active wallpaper preset index (0..WALLPAPER_NAMES.len()).
pub fn wallpaper() -> usize {
    WALLPAPER.load(Ordering::Acquire).min(WALLPAPER_NAMES.len() - 1)
}

/// Load the wallpaper preset index from `/config/<username>/wallpaper`.
pub fn load_wallpaper() -> usize {
    let Some(bytes) = read_bytes("wallpaper") else { return 0; };
    let Ok(text) = core::str::from_utf8(&bytes) else { return 0; };
    let name = text.trim();
    WALLPAPER_NAMES
        .iter()
        .position(|n| n.eq_ignore_ascii_case(name))
        .unwrap_or(0)
}

/// Save a wallpaper preset to `/config/<username>/wallpaper` and make it active.
pub fn save_wallpaper(index: usize) -> bool {
    let index = index.min(WALLPAPER_NAMES.len() - 1);
    let text = format!("{}\n", WALLPAPER_NAMES[index]);
    if !write_bytes("wallpaper", text.as_bytes()) {
        return false;
    }
    WALLPAPER.store(index, Ordering::Release);
    true
}

/// Apply the active user's saved wallpaper preset (used at boot and after `su`).
pub fn apply_saved_wallpaper() {
    WALLPAPER.store(load_wallpaper(), Ordering::Release);
}

/// Load shell aliases from `/config/<username>/aliases` (`name=value` lines).
pub fn load_aliases() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(bytes) = read_bytes("aliases") else { return out; };
    let Ok(text) = core::str::from_utf8(&bytes) else { return out; };
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else { continue; };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || name.len() > 32 || value.len() > 256 || out.len() >= 64 {
            continue;
        }
        out.push((String::from(name), String::from(value)));
    }
    out
}

/// Persist shell aliases as `name=value` lines in `/config/<username>/aliases`.
pub fn save_aliases(entries: &[(String, String)]) -> bool {
    let mut out = String::new();
    for (name, value) in entries {
        out.push_str(name);
        out.push('=');
        out.push_str(value);
        out.push('\n');
    }
    write_bytes("aliases", out.as_bytes())
}

/// Request reloading per-user config after switching accounts via `su`.
pub fn request_reload() {
    RELOAD_PENDING.store(true, Ordering::Release);
}

pub fn take_reload_request() -> bool {
    RELOAD_PENDING.swap(false, Ordering::AcqRel)
}
