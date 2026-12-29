//! Settings app: a persistent control center for desktop appearance, display
//! options, and shell aliases. Changes are written to `/config/<username>`.
//!
//! The app follows the same off-screen 1080x500 canvas pattern as the other
//! built-in apps. Mouse geometry is shared between rendering and hit testing
//! through the `*_rect` helpers below.

use alloc::format;
use alloc::string::String;

use crate::canvas::Canvas;

use super::{
    dlg_rect_hit, draw_btn_at, draw_ellipsis, TextBuf, APP_BUF, APP_H, APP_W, C_ACCENT, C_APP_BG,
    C_CARD, C_CARD_BORDER, C_DIVIDER, C_GREEN, C_INPUT, C_MUTED, C_RED, C_SELECT, C_TEXT,
};

const SIDEBAR_W: i32 = 264;
const NAV_X: i32 = 18;
const NAV_Y: i32 = 128;
const NAV_W: i32 = 216;
const NAV_H: i32 = 42;
const NAV_GAP: i32 = 8;
const NAV_COUNT: usize = 4;
const NAV_LABELS: [&str; NAV_COUNT] = ["Appearance", "Display", "Aliases", "About"];
const TAB_TITLES: [&str; NAV_COUNT] = ["Appearance", "Display", "Shell aliases", "About & system"];
const TAB_SUBTITLES: [&str; NAV_COUNT] = [
    "Personalize your desktop",
    "Resolution, sharpness, and UI scale",
    "Shortcuts for the RustOS shell",
    "Account, desktop, and session information",
];

const CONTENT_X: i32 = 310;
const CONTENT_RIGHT: i32 = 1038;
const CONTENT_W: i32 = CONTENT_RIGHT - CONTENT_X;

const C_SIDEBAR: u32 = 0x0A1120;
const C_SIDE_PILL: u32 = 0x131E33;
const C_SIDE_ACTIVE: u32 = 0x173158;
const C_OK: u32 = 0x34D399;
const INPUT_MAX: usize = 288;
const MSG_MAX: usize = 88;

// Appearance tab geometry.
const WALL_Y: i32 = 146;
const WALL_H: i32 = 198;
const WALL_W: i32 = 170;
const WALL_STEP: i32 = 186;

// Display tab geometry.
const MODE_COLS: usize = 4;
const MODE_ROWS: usize = 3;
const MODE_PAGE: usize = MODE_COLS * MODE_ROWS;
const MODE_Y: i32 = 140;
const MODE_W: i32 = 174;
const MODE_H: i32 = 36;
const MODE_GX: i32 = 10;
const MODE_GY: i32 = 10;
const PREV_RECT: (i32, i32, i32, i32) = (CONTENT_X, 278, 96, 30);
const AUTO_RES_RECT: (i32, i32, i32, i32) = (CONTENT_X + 108, 278, 122, 30);
const NEXT_RECT: (i32, i32, i32, i32) = (CONTENT_RIGHT - 96, 278, 96, 30);
const SCALE_OPTIONS: [Option<i32>; 5] = [None, Some(1000), Some(1250), Some(1500), Some(2000)];
const SCALE_LABELS: [&str; 5] = ["Auto", "100%", "125%", "150%", "200%"];
const SCALE_WIDTHS: [i32; 5] = [82, 90, 90, 90, 90];
const SCALE_GAP: i32 = 10;
const SCALE_Y: i32 = 388;
const SCALE_H: i32 = 36;

// Shell tab geometry.
const ALIAS_FIELD: (i32, i32, i32, i32) = (CONTENT_X, 136, 500, 42);
const ALIAS_ADD: (i32, i32, i32, i32) = (810, 136, 124, 42);
const ALIAS_CLEAR: (i32, i32, i32, i32) = (946, 136, 92, 42);
const ALIAS_MSG_Y: i32 = 188;
const ALIAS_LIST_Y: i32 = 250;
const ALIAS_ROW_H: i32 = 40;
const ALIAS_ROW_STEP: i32 = 50;
const ALIAS_ROWS: usize = 5;
const ALIAS_ROW_W: i32 = CONTENT_W;
const ALIAS_REMOVE_W: i32 = 104;

// About tab geometry.
const INFO_Y: i32 = 124;
const INFO_H: i32 = 180;
const INFO_LEFT_W: i32 = 334;
const INFO_RIGHT_X: i32 = 654;
const INFO_RIGHT_W: i32 = 384;
const ACTIONS_Y: i32 = 312;
const ACTIONS_H: i32 = 158;
const ACT_ROW1_Y: i32 = 352;
const ACT_ROW2_Y: i32 = 402;
const ACT_H: i32 = 38;
const ACT_TERMINAL: (i32, i32, i32, i32) = (316, ACT_ROW1_Y, 224, ACT_H);
const ACT_WALLPAPER: (i32, i32, i32, i32) = (548, ACT_ROW1_Y, 264, ACT_H);
const ACT_SCALE: (i32, i32, i32, i32) = (820, ACT_ROW1_Y, 200, ACT_H);
const ACT_REBOOT: (i32, i32, i32, i32) = (316, ACT_ROW2_Y, 120, ACT_H);
const ACT_SHUTDOWN: (i32, i32, i32, i32) = (446, ACT_ROW2_Y, 152, ACT_H);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    None,
    /// A display mode or scale change was requested; the GUI event loop will
    /// relayout on its next pass.
    Relayout,
    /// Change the desktop wallpaper and repaint the whole screen.
    Wallpaper,
    /// Switch the shared GUI window to the Terminal app.
    OpenTerminal,
    /// Run a built-in shell command (restart / power off actions).
    Run(&'static str),
}

/// Persistent UI state for the Settings app.
pub struct SettingsState {
    tab: usize,
    res_page: usize,
    editing: bool,
    input: [u8; INPUT_MAX],
    input_len: usize,
    message: [u8; MSG_MAX],
    message_len: usize,
    message_err: bool,
}

impl SettingsState {
    pub fn new() -> Self {
        SettingsState {
            tab: 0,
            res_page: 0,
            editing: false,
            input: [0; INPUT_MAX],
            input_len: 0,
            message: [0; MSG_MAX],
            message_len: 0,
            message_err: false,
        }
    }

    fn clear_message(&mut self) {
        self.message_len = 0;
        self.message_err = false;
    }

    fn set_message(&mut self, text: &str, err: bool) {
        let bytes = text.as_bytes();
        let n = bytes.len().min(MSG_MAX);
        self.message[..n].copy_from_slice(&bytes[..n]);
        self.message_len = n;
        self.message_err = err;
    }

    fn message_str(&self) -> &str {
        core::str::from_utf8(&self.message[..self.message_len]).unwrap_or("")
    }
}

/// Called when Settings becomes the visible app, so stale focus/messages clear.
pub fn settings_activate(state: &mut SettingsState) {
    state.editing = false;
    state.clear_message();
}

fn nav_rect(index: usize) -> (i32, i32, i32, i32) {
    (
        NAV_X,
        NAV_Y + index as i32 * (NAV_H + NAV_GAP),
        NAV_W,
        NAV_H,
    )
}


fn wall_card(index: usize) -> (i32, i32, i32, i32) {
    (CONTENT_X + index as i32 * WALL_STEP, WALL_Y, WALL_W, WALL_H)
}

fn mode_rect(slot: usize) -> (i32, i32, i32, i32) {
    let col = slot % MODE_COLS;
    let row = slot / MODE_COLS;
    (
        CONTENT_X + col as i32 * (MODE_W + MODE_GX),
        MODE_Y + row as i32 * (MODE_H + MODE_GY),
        MODE_W,
        MODE_H,
    )
}

fn scale_rect(index: usize) -> (i32, i32, i32, i32) {
    let mut x = CONTENT_X;
    for i in 0..index {
        x += SCALE_WIDTHS[i] + SCALE_GAP;
    }
    (x, SCALE_Y, SCALE_WIDTHS[index], SCALE_H)
}

fn alias_row_rect(slot: usize) -> (i32, i32, i32, i32) {
    (
        CONTENT_X,
        ALIAS_LIST_Y + slot as i32 * ALIAS_ROW_STEP,
        ALIAS_ROW_W,
        ALIAS_ROW_H,
    )
}

fn alias_remove_rect(slot: usize) -> (i32, i32, i32, i32) {
    let (rx, ry, rw, _) = alias_row_rect(slot);
    (rx + rw - ALIAS_REMOVE_W - 12, ry + 6, ALIAS_REMOVE_W, 28)
}

fn hit(r: (i32, i32, i32, i32), x: i32, y: i32) -> bool {
    dlg_rect_hit(x, y, r.0, r.1, r.2, r.3)
}

fn clean_alias_rhs(s: &str) -> &str {
    let t = s.trim();
    let b = t.as_bytes();
    if b.len() >= 2
        && ((b[0] == b'\'' && b[b.len() - 1] == b'\'')
            || (b[0] == b'"' && b[b.len() - 1] == b'"'))
    {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

fn commit_alias(state: &mut SettingsState) {
    let text = core::str::from_utf8(&state.input[..state.input_len]).unwrap_or("");
    let text = text.trim();
    if text.is_empty() {
        state.set_message("Type name=command, for example: ll=ls -l", true);
        return;
    }
    let Some(eq) = text.find('=') else {
        state.set_message("Use name=command, for example: ll=ls -l", true);
        return;
    };
    let name = text[..eq].trim();
    let value = clean_alias_rhs(&text[eq + 1..]);
    match crate::shell::alias_set(name, value) {
        Ok(()) => {
            let mut msg = String::from("Saved alias ");
            msg.push_str(name);
            msg.push_str(" to /config/<user>/aliases");
            state.set_message(&msg, false);
            state.input_len = 0;
            state.editing = true;
        }
        Err(e) => state.set_message(e, true),
    }
}

fn wallpaper_at(palette: &[u32; 3], y: i32, h: i32) -> u32 {
    let mid = (h * 42) / 100;
    if y <= mid {
        crate::fb::lerp_rgb(palette[0], palette[1], y, mid.max(1))
    } else {
        crate::fb::lerp_rgb(palette[1], palette[2], y - mid, (h - mid).max(1))
    }
}

fn paint_wallpaper_preview(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, palette: &[u32; 3]) {
    c.round_rect(x, y, w, h, 12, palette[1]);
    let mut band = 0i32;
    while band < h {
        let dist = band.min(h - 1 - band);
        let inset = if dist < 10 { (10 - dist).min(10) } else { 0 };
        let bw = (w - inset * 2).max(1);
        let bh = 3.min(h - band);
        if bw > 0 && bh > 0 {
            c.fill_rect(x + inset, y + band, bw, bh, wallpaper_at(palette, band, h));
        }
        band += 3;
    }
    c.round_outline(x, y, w, h, 12, 1, 0x3A4C6A);
}

fn paint_gear(c: &mut Canvas, cx: i32, cy: i32, r: i32, color: u32, hole: u32) {
    let dirs = [
        (0, -10),
        (7, -7),
        (10, 0),
        (7, 7),
        (0, 10),
        (-7, 7),
        (-10, 0),
        (-7, -7),
    ];
    for (dx, dy) in dirs {
        let x0 = cx + dx * r * 55 / 1000;
        let y0 = cy + dy * r * 55 / 1000;
        let x1 = cx + dx * r / 10;
        let y1 = cy + dy * r / 10;
        c.thick_line(x0, y0, x1, y1, 3, color);
    }
    c.circle(cx, cy, r * 72 / 100, 3, color);
    c.disc(cx, cy, r * 28 / 100, hole);
}

fn draw_card(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, title: &str) {
    c.round_rect(x, y, w, h, 14, C_CARD);
    c.round_outline(x, y, w, h, 14, 1, C_CARD_BORDER);
    c.text(x + 18, y + 14, title, 2, C_MUTED, None);
}

fn draw_kv(c: &mut Canvas, x: i32, y: i32, label: &str, value: &str, value_color: u32, value_max: usize) {
    c.text(x, y, label, 1, C_MUTED, None);
    draw_ellipsis(c, x, y + 11, value, value_max, 2, value_color);
}

fn render_sidebar(c: &mut Canvas, state: &SettingsState) {
    c.fill_rect(0, 0, SIDEBAR_W, APP_H, C_SIDEBAR);
    c.fill_rect(SIDEBAR_W, 0, 1, APP_H, C_DIVIDER);

    // Brand tile + title.
    c.round_rect(20, 22, 38, 38, 12, C_ACCENT);
    paint_gear(c, 39, 41, 13, 0xFFFFFF, C_ACCENT);
    c.text(66, 22, "Settings", 3, C_TEXT, None);
    c.text(66, 50, "RustOS control center", 1, C_MUTED, None);

    // Current user pill.
    c.round_rect(18, 78, 216, 36, 11, C_SIDE_PILL);
    c.round_outline(18, 78, 216, 36, 11, 1, C_CARD_BORDER);
    c.disc(34, 96, 4, C_GREEN);
    let user = crate::users::current_name();
    let ub = TextBuf::from_str(&format!("{}@rustos", user));
    c.text(48, 88, &draw_ellipsis_str(ub.as_str(), 13), 2, C_TEXT, None);

    // Navigation items.
    for i in 0..NAV_COUNT {
        let (rx, ry, rw, rh) = nav_rect(i);
        let active = state.tab == i;
        if active {
            c.round_rect(rx, ry, rw, rh, 11, C_SIDE_ACTIVE);
            c.round_outline(rx, ry, rw, rh, 11, 1, C_ACCENT);
            c.round_rect(rx, ry + 10, 3, rh - 20, 1, C_ACCENT);
        }
        let icon_color = if active { C_ACCENT } else { C_MUTED };
        let ix = rx + 18;
        let iy = ry + rh / 2;
        match i {
            0 => {
                // Appearance: tiny wallpaper swatch.
                c.round_rect(ix, iy - 8, 16, 16, 4, if active { 0x4C8BE8 } else { 0x2A3854 });
                c.round_rect(ix + 2, iy - 6, 12, 6, 2, if active { 0x9AD0FF } else { 0x6F86A8 });
            }
            1 => {
                // Display: monitor outline + stand.
                c.round_rect(ix, iy - 8, 18, 12, 3, icon_color);
                c.fill_rect(ix + 3, iy - 5, 12, 6, if active { C_SIDE_ACTIVE } else { C_SIDEBAR });
                c.fill_rect(ix + 7, iy + 4, 4, 4, icon_color);
                c.fill_rect(ix + 4, iy + 8, 10, 2, icon_color);
            }
            2 => {
                // Shell: terminal prompt.
                c.round_rect(ix, iy - 8, 18, 16, 3, icon_color);
                c.fill_rect(ix + 3, iy - 5, 12, 10, if active { C_SIDE_ACTIVE } else { C_SIDEBAR });
                c.fill_rect(ix + 5, iy - 3, 2, 2, icon_color);
                c.fill_rect(ix + 7, iy - 1, 2, 2, icon_color);
                c.fill_rect(ix + 5, iy + 1, 2, 2, icon_color);
                c.fill_rect(ix + 10, iy + 2, 4, 2, icon_color);
            }
            _ => {
                // About: info ring.
                c.circle(ix + 9, iy, 9, 2, icon_color);
                c.disc(ix + 9, iy - 4, 2, icon_color);
                c.fill_rect(ix + 8, iy - 1, 2, 7, icon_color);
            }
        }
        c.text(rx + 46, ry + 13, NAV_LABELS[i], 2, if active { 0xFFFFFF } else { 0xD5E0F0 }, None);
    }

    // Footer.
    c.fill_rect(18, 438, 216, 1, C_DIVIDER);
    c.text(20, 452, "Saved in /config", 1, C_MUTED, None);
    let cfg = format!("/config/{}", user);
    draw_ellipsis(c, 20, 466, &cfg, 27, 1, 0x9FB2CC);
}

fn draw_ellipsis_str<'a>(s: &'a str, max_chars: usize) -> &'a str {
    if s.len() <= max_chars {
        s
    } else {
        &s[..max_chars.saturating_sub(3).min(s.len())]
    }
}

fn render_header(c: &mut Canvas, state: &SettingsState) {
    let tab = state.tab.min(NAV_COUNT - 1);
    c.text(CONTENT_X, 24, TAB_TITLES[tab], 3, C_TEXT, None);
    c.text(CONTENT_X, 54, TAB_SUBTITLES[tab], 2, C_MUTED, None);
    c.fill_rect(CONTENT_X, 86, CONTENT_W, 1, C_DIVIDER);
}

fn render_appearance(c: &mut Canvas) {
    c.text(CONTENT_X, 112, "WALLPAPER", 2, C_MUTED, None);
    c.text(CONTENT_RIGHT - 17 * 8, 112, "Click to apply", 1, C_MUTED, None);
    let selected = crate::config::wallpaper();
    for i in 0..crate::config::WALLPAPER_NAMES.len() {
        let (x, y, w, _h) = wall_card(i);
        let (bx, by, bw, bh) = wall_card(i);
        let active = selected == i;
        c.round_rect(bx - 2, by - 2, bw + 4, bh + 4, 15, if active { C_SELECT } else { C_APP_BG });
        c.round_rect(bx, by, bw, bh, 14, C_CARD);
        c.round_outline(
            bx,
            by,
            bw,
            bh,
            14,
            if active { 2 } else { 1 },
            if active { C_ACCENT } else { C_CARD_BORDER },
        );
        paint_wallpaper_preview(
            c,
            x + 10,
            y + 10,
            w - 20,
            118,
            &crate::config::WALLPAPER_PALETTES[i],
        );
        c.text(x + 16, y + 146, crate::config::WALLPAPER_NAMES[i], 2, if active { 0xFFFFFF } else { C_TEXT }, None);
        if active {
            c.disc(x + w - 24, y + 24, 6, 0x0E1524);
            c.disc(x + w - 24, y + 24, 4, C_ACCENT);
        }
    }
    c.round_rect(CONTENT_X, 376, CONTENT_W, 60, 12, C_INPUT);
    c.round_outline(CONTENT_X, 376, CONTENT_W, 60, 12, 1, C_CARD_BORDER);
    c.text(CONTENT_X + 18, 390, "Wallpaper applies immediately", 2, C_TEXT, None);
    c.text(
        CONTENT_X + 18,
        412,
        "Saved with your account in /config/<user>/wallpaper",
        1,
        C_MUTED,
        None,
    );
}

fn render_display(c: &mut Canvas, state: &SettingsState) {
    let (cw, ch) = crate::fb::screen_size();
    let modes = crate::display::available_modes();
    let pages = ((modes.len() + MODE_PAGE - 1) / MODE_PAGE).max(1);
    let page = state.res_page.min(pages - 1);

    c.text(CONTENT_X, 108, "RESOLUTION", 2, C_MUTED, None);
    let current = format!("{}x{}  ({})", cw, ch, crate::display::backend_name());
    let cw_px = current.len() as i32 * 8;
    c.text((CONTENT_RIGHT - cw_px).max(CONTENT_X + 120), 108, &current, 1, 0xAFC2D5, None);

    for slot in 0..MODE_PAGE {
        let idx = page * MODE_PAGE + slot;
        let (rx, ry, rw, rh) = mode_rect(slot);
        let Some(&(mw, mh)) = modes.get(idx) else { continue; };
        let selected = mw as usize == cw && mh as usize == ch;
        let label = format!("{}x{}", mw, mh);
        let (fill, border, txt) = if selected {
            (0x17365E, C_ACCENT, 0xFFFFFF)
        } else {
            (0x131F34, C_CARD_BORDER, C_TEXT)
        };
        c.round_rect(rx, ry, rw, rh, 10, fill);
        c.round_outline(rx, ry, rw, rh, 10, if selected { 2 } else { 1 }, border);
        let tw = label.len() as i32 * 16;
        c.text(rx + (rw - tw) / 2, ry + (rh - 16) / 2, &label, 2, txt, None);
    }

    let page_txt = format!("Page {} / {}", page + 1, pages);
    let pw = page_txt.len() as i32 * 16;
    let prev_enabled = page > 0;
    let next_enabled = page + 1 < pages;
    let is_auto_res = crate::config::load_res().is_none();
    draw_btn_at(c, PREV_RECT.0, PREV_RECT.1, PREV_RECT.2, PREV_RECT.3, "Prev", false, false, prev_enabled);
    {
        let (ax, ay, aw, ah) = AUTO_RES_RECT;
        let (fill, border, txt) = if is_auto_res {
            (0x17365E, C_ACCENT, 0xFFFFFF)
        } else {
            (0x131F34, C_CARD_BORDER, C_TEXT)
        };
        c.round_rect(ax, ay, aw, ah, 10, fill);
        c.round_outline(ax, ay, aw, ah, 10, if is_auto_res { 2 } else { 1 }, border);
        let tw = 4 * 16;
        c.text(ax + (aw - tw) / 2, ay + (ah - 16) / 2, "Auto", 2, txt, None);
    }
    draw_btn_at(c, NEXT_RECT.0, NEXT_RECT.1, NEXT_RECT.2, NEXT_RECT.3, "Next", false, false, next_enabled);
    let page_left = AUTO_RES_RECT.0 + AUTO_RES_RECT.2 + 12;
    let page_right = NEXT_RECT.0 - 12;
    c.text(page_left + (page_right - page_left - pw) / 2, PREV_RECT.1 + 7, &page_txt, 2, C_MUTED, None);

    c.fill_rect(CONTENT_X, 326, CONTENT_W, 1, C_DIVIDER);
    c.text(CONTENT_X, 344, "UI SCALE", 2, C_MUTED, None);
    let scale = crate::fb::scale_override();
    let (sw, sh) = crate::fb::screen_size();
    let eff = crate::fb::ui_scale_milli(sw, sh);
    let scale_txt = format!("{}% ({})", eff / 10, if scale.is_some() { "manual" } else { "auto" });
    let stw = scale_txt.len() as i32 * 8;
    c.text(CONTENT_RIGHT - stw, 344, &scale_txt, 1, 0xAFC2D5, None);

    for i in 0..SCALE_OPTIONS.len() {
        let (rx, ry, rw, rh) = scale_rect(i);
        let selected = scale == SCALE_OPTIONS[i];
        let (fill, border, txt) = if selected {
            (0x17365E, C_ACCENT, 0xFFFFFF)
        } else {
            (0x131F34, C_CARD_BORDER, C_TEXT)
        };
        c.round_rect(rx, ry, rw, rh, 10, fill);
        c.round_outline(rx, ry, rw, rh, 10, if selected { 2 } else { 1 }, border);
        let tw = SCALE_LABELS[i].len() as i32 * 16;
        c.text(rx + (rw - tw) / 2, ry + (rh - 16) / 2, SCALE_LABELS[i], 2, txt, None);
    }
    let diag = crate::display::diagnostics();
    let gpu_txt = if let Some(gpu) = diag.gpu {
        format!("{} {:04x}:{:04x}", gpu.vendor_name(), gpu.vendor_id, gpu.device_id)
    } else {
        String::from("unknown GPU")
    };
    let pref_txt = if let Some((aw, ah, src)) = crate::display::auto_mode() {
        format!("{}x{} ({})", aw, ah, src)
    } else {
        String::from("unknown")
    };
    let mon_txt = if let Some(edid) = diag.edid {
        if let Some(name) = edid.name_str() {
            String::from(name)
        } else if let Some(mfg) = edid.manufacturer_str() {
            format!("{} {:#06x}", mfg, edid.product_code)
        } else {
            String::from("EDID")
        }
    } else {
        String::from("no EDID")
    };
    let line1 = format!(
        "GPU: {} | Preferred: {} | Monitor: {}",
        gpu_txt, pref_txt, mon_txt
    );
    draw_ellipsis(c, CONTENT_X, 438, &line1, (CONTENT_W / 8) as usize, 1, 0xAFC2D5);
    c.text(
        CONTENT_X,
        456,
        "Saved in /config/<user> (resolution, scale).",
        1,
        C_MUTED,
        None,
    );
}

fn render_shell(c: &mut Canvas, state: &SettingsState) {
    let aliases = crate::shell::alias_list();
    c.text(CONTENT_X, 108, "ALIASES", 2, C_MUTED, None);
    let hint = format!("{} saved", aliases.len());
    let hw = hint.len() as i32 * 8;
    c.text(CONTENT_RIGHT - hw, 108, &hint, 1, 0xAFC2D5, None);

    // Alias input field.
    let (fx, fy, fw, fh) = ALIAS_FIELD;
    c.round_rect(fx, fy, fw, fh, 11, C_INPUT);
    c.round_outline(fx, fy, fw, fh, 11, if state.editing { 2 } else { 1 }, if state.editing { C_ACCENT } else { C_CARD_BORDER });
    let max_chars = ((fw - 24) / 16).max(1) as usize;
    let (shown, color) = if state.input_len == 0 {
        if state.editing { ("name=command", C_MUTED) } else { ("name=command  (e.g. ll=ls -l)", 0x6E819C) }
    } else {
        let start = state.input_len.saturating_sub(max_chars);
        let s = core::str::from_utf8(&state.input[start..state.input_len]).unwrap_or("");
        (s, if state.editing { 0xFFFFFF } else { 0xC9D6E8 })
    };
    c.text(fx + 12, fy + (fh - 16) / 2, shown, 2, color, None);
    if state.editing {
        let cursor_x = fx + 12 + shown.len().min(max_chars) as i32 * 16;
        c.fill_rect(cursor_x.min(fx + fw - 8), fy + 10, 2, fh - 20, C_ACCENT);
    }
    draw_btn_at(c, ALIAS_ADD.0, ALIAS_ADD.1, ALIAS_ADD.2, ALIAS_ADD.3, "Add", true, false, true);
    draw_btn_at(c, ALIAS_CLEAR.0, ALIAS_CLEAR.1, ALIAS_CLEAR.2, ALIAS_CLEAR.3, "Clear", false, true, !aliases.is_empty());

    if state.message_len > 0 {
        let col = if state.message_err { C_RED } else { C_OK };
        c.text(CONTENT_X, ALIAS_MSG_Y, &draw_ellipsis_str(state.message_str(), 45), 2, col, None);
    } else {
        c.text(
            CONTENT_X,
            ALIAS_MSG_Y,
            "Use name=command; args are kept. Enter adds.",
            2,
            C_MUTED,
            None,
        );
    }

    c.text(CONTENT_X, 226, "SAVED ALIASES", 2, C_MUTED, None);

    if aliases.is_empty() {
        let (rx, ry, rw, rh) = alias_row_rect(0);
        c.round_rect(rx, ry, rw, rh, 12, C_CARD);
        c.round_outline(rx, ry, rw, rh, 12, 1, C_CARD_BORDER);
        c.text(rx + 16, ry + 12, "No aliases yet. Add one above, or run in Terminal:", 1, C_MUTED, None);
        let cmd = TextBuf::from_str("alias ll='ls -l'");
        c.text(rx + 16, ry + 26, cmd.as_str(), 1, C_ACCENT, None);
        return;
    }

    for slot in 0..ALIAS_ROWS.min(aliases.len()) {
        let entry = &aliases[slot];
        let (rx, ry, rw, rh) = alias_row_rect(slot);
        c.round_rect(rx, ry, rw, rh, 11, C_CARD);
        c.round_outline(rx, ry, rw, rh, 11, 1, C_CARD_BORDER);
        draw_ellipsis(c, rx + 14, ry + 12, &entry.name, 10, 2, C_ACCENT);
        draw_ellipsis(c, rx + 14 + 12 * 16, ry + 12, &entry.value, 24, 2, C_TEXT);
        let (bx, by, bw, bh) = alias_remove_rect(slot);
        draw_btn_at(c, bx, by, bw, bh, "Remove", false, true, true);
    }

    if aliases.len() > ALIAS_ROWS {
        let more = format!("+{} more aliases — manage with 'alias' in Terminal", aliases.len() - ALIAS_ROWS);
        c.text(CONTENT_X, 486, &more, 1, C_MUTED, None);
    }
}

fn render_about(c: &mut Canvas) {
    let name = crate::users::current_name();
    let (cw, ch) = crate::fb::screen_size();
    let uid = crate::users::current_uid();
    let gid = crate::users::current_gid();
    let scale = crate::fb::scale_override();
    let eff = crate::fb::ui_scale_milli(cw, ch);
    let wp_idx = crate::config::wallpaper();

    draw_card(c, CONTENT_X, INFO_Y, INFO_LEFT_W, INFO_H, "ACCOUNT");
    draw_kv(c, CONTENT_X + 18, INFO_Y + 42, "User", &name, C_TEXT, 18);
    let ids = format!("{} / {}", uid, gid);
    draw_kv(c, CONTENT_X + 18, INFO_Y + 74, "UID / GID", &ids, C_TEXT, 18);
    let cfg = format!("/config/{}", name);
    draw_kv(c, CONTENT_X + 18, INFO_Y + 106, "Config directory", &cfg, 0xAFC2D5, 18);
    draw_kv(c, CONTENT_X + 18, INFO_Y + 138, "Shell", "RustOS built-in", C_TEXT, 18);

    draw_card(c, INFO_RIGHT_X, INFO_Y, INFO_RIGHT_W, INFO_H, "SESSION");
    let backend = crate::display::backend_name();
    draw_kv(c, INFO_RIGHT_X + 18, INFO_Y + 42, "Display", backend, C_TEXT, 21);
    let res = format!("{}x{}", cw, ch);
    draw_kv(c, INFO_RIGHT_X + 18, INFO_Y + 74, "Resolution", &res, C_TEXT, 21);
    let sc = format!("{}% ({})", eff / 10, if scale.is_some() { "manual" } else { "auto" });
    draw_kv(c, INFO_RIGHT_X + 18, INFO_Y + 106, "UI scale", &sc, C_TEXT, 21);
    draw_kv(c, INFO_RIGHT_X + 18, INFO_Y + 138, "Wallpaper", crate::config::WALLPAPER_NAMES[wp_idx], C_TEXT, 21);

    draw_card(c, CONTENT_X, ACTIONS_Y, CONTENT_W, ACTIONS_H, "QUICK ACTIONS");
    draw_btn_at(c, ACT_TERMINAL.0, ACT_TERMINAL.1, ACT_TERMINAL.2, ACT_TERMINAL.3, "Open Terminal", true, false, true);
    draw_btn_at(c, ACT_WALLPAPER.0, ACT_WALLPAPER.1, ACT_WALLPAPER.2, ACT_WALLPAPER.3, "Reset wallpaper", false, false, true);
    draw_btn_at(c, ACT_SCALE.0, ACT_SCALE.1, ACT_SCALE.2, ACT_SCALE.3, "Reset scale", false, false, true);
    draw_btn_at(c, ACT_REBOOT.0, ACT_REBOOT.1, ACT_REBOOT.2, ACT_REBOOT.3, "Reboot", false, true, true);
    draw_btn_at(c, ACT_SHUTDOWN.0, ACT_SHUTDOWN.1, ACT_SHUTDOWN.2, ACT_SHUTDOWN.3, "Shutdown", false, true, true);
    c.text(618, ACT_ROW2_Y + 11, "Ends the current session.", 2, C_MUTED, None);
}

pub fn settings_render(state: &SettingsState) {
    let mut c = Canvas::new(&mut APP_BUF.get()[..], APP_W, APP_H);
    c.clear(C_APP_BG);
    render_sidebar(&mut c, state);
    render_header(&mut c, state);
    match state.tab {
        0 => render_appearance(&mut c),
        1 => render_display(&mut c, state),
        2 => render_shell(&mut c, state),
        _ => render_about(&mut c),
    }
}

fn settings_press_inner(state: &mut SettingsState, lx: i32, ly: i32) -> SettingsAction {
    // Sidebar navigation.
    for i in 0..NAV_COUNT {
        if hit(nav_rect(i), lx, ly) {
            if state.tab != i {
                state.tab = i;
                state.editing = false;
                state.clear_message();
            }
            return SettingsAction::None;
        }
    }
    if lx < SIDEBAR_W {
        return SettingsAction::None;
    }
    match state.tab {
        0 => {
            for i in 0..crate::config::WALLPAPER_NAMES.len() {
                if hit(wall_card(i), lx, ly) {
                    if crate::config::save_wallpaper(i) {
                        return SettingsAction::Wallpaper;
                    }
                    state.set_message("Could not save wallpaper setting", true);
                    return SettingsAction::None;
                }
            }
            SettingsAction::None
        }
        1 => {
            let modes = crate::display::available_modes();
            let pages = ((modes.len() + MODE_PAGE - 1) / MODE_PAGE).max(1);
            if hit(PREV_RECT, lx, ly) {
                if state.res_page > 0 {
                    state.res_page = (state.res_page - 1).min(pages - 1);
                }
                return SettingsAction::None;
            }
            if hit(AUTO_RES_RECT, lx, ly) {
                crate::config::clear_res();
                if let Some((aw, ah, _)) = crate::display::auto_mode() {
                    let (cw, ch) = crate::fb::screen_size();
                    if (cw as u32, ch as u32) != (aw, ah) {
                        crate::display::request_auto();
                    }
                }
                return SettingsAction::Relayout;
            }
            if hit(NEXT_RECT, lx, ly) {
                if state.res_page + 1 < pages {
                    state.res_page += 1;
                }
                return SettingsAction::None;
            }
            let page = state.res_page.min(pages - 1);
            for slot in 0..MODE_PAGE {
                if hit(mode_rect(slot), lx, ly) {
                    let idx = page * MODE_PAGE + slot;
                    if let Some(&(mw, mh)) = modes.get(idx) {
                        let (cw, ch) = crate::fb::screen_size();
                        if mw as usize == cw && mh as usize == ch {
                            return SettingsAction::None;
                        }
                        if crate::display::check_mode(mw, mh).is_ok() {
                            crate::display::request(mw, mh);
                            return SettingsAction::Relayout;
                        }
                    }
                }
            }
            for i in 0..SCALE_OPTIONS.len() {
                if hit(scale_rect(i), lx, ly) {
                    let desired = SCALE_OPTIONS[i];
                    crate::fb::set_scale_override(desired);
                    crate::config::save_scale(desired);
                    crate::fb::request_relayout();
                    return SettingsAction::Relayout;
                }
            }
            SettingsAction::None
        }
        2 => {
            if hit(ALIAS_FIELD, lx, ly) {
                state.editing = true;
                state.clear_message();
                return SettingsAction::None;
            }
            if hit(ALIAS_ADD, lx, ly) {
                commit_alias(state);
                return SettingsAction::None;
            }
            if hit(ALIAS_CLEAR, lx, ly) {
                match crate::shell::alias_clear() {
                    Ok(()) => {
                        state.set_message("Cleared all aliases for this account", false);
                        state.input_len = 0;
                    }
                    Err(e) => state.set_message(e, true),
                }
                return SettingsAction::None;
            }
            let aliases = crate::shell::alias_list();
            for slot in 0..ALIAS_ROWS.min(aliases.len()) {
                if hit(alias_remove_rect(slot), lx, ly) {
                    let name = aliases[slot].name.clone();
                    match crate::shell::alias_remove(&name) {
                        Ok(()) => {
                            let mut msg = String::from("Removed alias ");
                            msg.push_str(&name);
                            state.set_message(&msg, false);
                        }
                        Err(e) => state.set_message(e, true),
                    }
                    return SettingsAction::None;
                }
            }
            SettingsAction::None
        }
        _ => {
            if hit(ACT_TERMINAL, lx, ly) {
                return SettingsAction::OpenTerminal;
            }
            if hit(ACT_WALLPAPER, lx, ly) {
                if crate::config::save_wallpaper(0) {
                    state.set_message("Wallpaper reset to Midnight", false);
                    return SettingsAction::Wallpaper;
                }
                state.set_message("Could not reset wallpaper", true);
                return SettingsAction::None;
            }
            if hit(ACT_SCALE, lx, ly) {
                crate::fb::set_scale_override(None);
                crate::config::save_scale(None);
                crate::fb::request_relayout();
                return SettingsAction::Relayout;
            }
            if hit(ACT_REBOOT, lx, ly) {
                return SettingsAction::Run("reboot");
            }
            if hit(ACT_SHUTDOWN, lx, ly) {
                return SettingsAction::Run("shutdown");
            }
            SettingsAction::None
        }
    }
}

/// Handle a mouse press in native 1080x500 app coordinates.
pub fn settings_press(state: &mut SettingsState, lx: i32, ly: i32) -> SettingsAction {
    settings_press_inner(state, lx, ly)
}

/// Handle a key press while the Settings app is visible.
pub fn settings_key(state: &mut SettingsState, key: u8) -> SettingsAction {
    if state.tab != 2 {
        return SettingsAction::None;
    }
    match key {
        0x1B => {
            state.editing = false;
            state.clear_message();
        }
        b'\r' | b'\n' => {
            state.editing = true;
            commit_alias(state);
        }
        8 | 0x7F => {
            state.editing = true;
            if state.input_len > 0 {
                state.input_len -= 1;
            }
            state.clear_message();
        }
        0x15 => {
            state.editing = true;
            state.input_len = 0;
            state.clear_message();
        }
        b'\t' => {
            state.editing = true;
        }
        b if (0x20..0x7F).contains(&b) => {
            state.editing = true;
            if state.input_len < INPUT_MAX {
                state.input[state.input_len] = b;
                state.input_len += 1;
            }
            state.clear_message();
        }
        _ => {}
    }
    SettingsAction::None
}
