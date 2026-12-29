//! Built-in GUI applications: Paint, Clock, System Monitor and Snake.
//!
//! Each app composes a complete 1080x500 frame in the shared off-screen
//! `APP_BUF` (pixels already encoded for the active GOP format) and the GUI
//! presents it with `fb::Frame::blit`. Paint also keeps its own persistent
//! canvas buffer and can blit only the damaged rectangle while drawing.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::Ordering;

use crate::canvas::Canvas;
use crate::fb::Frame;
use crate::interrupts::{KB_IRQS, TICKS, TIMER_HZ};
use crate::keyboard::{KEY_DOWN, KEY_LEFT, KEY_RIGHT, KEY_UP};
use crate::mouse;
use crate::shell;

pub const APP_W: i32 = 1080;
pub const APP_H: i32 = 500;

const PAINT_W: i32 = 760;
const PAINT_H: i32 = 420;

const C_APP_BG: u32 = 0x0E1524;
const C_CARD: u32 = 0x131C2E;
const C_CARD_BORDER: u32 = 0x2A3854;
const C_TEXT: u32 = 0xF1F5FB;
const C_MUTED: u32 = 0x8B9BB4;
const C_ACCENT: u32 = 0x4DA8FF;
const C_GREEN: u32 = 0x34D399;
const C_RED: u32 = 0xF87171;
const C_BAR_BG: u32 = 0x1E2A44;
const C_INPUT: u32 = 0x0A1120;
const C_SELECT: u32 = 0x1B3350;
const C_DIVIDER: u32 = 0x1F2B44;

struct StaticBuf<const N: usize>(UnsafeCell<[u32; N]>);

unsafe impl<const N: usize> Sync for StaticBuf<N> {}

impl<const N: usize> StaticBuf<N> {
    const fn new() -> Self {
        StaticBuf(UnsafeCell::new([0; N]))
    }

    fn get(&self) -> &mut [u32; N] {
        unsafe { &mut *self.0.get() }
    }
}

static APP_BUF: StaticBuf<{ (APP_W as usize) * (APP_H as usize) }> = StaticBuf::new();
static PAINT_BUF: StaticBuf<{ (PAINT_W as usize) * (PAINT_H as usize) }> = StaticBuf::new();

/// Initialise persistent app state (called once from `gui::init`).
pub fn init() {
    let buf = PAINT_BUF.get();
    let mut c = Canvas::new(&mut buf[..], PAINT_W, PAINT_H);
    c.clear(CANVAS_BG);
}

/// Re-encode the persistent Paint canvas after the framebuffer pixel format
/// (RGBX/BGRX) changed, preserving the exact RGB colours the user painted.
pub fn reformat_paint(old_is_rgb: bool, new_is_rgb: bool) {
    if old_is_rgb == new_is_rgb {
        return;
    }
    let buf = PAINT_BUF.get();
    for px in buf.iter_mut() {
        let rgb = crate::fb::decode_rgb_with(*px, old_is_rgb);
        *px = crate::fb::encode_rgb_with(rgb, new_is_rgb);
    }
}

/// Blit the whole app frame into destination rect `(x, y, dw, dh)`,
/// scaling the fixed 1080x500 app canvas when the window viewport is smaller.
pub fn present_fit(f: &mut Frame, x: i32, y: i32, dw: i32, dh: i32) {
    let buf = APP_BUF.get();
    let n = (APP_W as usize) * (APP_H as usize);
    f.blit_scaled(
        x,
        y,
        dw,
        dh,
        &buf[..n],
        APP_W as usize,
        0,
        0,
        APP_W as usize,
        APP_H as usize,
    );
}

/// Update a sub-rectangle (in native app coordinates) of the app view.  When
/// the app is scaled down or up, only the corresponding destination rectangle
/// is resampled and blitted so Paint drags stay responsive at high resolutions.
pub fn present_rect_fit(
    f: &mut Frame,
    x: i32,
    y: i32,
    dw: i32,
    dh: i32,
    rx: i32,
    ry: i32,
    rw: i32,
    rh: i32,
) {
    if dw == APP_W && dh == APP_H {
        present_rect(f, x, y, rx, ry, rw, rh);
    } else {
        let buf = APP_BUF.get();
        let n = (APP_W as usize) * (APP_H as usize);
        f.blit_scaled_rect(
            x,
            y,
            dw,
            dh,
            &buf[..n],
            APP_W as usize,
            0,
            0,
            APP_W as usize,
            APP_H as usize,
            rx,
            ry,
            rw,
            rh,
        );
    }
}

/// Blit a sub-rectangle (in app-local coordinates) of the app frame.
pub fn present_rect(f: &mut Frame, x: i32, y: i32, rx: i32, ry: i32, rw: i32, rh: i32) {
    let x0 = rx.max(0);
    let y0 = ry.max(0);
    let x1 = (rx + rw).min(APP_W);
    let y1 = (ry + rh).min(APP_H);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let buf = APP_BUF.get();
    let n = (APP_W as usize) * (APP_H as usize);
    f.blit(
        x + x0,
        y + y0,
        &buf[..n],
        APP_W as usize,
        x0 as usize,
        y0 as usize,
        (x1 - x0) as usize,
        (y1 - y0) as usize,
    );
}

struct TextBuf {
    buf: [u8; 96],
    len: usize,
}

impl TextBuf {
    fn new() -> Self {
        TextBuf { buf: [0; 96], len: 0 }
    }

    fn from_str(s: &str) -> Self {
        let mut b = TextBuf::new();
        let bytes = s.as_bytes();
        let n = b.buf.len().min(bytes.len());
        b.buf[..n].copy_from_slice(&bytes[..n]);
        b.len = n;
        b
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl core::fmt::Write for TextBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let n = (self.buf.len() - self.len).min(bytes.len());
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

// ===========================================================================
// Paint
// ===========================================================================

const CANVAS_X: i32 = 24;
const CANVAS_Y: i32 = 52;
const CANVAS_BG: u32 = 0xF2F4F8;
const PANEL_X: i32 = 812;
const SWATCH_X: i32 = 824;
const SWATCH_Y: i32 = 92;
const SWATCH: i32 = 46;
const SWATCH_GAP: i32 = 12;
const BRUSH_RADII: [i32; 3] = [3, 6, 10];
const BRUSH_X: i32 = 822;
const BRUSH_Y: i32 = 292;
const BRUSH_W: i32 = 68;
const BRUSH_H: i32 = 40;
const SAVE_X: i32 = 824;
const SAVE_Y: i32 = 344;
const SAVE_W: i32 = 220;
const SAVE_H: i32 = 42;
const CLEAR_X: i32 = 824;
const CLEAR_Y: i32 = 394;
const CLEAR_W: i32 = 220;
const CLEAR_H: i32 = 42;
pub const PAINT_SAVE_NAME: &str = "DRAW.BMP";

// Save dialog geometry inside the 1080x500 app canvas.
const DLG_W: i32 = 760;
const DLG_H: i32 = 456;
const DLG_X: i32 = (APP_W - DLG_W) / 2;
const DLG_Y: i32 = (APP_H - DLG_H) / 2;
const DLG_LIST_ROWS: usize = 8;
const DLG_ROW_H: i32 = 22;
const DLG_MSG_MAX: usize = 96;

const DLG_MODE_SAVE: u8 = 0;
const DLG_MODE_NEWFOLDER: u8 = 1;

/// Modal "Save BMP" dialog state: folder browser, file-name field and
/// "new folder" prompt. Entries are refreshed from RSFS on navigation.
struct SaveDialog {
    folder_id: u32,
    mode: u8,
    filename: [u8; 32],
    filename_len: usize,
    new_name: [u8; 32],
    new_len: usize,
    entries: Vec<crate::rsfs::FileInfo>,
    page: usize,
    /// Keyboard-highlighted entry (index into `entries`).
    sel: Option<usize>,
    message: [u8; DLG_MSG_MAX],
    message_len: usize,
    message_err: bool,
}

fn name_char_ok(c: u8) -> bool {
    (0x21..=0x7E).contains(&c) && c != b'/' && c != b'\\'
}

fn entry_cmp(a: &crate::rsfs::FileInfo, b: &crate::rsfs::FileInfo) -> core::cmp::Ordering {
    use core::cmp::Ordering as O;
    if a.is_dir != b.is_dir {
        return if a.is_dir { O::Less } else { O::Greater };
    }
    let an = &a.name[..a.name_len];
    let bn = &b.name[..b.name_len];
    let n = an.len().min(bn.len());
    for i in 0..n {
        let ca = an[i].to_ascii_lowercase();
        let cb = bn[i].to_ascii_lowercase();
        if ca != cb {
            return ca.cmp(&cb);
        }
    }
    an.len().cmp(&bn.len())
}

fn sort_entries(v: &mut Vec<crate::rsfs::FileInfo>) {
    let mut i = 1usize;
    while i < v.len() {
        let key = v[i];
        let mut j = i;
        while j > 0 && entry_cmp(&v[j - 1], &key) == core::cmp::Ordering::Greater {
            v[j] = v[j - 1];
            j -= 1;
        }
        v[j] = key;
        i += 1;
    }
}

impl SaveDialog {
    fn new(folder_id: u32, initial_name: &[u8]) -> Self {
        let mut filename = [0u8; 32];
        let n = initial_name.len().min(32);
        filename[..n].copy_from_slice(&initial_name[..n]);
        SaveDialog {
            folder_id,
            mode: DLG_MODE_SAVE,
            filename,
            filename_len: n,
            new_name: [0; 32],
            new_len: 0,
            entries: Vec::new(),
            page: 0,
            sel: None,
            message: [0; DLG_MSG_MAX],
            message_len: 0,
            message_err: false,
        }
    }

    fn set_message(&mut self, msg: &str, err: bool) {
        let bytes = msg.as_bytes();
        let n = bytes.len().min(DLG_MSG_MAX);
        self.message[..n].copy_from_slice(&bytes[..n]);
        self.message_len = n;
        self.message_err = err;
    }

    fn clear_message(&mut self) {
        self.message_len = 0;
        self.message_err = false;
    }

    fn message_str(&self) -> &str {
        core::str::from_utf8(&self.message[..self.message_len]).unwrap_or("")
    }

    fn per_page(&self) -> usize {
        if self.folder_id != 0 {
            DLG_LIST_ROWS - 1
        } else {
            DLG_LIST_ROWS
        }
    }

    fn page_count(&self) -> usize {
        let per = self.per_page().max(1);
        let n = self.entries.len();
        if n == 0 {
            1
        } else {
            (n + per - 1) / per
        }
    }

    fn refresh(&mut self) {
        let id = self.folder_id;
        self.entries.clear();
        let res = {
            let entries = &mut self.entries;
            crate::rsfs::list_dir_id(id, |e| entries.push(*e))
        };
        if res.is_err() && id != 0 {
            self.folder_id = 0;
            self.entries.clear();
            let entries = &mut self.entries;
            let _ = crate::rsfs::list_dir_id(0, |e| entries.push(*e));
        }
        sort_entries(&mut self.entries);
        let pages = self.page_count();
        if self.page >= pages {
            self.page = pages.saturating_sub(1);
        }
        if let Some(i) = self.sel {
            if i >= self.entries.len() {
                self.sel = None;
            }
        }
    }

    fn go_parent(&mut self) {
        if self.folder_id == 0 {
            return;
        }
        match crate::rsfs::parent_dir(self.folder_id) {
            Ok(p) => {
                self.folder_id = p;
                self.page = 0;
                self.sel = None;
                self.refresh();
                self.clear_message();
            }
            Err(e) => self.set_message(e.message(), true),
        }
    }

    fn open_folder(&mut self, id: u32) {
        self.folder_id = id;
        self.page = 0;
        self.sel = None;
        self.refresh();
        self.clear_message();
    }

    fn move_selection(&mut self, delta: i32) -> bool {
        let len = self.entries.len();
        if len == 0 {
            return false;
        }
        let per = self.per_page().max(1);
        if let Some(mut i) = self.sel {
            if i >= len {
                i = len.saturating_sub(1);
            }
            if delta < 0 {
                if i == 0 {
                    self.sel = Some(0);
                    return false;
                }
                i -= 1;
            } else {
                if i + 1 >= len {
                    self.sel = Some(len - 1);
                    return false;
                }
                i += 1;
            }
            self.sel = Some(i);
            self.page = i / per;
        } else {
            let start = (self.page * per).min(len - 1);
            let end = ((self.page + 1) * per).min(len);
            if delta < 0 {
                self.sel = Some(end.saturating_sub(1));
            } else {
                self.sel = Some(start);
            }
        }
        self.clear_message();
        true
    }

    fn activate_selection(&mut self) -> bool {
        let Some(idx) = self.sel else {
            return false;
        };
        let Some(e) = self.entries.get(idx).copied() else {
            return false;
        };
        if e.is_dir {
            self.open_folder(e.id);
            return true;
        }
        let n = e.name_len.min(32);
        self.filename[..n].copy_from_slice(&e.name[..n]);
        self.filename_len = n;
        self.sel = None;
        self.clear_message();
        true
    }

    fn create_folder(&mut self) {
        if self.new_len == 0 {
            self.set_message("enter a folder name", true);
            return;
        }
        let mut nb = [0u8; 32];
        let n = self.new_len;
        nb[..n].copy_from_slice(&self.new_name[..n]);
        let name = match core::str::from_utf8(&nb[..n]) {
            Ok(s) => s,
            Err(_) => {
                self.set_message("invalid folder name", true);
                return;
            }
        };
        match crate::rsfs::mkdir_in(self.folder_id, name) {
            Ok(new_id) => {
                self.folder_id = new_id;
                self.mode = DLG_MODE_SAVE;
                self.new_len = 0;
                self.page = 0;
                self.sel = None;
                self.refresh();
                self.set_message("Folder created", false);
            }
            Err(e) => self.set_message(e.message(), true),
        }
    }

    fn push_char(&mut self, c: u8) {
        self.sel = None;
        if self.mode == DLG_MODE_SAVE {
            if self.filename_len < 32 {
                self.filename[self.filename_len] = c;
                self.filename_len += 1;
                self.clear_message();
            } else {
                self.set_message("name too long (max 32)", true);
            }
        } else if self.new_len < 32 {
            self.new_name[self.new_len] = c;
            self.new_len += 1;
            self.clear_message();
        } else {
            self.set_message("name too long (max 32)", true);
        }
    }

    fn backspace(&mut self) {
        if self.mode == DLG_MODE_SAVE {
            if self.filename_len > 0 {
                self.filename_len -= 1;
                self.clear_message();
            }
        } else if self.new_len > 0 {
            self.new_len -= 1;
            self.clear_message();
        }
    }

    fn clear_input(&mut self) {
        if self.mode == DLG_MODE_SAVE {
            self.filename_len = 0;
        } else {
            self.new_len = 0;
        }
        self.clear_message();
    }
}

/// Validate the dialog file name; adds `.BMP` when no extension was typed.
fn dialog_effective_name(d: &SaveDialog) -> Result<([u8; 32], usize), &'static str> {
    if d.filename_len == 0 {
        return Err("enter a file name");
    }
    let mut out = [0u8; 32];
    let len = d.filename_len;
    out[..len].copy_from_slice(&d.filename[..len]);
    let has_dot = d.filename[..len].contains(&b'.');
    let final_len = if has_dot {
        len
    } else {
        if len + 4 > 32 {
            return Err("name too long for .BMP");
        }
        out[len..len + 4].copy_from_slice(b".BMP");
        len + 4
    };
    let s = core::str::from_utf8(&out[..final_len]).map_err(|_| "invalid name")?;
    match crate::rsfs::validate_name(s) {
        Ok(()) => Ok((out, final_len)),
        Err(e) => Err(e.message()),
    }
}

fn dlg_rect_hit(rx: i32, ry: i32, x: i32, y: i32, w: i32, h: i32) -> bool {
    rx >= x && rx < x + w && ry >= y && ry < y + h
}

fn draw_ellipsis(
    c: &mut Canvas,
    x: i32,
    y: i32,
    s: &str,
    max_chars: usize,
    scale: i32,
    color: u32,
) {
    if s.len() <= max_chars {
        c.text(x, y, s, scale, color, None);
        return;
    }
    if max_chars <= 3 {
        c.text(x, y, &s[..max_chars], scale, color, None);
        return;
    }
    let keep = max_chars - 3;
    c.text(x, y, &s[..keep], scale, color, None);
    c.text(
        x + keep as i32 * 8 * scale,
        y,
        "...",
        scale,
        color,
        None,
    );
}

fn draw_btn_at(
    c: &mut Canvas,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    label: &str,
    primary: bool,
    danger: bool,
    enabled: bool,
) {
    let (fill, border, text) = if !enabled {
        (0x111A2B, 0x1E2B44, 0x55657E)
    } else if danger {
        (0x3A1B24, 0xC9505A, 0xFFE1E6)
    } else if primary {
        (0x14325A, C_ACCENT, 0xEAF5FF)
    } else {
        (0x17223A, 0x2B3C5C, C_TEXT)
    };
    let r = (h / 3).clamp(5, 11).min(w / 2);
    c.round_rect(x, y, w, h, r, fill);
    c.round_outline(x, y, w, h, r, 1, border);
    let tw = label.len() as i32 * 16;
    c.text(x + (w - tw) / 2, y + (h - 16) / 2, label, 2, text, None);
}

fn draw_dlg_button(
    c: &mut Canvas,
    rx: i32,
    ry: i32,
    rw: i32,
    rh: i32,
    label: &str,
    primary: bool,
    enabled: bool,
) {
    draw_btn_at(c, DLG_X + rx, DLG_Y + ry, rw, rh, label, primary, false, enabled);
}

fn paint_dialog(c: &mut Canvas, d: &SaveDialog) {
    let dx = DLG_X;
    let dy = DLG_Y;
    // Shadow, card and frame.
    c.round_rect(dx + 6, dy + 10, DLG_W, DLG_H, 18, 0x02040A);
    c.round_rect(dx, dy, DLG_W, DLG_H, 16, C_CARD);
    c.round_outline(dx, dy, DLG_W, DLG_H, 16, 2, C_CARD_BORDER);

    let title = if d.mode == DLG_MODE_SAVE {
        "Save BMP to RSFS"
    } else {
        "New folder"
    };
    c.round_rect(dx + 20, dy + 20, 8, 8, 4, C_ACCENT);
    c.text(dx + 36, dy + 14, title, 2, C_TEXT, None);
    if d.mode == DLG_MODE_SAVE {
        c.text(dx + 470, dy + 18, "Up/Down select", 2, C_MUTED, None);
    }
    // Close [X] in the header.
    let (cx, cy, cw, ch) = (DLG_W - 52, 8, 36, 28);
    c.round_rect(dx + cx, dy + cy, cw, ch, 9, 0x1B2538);
    c.round_outline(dx + cx, dy + cy, cw, ch, 9, 1, 0x2C3A54);
    c.text(dx + cx + 10, dy + cy + 6, "X", 2, C_TEXT, None);
    c.fill_rect(dx + 20, dy + 46, DLG_W - 40, 1, C_DIVIDER);

    // Current folder path.
    c.text(dx + 20, dy + 51, "Folder:", 2, C_MUTED, None);
    let path = crate::rsfs::dir_path(d.folder_id)
        .unwrap_or_else(|_| String::from("/"));
    draw_ellipsis(c, dx + 148, dy + 51, &path, 36, 2, C_ACCENT);

    // Navigation buttons.
    let nav_enabled = d.mode == DLG_MODE_SAVE;
    draw_dlg_button(
        c,
        20,
        78,
        72,
        34,
        "Up",
        false,
        nav_enabled && d.folder_id != 0,
    );
    draw_dlg_button(
        c,
        100,
        78,
        84,
        34,
        "Root",
        false,
        nav_enabled && d.folder_id != 0,
    );
    draw_dlg_button(c, 192, 78, 176, 34, "New Folder", false, nav_enabled);

    // Folder contents list.
    c.round_rect(dx + 16, dy + 120, 728, 180, 10, C_INPUT);
    c.round_outline(dx + 16, dy + 120, 728, 180, 10, 1, C_CARD_BORDER);
    let mut row = 0usize;
    if d.folder_id != 0 {
        c.text(dx + 30, dy + 125, "[DIR]  ..", 2, C_ACCENT, None);
        row = 1;
    }
    let per = d.per_page();
    let start = d.page * per;
    for (i, e) in d.entries.iter().skip(start).take(DLG_LIST_ROWS - row).enumerate() {
        let r = row + i;
        let idx = start + i;
        let row_y = dy + 121 + r as i32 * DLG_ROW_H;
        let y = dy + 122 + r as i32 * DLG_ROW_H + 3;
        let selected = d.sel == Some(idx);
        if selected {
            c.round_rect(dx + 20, row_y + 1, 720, DLG_ROW_H - 2, 6, C_SELECT);
            c.round_rect(dx + 20, row_y + 1, 4, DLG_ROW_H - 2, 2, C_ACCENT);
        }
        let mut tb = TextBuf::new();
        if e.is_dir {
            let _ = core::fmt::write(&mut tb, format_args!("[DIR]  {}/", e.name_str()));
            let col = if selected { 0xFFFFFF } else { C_ACCENT };
            c.text(dx + 30, y, tb.as_str(), 2, col, None);
        } else {
            let _ = core::fmt::write(&mut tb, format_args!("[FILE] {}", e.name_str()));
            c.text(dx + 30, y, tb.as_str(), 2, C_TEXT, None);
        }
    }
    if d.entries.is_empty() && d.folder_id == 0 {
        c.text(dx + 30, dy + 125, "(empty folder)", 2, C_MUTED, None);
    }

    // Paging + message line.
    let pages = d.page_count();
    draw_dlg_button(c, 20, 304, 76, 26, "Prev", false, d.page > 0);
    draw_dlg_button(c, 240, 304, 76, 26, "Next", false, d.page + 1 < pages);
    let mut pb = TextBuf::new();
    let _ = core::fmt::write(&mut pb, format_args!("Page {}/{}", d.page + 1, pages));
    c.text(dx + 104, dy + 310, pb.as_str(), 2, C_MUTED, None);
    if d.message_len > 0 {
        let color = if d.message_err { C_RED } else { C_GREEN };
        draw_ellipsis(c, dx + 332, dy + 310, d.message_str(), 25, 2, color);
    }

    // File / folder name input.
    let label = if d.mode == DLG_MODE_SAVE {
        "File name:"
    } else {
        "Folder name:"
    };
    c.text(dx + 20, dy + 351, label, 2, C_TEXT, None);
    c.round_rect(dx + 220, dy + 342, 380, 34, 10, C_INPUT);
    c.round_outline(dx + 220, dy + 342, 380, 34, 10, 2, C_ACCENT);
    let (buf, len) = if d.mode == DLG_MODE_SAVE {
        (&d.filename[..], d.filename_len)
    } else {
        (&d.new_name[..], d.new_len)
    };
    let max_vis = 22usize;
    let start_ch = len.saturating_sub(max_vis);
    let shown = core::str::from_utf8(&buf[start_ch..len]).unwrap_or("");
    c.text(dx + 230, dy + 351, shown, 2, C_TEXT, None);
    let cursor_x = dx + 230 + shown.len() as i32 * 16;
    c.fill_rect(cursor_x, dy + 348, 2, 20, C_ACCENT);

    // Bottom hint and action buttons.
    let hint = if d.mode == DLG_MODE_SAVE {
        "Enter = Save   Esc = Cancel"
    } else {
        "Enter = Create   Esc = Back"
    };
    c.text(dx + 20, dy + 414, hint, 2, C_MUTED, None);
    draw_dlg_button(c, 500, 404, 104, 36, "Cancel", false, true);
    if d.mode == DLG_MODE_SAVE {
        draw_dlg_button(c, 620, 404, 120, 36, "Save", true, true);
    } else {
        draw_dlg_button(c, 620, 404, 120, 36, "Create", true, true);
    }
}



const PALETTE: [u32; 12] = [
    0x1A1A1A, 0xFFFFFF, 0xE5484D, 0xF76B15,
    0xF5C518, 0x30A46C, 0x12A594, 0x0EA5E9,
    0x3B82F6, 0x8B5CF6, 0xD6409F, 0x6B7280,
];

pub struct PaintState {
    color: usize,
    brush: i32,
    last: Option<(i32, i32)>,
    /// 0 = no save yet, 1 = saved, 2 = error, 3 = saving.
    save_status: u8,
    save_kib: u32,
    last_name: [u8; 32],
    last_name_len: usize,
    last_folder: Option<u32>,
    dialog: Option<SaveDialog>,
}

impl PaintState {
    pub fn new() -> Self {
        let mut last_name = [0u8; 32];
        let n = PAINT_SAVE_NAME.len();
        last_name[..n].copy_from_slice(PAINT_SAVE_NAME.as_bytes());
        PaintState {
            color: 8,
            brush: BRUSH_RADII[0],
            last: None,
            save_status: 0,
            save_kib: 0,
            last_name,
            last_name_len: n,
            last_folder: None,
            dialog: None,
        }
    }

    fn last_name_str(&self) -> &str {
        core::str::from_utf8(&self.last_name[..self.last_name_len])
            .unwrap_or(PAINT_SAVE_NAME)
    }

    fn open_save_dialog(&mut self) {
        let cwd = crate::rsfs::cwd_id();
        let cwd_ok = cwd.is_ok();
        let folder_id = match self.last_folder {
            Some(id) if crate::rsfs::dir_path(id).is_ok() => id,
            _ => cwd.unwrap_or(0),
        };
        let mut d = SaveDialog::new(folder_id, &self.last_name[..self.last_name_len]);
        d.refresh();
        if !cwd_ok && self.last_folder.is_none() {
            d.set_message("RSFS is not mounted", true);
        }
        self.dialog = Some(d);
    }

    fn close_dialog(&mut self) {
        if let Some(d) = self.dialog.take() {
            self.last_folder = Some(d.folder_id);
        }
    }
}

pub fn paint_dialog_open(state: &PaintState) -> bool {
    state.dialog.is_some()
}

/// Route a keyboard byte to the open save dialog.
pub fn paint_key(state: &mut PaintState, key: u8) -> PaintAction {
    if state.dialog.is_none() {
        return PaintAction::None;
    }
    if key == 0x1B {
        let mode = state.dialog.as_ref().map(|d| d.mode).unwrap_or(DLG_MODE_SAVE);
        if mode == DLG_MODE_NEWFOLDER {
            if let Some(d) = state.dialog.as_mut() {
                d.mode = DLG_MODE_SAVE;
                d.new_len = 0;
                d.clear_message();
            }
        } else {
            state.close_dialog();
        }
        return PaintAction::Full;
    }
    let d = match state.dialog.as_mut() {
        Some(d) => d,
        None => return PaintAction::None,
    };
    match key {
        KEY_UP if d.mode == DLG_MODE_SAVE => {
            if d.move_selection(-1) {
                PaintAction::Full
            } else {
                PaintAction::None
            }
        }
        KEY_DOWN if d.mode == DLG_MODE_SAVE => {
            if d.move_selection(1) {
                PaintAction::Full
            } else {
                PaintAction::None
            }
        }
        KEY_LEFT if d.mode == DLG_MODE_SAVE => {
            if d.folder_id != 0 {
                d.go_parent();
                PaintAction::Full
            } else {
                PaintAction::None
            }
        }
        KEY_RIGHT if d.mode == DLG_MODE_SAVE => {
            if d.sel.is_some() && d.entries.get(d.sel.unwrap()).map_or(false, |e| e.is_dir) {
                d.activate_selection();
                PaintAction::Full
            } else {
                PaintAction::None
            }
        }
        b'\r' | b'\n' => {
            if d.mode == DLG_MODE_SAVE {
                if d.sel.is_some() && d.activate_selection() {
                    return PaintAction::Full;
                }
                match dialog_effective_name(d) {
                    Ok(_) => PaintAction::Save,
                    Err(msg) => {
                        d.set_message(msg, true);
                        PaintAction::Full
                    }
                }
            } else {
                d.create_folder();
                PaintAction::Full
            }
        }
        0x15 => {
            d.clear_input();
            PaintAction::Full
        }
        8 | 127 => {
            d.backspace();
            PaintAction::Full
        }
        c if name_char_ok(c) => {
            d.push_char(c);
            PaintAction::Full
        }
        _ => PaintAction::None,
    }
}

pub enum PaintAction {
    None,
    Full,
    Rect(i32, i32, i32, i32),
    Save,
}

fn swatch_rect(i: usize) -> (i32, i32, i32, i32) {
    let col = (i % 4) as i32;
    let row = (i / 4) as i32;
    (
        SWATCH_X + col * (SWATCH + SWATCH_GAP),
        SWATCH_Y + row * (SWATCH + SWATCH_GAP),
        SWATCH,
        SWATCH,
    )
}

fn brush_rect(i: usize) -> (i32, i32, i32, i32) {
    (BRUSH_X + i as i32 * (BRUSH_W + 10), BRUSH_Y, BRUSH_W, BRUSH_H)
}

fn hit(rect: (i32, i32, i32, i32), x: i32, y: i32) -> bool {
    x >= rect.0 && x < rect.0 + rect.2 && y >= rect.1 && y < rect.1 + rect.3
}

fn paint_sync(x: i32, y: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let (x, y, w, h) = (x.max(0), y.max(0), w, h);
    let (x1, y1) = ((x + w).min(PAINT_W), (y + h).min(PAINT_H));
    if x >= x1 || y >= y1 {
        return;
    }
    let src = PAINT_BUF.get();
    let dst = APP_BUF.get();
    let w = x1 - x;
    for row in y..y1 {
        let sp = unsafe { src.as_ptr().add((row * PAINT_W + x) as usize) };
        let dp = unsafe {
            dst.as_mut_ptr()
                .add(((CANVAS_Y + row) * APP_W + CANVAS_X + x) as usize)
        };
        crate::fb::copy_row(dp, sp, w as usize);
    }
}

fn paint_dirty(px: i32, py: i32, cx: i32, cy: i32, r: i32) -> PaintAction {
    let x0 = (px.min(cx) - r).max(0);
    let y0 = (py.min(cy) - r).max(0);
    let x1 = (px.max(cx) + r + 1).min(PAINT_W);
    let y1 = (py.max(cy) + r + 1).min(PAINT_H);
    if x0 >= x1 || y0 >= y1 {
        return PaintAction::None;
    }
    let w = x1 - x0;
    let h = y1 - y0;
    paint_sync(x0, y0, w, h);
    PaintAction::Rect(CANVAS_X + x0, CANVAS_Y + y0, w, h)
}

fn paint_stroke(state: &PaintState, x0: i32, y0: i32, x1: i32, y1: i32) -> PaintAction {
    let rgb = PALETTE[state.color.min(PALETTE.len() - 1)];
    {
        let buf = PAINT_BUF.get();
        let mut c = Canvas::new(&mut buf[..], PAINT_W, PAINT_H);
        c.brush_line(x0, y0, x1, y1, state.brush, rgb);
    }
    paint_dirty(x0, y0, x1, y1, state.brush)
}

fn paint_dialog_press(state: &mut PaintState, lx: i32, ly: i32) -> PaintAction {
    let rx = lx - DLG_X;
    let ry = ly - DLG_Y;
    if rx < 0 || ry < 0 || rx >= DLG_W || ry >= DLG_H {
        return PaintAction::None;
    }
    let mut close = false;
    let mut action = PaintAction::None;
    {
        let d = match state.dialog.as_mut() {
            Some(d) => d,
            None => return PaintAction::None,
        };
        if dlg_rect_hit(rx, ry, DLG_W - 52, 8, 36, 28) {
            close = true;
        } else if d.mode == DLG_MODE_SAVE {
            if dlg_rect_hit(rx, ry, 20, 78, 72, 34) {
                d.go_parent();
                action = PaintAction::Full;
            } else if dlg_rect_hit(rx, ry, 100, 78, 84, 34) {
                if d.folder_id != 0 {
                    d.folder_id = 0;
                    d.page = 0;
                    d.sel = None;
                    d.refresh();
                    d.clear_message();
                    action = PaintAction::Full;
                }
            } else if dlg_rect_hit(rx, ry, 192, 78, 176, 34) {
                d.mode = DLG_MODE_NEWFOLDER;
                d.new_len = 0;
                d.sel = None;
                d.clear_message();
                action = PaintAction::Full;
            } else if dlg_rect_hit(rx, ry, 20, 304, 76, 26) {
                if d.page > 0 {
                    d.page -= 1;
                    d.sel = None;
                    d.clear_message();
                    action = PaintAction::Full;
                }
            } else if dlg_rect_hit(rx, ry, 240, 304, 76, 26) {
                if d.page + 1 < d.page_count() {
                    d.page += 1;
                    d.sel = None;
                    d.clear_message();
                    action = PaintAction::Full;
                }
            } else if rx >= 20 && rx < 740 && ry >= 122 && ry < 298 {
                let row = ((ry - 122) / DLG_ROW_H) as usize;
                let parent_row = d.folder_id != 0;
                if parent_row && row == 0 {
                    d.go_parent();
                    action = PaintAction::Full;
                } else {
                    let start_row = if parent_row { 1 } else { 0 };
                    if row >= start_row {
                        let idx = d.page * d.per_page() + (row - start_row);
                        if idx < d.entries.len() {
                            let e = d.entries[idx];
                            d.sel = None;
                            if e.is_dir {
                                d.open_folder(e.id);
                            } else {
                                let n = e.name_len.min(32);
                                d.filename[..n].copy_from_slice(&e.name[..n]);
                                d.filename_len = n;
                                d.clear_message();
                            }
                            action = PaintAction::Full;
                        }
                    }
                }
            } else if dlg_rect_hit(rx, ry, 620, 404, 120, 36) {
                match dialog_effective_name(d) {
                    Ok(_) => action = PaintAction::Save,
                    Err(msg) => {
                        d.set_message(msg, true);
                        action = PaintAction::Full;
                    }
                }
            } else if dlg_rect_hit(rx, ry, 500, 404, 104, 36) {
                close = true;
            }
        } else {
            if dlg_rect_hit(rx, ry, 620, 404, 120, 36) {
                d.create_folder();
                action = PaintAction::Full;
            } else if dlg_rect_hit(rx, ry, 500, 404, 104, 36) {
                d.mode = DLG_MODE_SAVE;
                d.new_len = 0;
                d.clear_message();
                action = PaintAction::Full;
            }
        }
    }
    if close {
        state.close_dialog();
        action = PaintAction::Full;
    }
    action
}

pub fn paint_press(state: &mut PaintState, lx: i32, ly: i32) -> PaintAction {
    if state.dialog.is_some() {
        return paint_dialog_press(state, lx, ly);
    }
    state.last = None;
    for i in 0..PALETTE.len() {
        if hit(swatch_rect(i), lx, ly) {
            state.color = i;
            return PaintAction::Full;
        }
    }
    for i in 0..BRUSH_RADII.len() {
        if hit(brush_rect(i), lx, ly) {
            state.brush = BRUSH_RADII[i];
            return PaintAction::Full;
        }
    }
    if hit((SAVE_X, SAVE_Y, SAVE_W, SAVE_H), lx, ly) {
        state.open_save_dialog();
        return PaintAction::Full;
    }
    if hit((CLEAR_X, CLEAR_Y, CLEAR_W, CLEAR_H), lx, ly) {
        let buf = PAINT_BUF.get();
        let mut c = Canvas::new(&mut buf[..], PAINT_W, PAINT_H);
        c.clear(CANVAS_BG);
        return PaintAction::Full;
    }
    if lx >= CANVAS_X && lx < CANVAS_X + PAINT_W && ly >= CANVAS_Y && ly < CANVAS_Y + PAINT_H {
        let cx = lx - CANVAS_X;
        let cy = ly - CANVAS_Y;
        state.last = Some((cx, cy));
        return paint_stroke(state, cx, cy, cx, cy);
    }
    PaintAction::None
}

pub fn paint_drag(state: &mut PaintState, lx: i32, ly: i32) -> Option<(i32, i32, i32, i32)> {
    if state.dialog.is_some() {
        return None;
    }
    let (px, py) = state.last?;
    if lx < CANVAS_X || lx >= CANVAS_X + PAINT_W || ly < CANVAS_Y || ly >= CANVAS_Y + PAINT_H {
        state.last = None;
        return None;
    }
    let cx = lx - CANVAS_X;
    let cy = ly - CANVAS_Y;
    if cx == px && cy == py {
        return None;
    }
    state.last = Some((cx, cy));
    match paint_stroke(state, px, py, cx, cy) {
        PaintAction::Rect(x, y, w, h) => Some((x, y, w, h)),
        _ => None,
    }
}

pub fn paint_release(state: &mut PaintState) {
    state.last = None;
}

fn draw_swatch(c: &mut Canvas, i: usize, selected: bool) {
    let (x, y, w, h) = swatch_rect(i);
    c.round_rect(x - 3, y - 3, w + 6, h + 6, 10, if selected { C_ACCENT } else { 0x1B3048 });
    c.round_rect(x, y, w, h, 7, PALETTE[i]);
}

pub fn paint_render(state: &PaintState) {
    let mut c = Canvas::new(&mut APP_BUF.get()[..], APP_W, APP_H);
    c.clear(C_APP_BG);

    c.text(24, 18, "RustOS Paint", 2, C_TEXT, None);
    c.text(238, 18, "drag to draw - colour & brush", 2, C_MUTED, None);
    {
        let mut fb = TextBuf::new();
        let _ = core::fmt::write(&mut fb, format_args!("file: {}", state.last_name_str()));
        draw_ellipsis(&mut c, 744, 20, fb.as_str(), 20, 2, C_MUTED);
    }

    // Canvas frame + persistent canvas bitmap.
    c.round_rect(CANVAS_X - 3, CANVAS_Y - 3, PAINT_W + 6, PAINT_H + 6, 10, C_CARD_BORDER);
    {
        let src = PAINT_BUF.get();
        let n = (PAINT_W as usize) * (PAINT_H as usize);
        c.put_image(CANVAS_X, CANVAS_Y, &src[..n], PAINT_W, PAINT_H);
    }

    // Right-hand tool panel.
    c.round_rect(PANEL_X, 60, 244, 408, 14, C_CARD);
    c.round_outline(PANEL_X, 60, 244, 408, 14, 1, C_CARD_BORDER);

    c.text(SWATCH_X, 68, "COLOUR", 2, C_MUTED, None);
    for i in 0..PALETTE.len() {
        draw_swatch(&mut c, i, i == state.color);
    }

    c.text(SWATCH_X, 262, "BRUSH", 2, C_MUTED, None);
    let labels = ["S", "M", "L"];
    for i in 0..3 {
        let (x, y, w, h) = brush_rect(i);
        let sel = state.brush == BRUSH_RADII[i];
        let (fill, border, txt) = if sel {
            (0x1B3350, C_ACCENT, 0xFFFFFF)
        } else {
            (0x17223A, 0x2B3C5C, C_TEXT)
        };
        let r = (h / 3).clamp(5, 11).min(w / 2);
        c.round_rect(x, y, w, h, r, fill);
        c.round_outline(x, y, w, h, r, 1, border);
        c.text(x + (w - 16) / 2, y + (h - 16) / 2, labels[i], 2, txt, None);
    }

    // Save BMP to the RSFS filesystem.
    c.round_rect(SAVE_X, SAVE_Y, SAVE_W, SAVE_H, 12, 0x14325A);
    c.round_outline(SAVE_X, SAVE_Y, SAVE_W, SAVE_H, 12, 1, C_ACCENT);
    let sw = 11 * 16; // "Save BMP..."
    c.text(
        SAVE_X + (SAVE_W - sw) / 2,
        SAVE_Y + (SAVE_H - 16) / 2,
        "Save BMP...",
        2,
        0xEAF5FF,
        None,
    );

    c.round_rect(CLEAR_X, CLEAR_Y, CLEAR_W, CLEAR_H, 12, 0x3A1B24);
    c.round_outline(CLEAR_X, CLEAR_Y, CLEAR_W, CLEAR_H, 12, 1, 0xC9505A);
    let cw = 12 * 16; // "Clear canvas"
    c.text(
        CLEAR_X + (CLEAR_W - cw) / 2,
        CLEAR_Y + (CLEAR_H - 16) / 2,
        "Clear canvas",
        2,
        0xFFE1E6,
        None,
    );

    match state.save_status {
        1 => {
            let mut sb = TextBuf::new();
            let _ = core::fmt::write(&mut sb, format_args!("Saved {} KiB", state.save_kib));
            c.text(824, 446, sb.as_str(), 2, C_GREEN, None);
        }
        2 => c.text(824, 446, "Save failed", 2, C_RED, None),
        3 => c.text(824, 446, "Saving...", 2, C_ACCENT, None),
        _ => c.text(824, 446, "760 x 420 px", 2, C_MUTED, None),
    }

    if let Some(d) = &state.dialog {
        paint_dialog(&mut c, d);
    }
}

/// Show a "Saving..." status immediately before the blocking disk write.
pub fn paint_begin_save(state: &mut PaintState) {
    state.save_status = 3;
    state.save_kib = 0;
    if let Some(d) = state.dialog.as_mut() {
        d.set_message("Saving...", false);
    }
}

/// Encode the Paint canvas as a 24-bit BMP and write it to the folder and
/// file name chosen in the save dialog.
pub fn paint_save(state: &mut PaintState) {
    let target_info = match state.dialog.as_ref() {
        Some(d) => dialog_effective_name(d).map(|(n, l)| (d.folder_id, n, l)),
        None => {
            let mut name = [0u8; 32];
            let n = state.last_name_len.min(32);
            name[..n].copy_from_slice(&state.last_name[..n]);
            Ok((crate::rsfs::cwd_id().unwrap_or(0), name, n))
        }
    };
    let (folder_id, name_arr, name_len) = match target_info {
        Ok(v) => v,
        Err(msg) => {
            state.save_status = 2;
            state.save_kib = 0;
            if let Some(d) = state.dialog.as_mut() {
                d.set_message(msg, true);
            }
            crate::kprintln!("paint: save failed: {}", msg);
            return;
        }
    };
    let folder_path = match crate::rsfs::dir_path(folder_id) {
        Ok(p) => p,
        Err(e) => {
            state.save_status = 2;
            state.save_kib = 0;
            if let Some(d) = state.dialog.as_mut() {
                d.set_message(e.message(), true);
            }
            crate::kprintln!("paint: save failed: {}", e.message());
            return;
        }
    };
    let mut target = String::new();
    target.push_str(&folder_path);
    if !target.ends_with('/') {
        target.push('/');
    }
    match core::str::from_utf8(&name_arr[..name_len]) {
        Ok(s) => target.push_str(s),
        Err(_) => {
            state.save_status = 2;
            state.save_kib = 0;
            if let Some(d) = state.dialog.as_mut() {
                d.set_message("invalid file name", true);
            }
            return;
        }
    }

    let (w, h) = (PAINT_W as u32, PAINT_H as u32);
    let row_bytes = (w * 3 + 3) / 4 * 4;
    let pixel_bytes = row_bytes * h;
    let file_size = 54 + pixel_bytes;
    let mut bmp: Vec<u8> = Vec::new();
    if bmp.try_reserve_exact(file_size as usize).is_err() {
        state.save_status = 2;
        state.save_kib = 0;
        if let Some(d) = state.dialog.as_mut() {
            d.set_message("out of memory", true);
        }
        crate::kprintln!("paint: save failed: {}: out of memory", target);
        return;
    }
    bmp.resize(file_size as usize, 0);
    let mut hdr = [0u8; 54];
    hdr[0] = b'B';
    hdr[1] = b'M';
    hdr[2..6].copy_from_slice(&file_size.to_le_bytes());
    hdr[10..14].copy_from_slice(&54u32.to_le_bytes());
    hdr[14..18].copy_from_slice(&40u32.to_le_bytes());
    hdr[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    hdr[22..26].copy_from_slice(&(h as i32).to_le_bytes()); // bottom-up
    hdr[26..28].copy_from_slice(&1u16.to_le_bytes());
    hdr[28..30].copy_from_slice(&24u16.to_le_bytes());
    hdr[34..38].copy_from_slice(&pixel_bytes.to_le_bytes());
    hdr[38..42].copy_from_slice(&2835u32.to_le_bytes());
    hdr[42..46].copy_from_slice(&2835u32.to_le_bytes());
    bmp[..54].copy_from_slice(&hdr);

    let src = PAINT_BUF.get();
    let pad = (row_bytes - w * 3) as usize;
    let is_rgb = crate::fb::is_rgb();
    // Encode bottom-up 24-bit BGR rows with raw pointers and a cached pixel
    // format flag: no per-pixel bounds checks, atomics or Vec pushes.
    unsafe {
        let mut out = bmp.as_mut_ptr().add(54);
        for y in (0..PAINT_H).rev() {
            let row = src.as_ptr().add((y * PAINT_W) as usize);
            for x in 0..PAINT_W as usize {
                let rgb = crate::fb::decode_rgb_with(*row.add(x), is_rgb);
                *out = (rgb & 0xFF) as u8;
                *out.add(1) = ((rgb >> 8) & 0xFF) as u8;
                *out.add(2) = ((rgb >> 16) & 0xFF) as u8;
                out = out.add(3);
            }
            if pad > 0 {
                core::ptr::write_bytes(out, 0, pad);
                out = out.add(pad);
            }
        }
    }

    let len = file_size;
    match crate::rsfs::write_file(&target, &bmp) {
        Ok(()) => {
            state.save_status = 1;
            state.save_kib = (len + 1023) / 1024;
            state.last_name[..name_len].copy_from_slice(&name_arr[..name_len]);
            state.last_name_len = name_len;
            state.last_folder = Some(folder_id);
            state.dialog = None;
            crate::kprintln!("paint: saved {} ({} bytes)", target, len);
        }
        Err(e) => {
            state.save_status = 2;
            state.save_kib = 0;
            if let Some(d) = state.dialog.as_mut() {
                d.set_message(e.message(), true);
            }
            crate::kprintln!("paint: save failed: {}: {}", target, e.message());
        }
    }
}

// ===========================================================================
// Clock
// ===========================================================================

/// sin(k * 6deg) * 10000 for k = 0..60 (clockwise angles: 0 = 3 o'clock).
const SIN60: [i32; 60] = [
    0, 1045, 2079, 3090, 4067, 5000, 5878, 6691, 7431, 8090,
    8660, 9135, 9511, 9781, 9945, 10000, 9945, 9781, 9511, 9135,
    8660, 8090, 7431, 6691, 5878, 5000, 4067, 3090, 2079, 1045,
    0, -1045, -2079, -3090, -4067, -5000, -5878, -6691, -7431, -8090,
    -8660, -9135, -9511, -9781, -9945, -10000, -9945, -9781, -9511, -9135,
    -8660, -8090, -7431, -6691, -5878, -5000, -4067, -3090, -2079, -1045,
];

#[inline]
fn cos60(idx: i32) -> i32 {
    SIN60[((idx + 15).rem_euclid(60)) as usize]
}

#[inline]
fn sin60(idx: i32) -> i32 {
    SIN60[idx.rem_euclid(60) as usize]
}

fn polar(cx: i32, cy: i32, idx: i32, len: i32) -> (i32, i32) {
    (
        cx + cos60(idx) * len / 10000,
        cy + sin60(idx) * len / 10000,
    )
}

fn weekday_name(year: u16, month: u8, day: u8) -> &'static str {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = year as i32;
    if month < 3 {
        y -= 1;
    }
    let w = (y + y / 4 - y / 100 + y / 400 + T[(month - 1) as usize] + day as i32) % 7;
    match w {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        _ => "Saturday",
    }
}

pub fn clock_render() {
    let now = crate::rtc::now();
    let mut c = Canvas::new(&mut APP_BUF.get()[..], APP_W, APP_H);
    c.clear(C_APP_BG);

    // Left card: analog clock face.
    c.round_rect(24, 24, 452, 452, 18, C_CARD);
    c.round_outline(24, 24, 452, 452, 18, 1, C_CARD_BORDER);
    let (ox, oy) = (250, 250);
    c.round_rect(ox - 178, oy - 178, 356, 356, 178, 0x0F1A2E);
    c.round_outline(ox - 178, oy - 178, 356, 356, 178, 2, C_ACCENT);
    c.circle(ox, oy, 166, 1, 0x24486E);
    c.circle(ox, oy, 124, 1, 0x1C3A5A);

    for i in 0..60 {
        let major = i % 5 == 0;
        let inner = if major { 150 } else { 158 };
        let outer = 166;
        let (x0, y0) = polar(ox, oy, i, inner);
        let (x1, y1) = polar(ox, oy, i, outer);
        if major {
            c.thick_line(x0, y0, x1, y1, 4, 0xDDEBFA);
        } else {
            c.line(x0, y0, x1, y1, 0x6E8CAE);
        }
    }

    // Hour numbers at 12, 3, 6, 9.
    for &(label, idx) in &[("12", 45), ("3", 0), ("6", 15), ("9", 30)] {
        let (px, py) = polar(ox, oy, idx, 128);
        let w = label.len() as i32 * 16;
        c.text(px - w / 2, py - 8, label, 2, C_TEXT, None);
    }

    let (h, m, s) = match now {
        Some(t) => (t.hour as i32, t.minute as i32, t.second as i32),
        None => (12, 0, 0),
    };

    // Hands (with small tails so they read like a real clock).
    let hour_idx = ((h % 12) * 5 + m / 12 + 45) % 60;
    let (hx, hy) = polar(ox, oy, hour_idx, 92);
    let (htx, hty) = polar(ox, oy, hour_idx + 30, 14);
    c.thick_line(htx, hty, hx, hy, 8, 0xE8F1FA);

    let minute_idx = (m + 45) % 60;
    let (mx, my) = polar(ox, oy, minute_idx, 130);
    let (mtx, mty) = polar(ox, oy, minute_idx + 30, 18);
    c.thick_line(mtx, mty, mx, my, 5, 0xC9DDF2);

    let second_idx = (s + 45) % 60;
    let (sx, sy) = polar(ox, oy, second_idx, 150);
    let (stx, sty) = polar(ox, oy, second_idx + 30, 30);
    c.thick_line(stx, sty, sx, sy, 2, 0xFF6B6B);

    c.disc(ox, oy, 9, C_ACCENT);
    c.disc(ox, oy, 4, C_APP_BG);

    // Right card: large digital time and date.
    c.round_rect(496, 24, 560, 452, 18, C_CARD);
    c.round_outline(496, 24, 560, 452, 18, 1, C_CARD_BORDER);
    c.text(524, 50, "UTC TIME", 2, C_MUTED, None);

    let mut tb = TextBuf::new();
    match now {
        Some(t) => {
            use core::fmt::Write;
            let _ = write!(tb, "{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
            c.text(524, 86, tb.as_str(), 5, C_TEXT, None);
            c.fill_rect(524, 148, 500, 2, C_DIVIDER);

            let mut db = TextBuf::new();
            let _ = write!(db, "{:04}-{:02}-{:02}", t.year, t.month, t.day);
            c.text(524, 174, db.as_str(), 3, C_ACCENT, None);
            c.text(824, 178, weekday_name(t.year, t.month, t.day), 2, C_TEXT, None);

            c.fill_rect(524, 232, 500, 2, C_DIVIDER);
            c.text(524, 252, "SECOND", 2, C_MUTED, None);
            let total = 500;
            let fillw = (total * (t.second as i32)) / 60;
            c.round_rect(524, 280, total, 12, 6, C_BAR_BG);
            if fillw > 0 {
                c.round_rect(524, 280, fillw, 12, 6, C_ACCENT);
            }

            c.text(524, 322, "RUSTOS DESKTOP CLOCK", 2, C_MUTED, None);
            c.text(524, 356, "Hardware: CMOS RTC (UTC)", 2, C_TEXT, None);
            c.text(524, 392, "RustOS v0.3  -  bare-metal", 2, C_MUTED, None);
        }
        None => {
            c.text(524, 86, "RTC unavailable", 4, C_RED, None);
        }
    }
}

// ===========================================================================
// System Monitor
// ===========================================================================

pub struct MonitorState {
    history: [u16; 64],
    last_sample_tick: u64,
    last_render_tick: u64,
    prev_activity: u64,
}

impl MonitorState {
    pub fn new() -> Self {
        MonitorState {
            history: [0; 64],
            last_sample_tick: 0,
            last_render_tick: 0,
            prev_activity: 0,
        }
    }
}

fn activity_irqs() -> u64 {
    KB_IRQS.load(Ordering::Relaxed).saturating_add(mouse::MOUSE_IRQS.load(Ordering::Relaxed))
}

pub fn monitor_attach(state: &mut MonitorState, ticks: u64) {
    state.last_sample_tick = ticks;
    state.last_render_tick = ticks;
    state.prev_activity = activity_irqs();
}

pub fn monitor_tick(state: &mut MonitorState, ticks: u64) -> bool {
    if ticks.saturating_sub(state.last_sample_tick) >= 10 {
        state.last_sample_tick = ticks;
        let now = activity_irqs();
        let delta = now.saturating_sub(state.prev_activity).min(u16::MAX as u64) as u16;
        state.prev_activity = now;
        for i in 1..state.history.len() {
            state.history[i - 1] = state.history[i];
        }
        state.history[state.history.len() - 1] = delta;
    }
    if ticks.saturating_sub(state.last_render_tick) >= 20 {
        state.last_render_tick = ticks;
        return true;
    }
    false
}

pub fn monitor_render(state: &MonitorState) {
    let mut c = Canvas::new(&mut APP_BUF.get()[..], APP_W, APP_H);
    c.clear(C_APP_BG);

    c.text(28, 18, "System Monitor", 2, C_TEXT, None);
    let ticks = TICKS.load(Ordering::Relaxed);
    let secs = ticks / TIMER_HZ;
    let mut ub = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(ub, "{}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60);
    }
    let mut rb = TextBuf::new();
    {
        use core::fmt::Write;
        let usable = shell::USABLE_RAM.load(Ordering::Relaxed) / (1024 * 1024);
        let total = shell::TOTAL_RAM.load(Ordering::Relaxed) / (1024 * 1024);
        let _ = write!(rb, "{} / {} MiB", usable, total);
    }

    // Left card: metric rows.
    c.round_rect(24, 56, 500, 420, 16, C_CARD);
    c.round_outline(24, 56, 500, 420, 16, 1, C_CARD_BORDER);

    let string_rows: [( &str, TextBuf, u32); 11] = build_rows(ticks, &ub, &rb);
    let mut y = 74;
    for (label, value, color) in string_rows.iter() {
        c.text(44, y, label, 2, C_MUTED, None);
        c.text(222, y, value.as_str(), 2, *color, None);
        y += 35;
    }

    // Right top card: IRQ activity bar graph.
    c.round_rect(540, 56, 516, 276, 16, C_CARD);
    c.round_outline(540, 56, 516, 276, 16, 1, C_CARD_BORDER);
    c.text(560, 72, "IRQ ACTIVITY (mouse + keyboard)", 2, C_MUTED, None);
    let gx = 560;
    let gy = 108;
    let gw = 476;
    let gh = 196;
    c.round_rect(gx, gy, gw, gh, 10, C_INPUT);
    for i in 1..4 {
        let ly = gy + gh * i / 4;
        c.fill_rect(gx + 10, ly, gw - 20, 1, C_DIVIDER);
    }
    let max_val = state.history.iter().copied().max().unwrap_or(0).max(8) as i32;
    let slot = gw / state.history.len() as i32;
    let bar_w = (slot - 1).max(1);
    for (i, &val) in state.history.iter().enumerate() {
        if val == 0 {
            continue;
        }
        let h = ((val as i32) * (gh - 4) / max_val).max(2);
        let bx = gx + i as i32 * slot;
        let color = if i >= state.history.len() - 4 { C_ACCENT } else { 0x2F86C4 };
        c.round_rect(bx, gy + gh - h, bar_w, h, 2, color);
    }
    let mut mb = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(mb, "peak {}/100ms", max_val);
    }
    c.text(560, 310, mb.as_str(), 2, C_MUTED, None);

    // Bottom cards: packet / key counters.
    c.round_rect(540, 344, 248, 132, 16, C_CARD);
    c.round_outline(540, 344, 248, 132, 16, 1, C_CARD_BORDER);
    c.text(560, 358, "MOUSE IRQS", 2, C_MUTED, None);
    let mut pb = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(pb, "{}", mouse::MOUSE_IRQS.load(Ordering::Relaxed));
    }
    c.text(560, 392, pb.as_str(), 3, C_ACCENT, None);
    let mut ib = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(ib, "{} packets", mouse::MOUSE_PACKETS.load(Ordering::Relaxed));
    }
    c.text(560, 438, ib.as_str(), 2, C_MUTED, None);

    c.round_rect(812, 344, 244, 132, 16, C_CARD);
    c.round_outline(812, 344, 244, 132, 16, 1, C_CARD_BORDER);
    c.text(832, 358, "KEY IRQS", 2, C_MUTED, None);
    let mut kb = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(kb, "{}", KB_IRQS.load(Ordering::Relaxed));
    }
    c.text(832, 392, kb.as_str(), 3, C_TEXT, None);
    c.text(832, 438, "PS/2 IRQ1", 2, C_MUTED, None);
}

fn build_rows(ticks: u64, uptime: &TextBuf, ram: &TextBuf) -> [(&'static str, TextBuf, u32); 11] {
    let mut rows: [(&'static str, TextBuf, u32); 11] =
        core::array::from_fn(|_| ("", TextBuf::new(), C_TEXT));

    let mut b = TextBuf::new();
    let _ = core::fmt::write(&mut b, format_args!("{}", ticks));
    rows[1] = ("Ticks", b, C_TEXT);

    let mut b = TextBuf::new();
    let _ = core::fmt::write(&mut b, format_args!("{}", KB_IRQS.load(Ordering::Relaxed)));
    rows[3] = ("KB IRQs", b, C_TEXT);

    let mut b = TextBuf::new();
    let _ = core::fmt::write(&mut b, format_args!("{}", mouse::MOUSE_IRQS.load(Ordering::Relaxed)));
    rows[4] = ("Mouse IRQs", b, C_TEXT);

    let mut b = TextBuf::new();
    let _ = core::fmt::write(&mut b, format_args!("{}", mouse::MOUSE_PACKETS.load(Ordering::Relaxed)));
    rows[5] = ("Packets", b, C_TEXT);

    let (mode, color) = if crate::vmmouse::enabled() {
        ("vmmouse abs", C_ACCENT)
    } else {
        ("PS/2 mouse", C_MUTED)
    };
    rows[0] = ("Uptime", TextBuf::from_str(uptime.as_str()), C_TEXT);
    rows[2] = ("Timer", TextBuf::from_str("100 Hz (IRQ0)"), C_TEXT);
    rows[6] = ("Pointer", TextBuf::from_str(mode), color);
    rows[7] = ("Heap", TextBuf::from_str("2048 KiB"), C_TEXT);
    rows[8] = ("RAM", TextBuf::from_str(ram.as_str()), C_TEXT);
    rows[9] = ("Video", TextBuf::from_str("1280x800 32bpp"), C_TEXT);

    let cpu = crate::cpu::probe();
    let vendor = cpu.vendor_str();
    let brand = cpu.brand_str();
    let name = if brand.is_empty() { vendor } else { brand };
    let short = if name.len() > 18 {
        let cut = &name[..18];
        match cut.rfind(' ') {
            Some(i) if i >= 6 => &cut[..i],
            _ => cut,
        }
    } else {
        name
    };
    rows[10] = ("CPU", TextBuf::from_str(short), C_TEXT);
    rows
}

// ===========================================================================
// Snake
// ===========================================================================

const GRID_W: i32 = 24;
const GRID_H: i32 = 16;
const CELL: i32 = 24;
const BOARD_X: i32 = 48;
const BOARD_Y: i32 = 76;
const SNAKE_MAX: usize = (GRID_W * GRID_H) as usize;
const RESTART_X: i32 = 680;
const RESTART_Y: i32 = 404;
const RESTART_W: i32 = 220;
const RESTART_H: i32 = 48;

pub struct SnakeState {
    body: [(u8, u8); SNAKE_MAX],
    len: usize,
    dir: u8,
    next_dir: u8,
    food: (u8, u8),
    score: u32,
    best: u32,
    alive: bool,
    paused: bool,
    rng: u32,
    last_step: u64,
}

impl SnakeState {
    pub fn new(ticks: u64) -> Self {
        let mut s = SnakeState {
            body: [(0, 0); SNAKE_MAX],
            len: 4,
            dir: 1,
            next_dir: 1,
            food: (0, 0),
            score: 0,
            best: 0,
            alive: true,
            paused: false,
            rng: (ticks as u32).wrapping_mul(2654435761) ^ 0x9E3779B9,
            last_step: ticks,
        };
        s.reset(ticks);
        s
    }

    fn reset(&mut self, ticks: u64) {
        self.len = 4;
        self.dir = 1;
        self.next_dir = 1;
        self.score = 0;
        self.alive = true;
        self.paused = false;
        self.last_step = ticks;
        if self.rng == 0 {
            self.rng = 0x1234567;
        }
        let cx = 12u8;
        let cy = 8u8;
        self.body[0] = (cx, cy);
        self.body[1] = (cx - 1, cy);
        self.body[2] = (cx - 2, cy);
        self.body[3] = (cx - 3, cy);
        self.spawn_food();
    }

    fn next_rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn spawn_food(&mut self) {
        for _ in 0..512 {
            let r = self.next_rand();
            let x = (r % GRID_W as u32) as u8;
            let y = ((r >> 16) % GRID_H as u32) as u8;
            let mut occupied = false;
            for i in 0..self.len {
                if self.body[i] == (x, y) {
                    occupied = true;
                    break;
                }
            }
            if !occupied {
                self.food = (x, y);
                return;
            }
        }
        self.food = (0, 0);
    }

    fn interval(&self) -> u64 {
        let dec = (self.score / 4).min(6) as u64;
        18 - dec
    }
}

pub fn snake_attach(state: &mut SnakeState, ticks: u64) {
    state.last_step = ticks;
}

pub fn snake_auto_step(state: &mut SnakeState, ticks: u64) -> bool {
    if !state.alive || state.paused {
        return false;
    }
    if ticks.saturating_sub(state.last_step) < state.interval() {
        return false;
    }
    state.last_step = ticks;
    state.dir = state.next_dir;
    let (hx, hy) = state.body[0];
    let (nx, ny): (i32, i32) = match state.dir {
        0 => (hx as i32, hy as i32 - 1),
        1 => (hx as i32 + 1, hy as i32),
        2 => (hx as i32, hy as i32 + 1),
        _ => (hx as i32 - 1, hy as i32),
    };
    if nx < 0 || ny < 0 || nx >= GRID_W || ny >= GRID_H {
        state.alive = false;
        if state.score > state.best {
            state.best = state.score;
        }
        return true;
    }
    let nx = nx as u8;
    let ny = ny as u8;
    let eating = state.food == (nx, ny);
    let limit = if eating { state.len } else { state.len.saturating_sub(1) };
    for i in 0..limit {
        if state.body[i] == (nx, ny) {
            state.alive = false;
            if state.score > state.best {
                state.best = state.score;
            }
            return true;
        }
    }
    if eating {
        if state.len < SNAKE_MAX {
            let mut i = state.len;
            while i > 0 {
                state.body[i] = state.body[i - 1];
                i -= 1;
            }
            state.body[0] = (nx, ny);
            state.len += 1;
        }
        state.score += 1;
        if state.score > state.best {
            state.best = state.score;
        }
        state.spawn_food();
    } else {
        let mut i = state.len - 1;
        while i > 0 {
            state.body[i] = state.body[i - 1];
            i -= 1;
        }
        state.body[0] = (nx, ny);
    }
    true
}

pub fn snake_key(state: &mut SnakeState, key: u8, ticks: u64) -> bool {
    let new_dir = match key {
        KEY_UP | b'w' | b'W' => Some(0u8),
        KEY_RIGHT | b'd' | b'D' => Some(1),
        KEY_DOWN | b's' | b'S' => Some(2),
        KEY_LEFT | b'a' | b'A' => Some(3),
        _ => None,
    };
    if let Some(nd) = new_dir {
        if state.alive && !state.paused && nd != state.dir && nd != (state.dir + 2) % 4 {
            state.next_dir = nd;
        }
        return false;
    }
    match key {
        b'p' | b'P' => {
            if state.alive {
                state.paused = !state.paused;
                return true;
            }
        }
        b' ' => {
            if !state.alive {
                state.reset(ticks);
                return true;
            } else if state.paused {
                state.paused = false;
                state.last_step = ticks;
                return true;
            }
        }
        b'\r' | b'\n' => {
            if !state.alive {
                state.reset(ticks);
                return true;
            }
        }
        _ => {}
    }
    false
}

pub fn snake_click(state: &mut SnakeState, lx: i32, ly: i32, ticks: u64) -> bool {
    if hit((RESTART_X, RESTART_Y, RESTART_W, RESTART_H), lx, ly) {
        state.reset(ticks);
        return true;
    }
    false
}

pub fn snake_render(state: &SnakeState) {
    let mut c = Canvas::new(&mut APP_BUF.get()[..], APP_W, APP_H);
    c.clear(C_APP_BG);
    c.text(28, 18, "Snake", 2, C_TEXT, None);
    c.text(136, 18, "RustOS edition", 2, C_MUTED, None);

    // Board frame and checker cells.
    let bw = GRID_W * CELL;
    let bh = GRID_H * CELL;
    c.round_rect(BOARD_X - 4, BOARD_Y - 4, bw + 8, bh + 8, 12, C_CARD_BORDER);
    for gy in 0..GRID_H {
        for gx in 0..GRID_W {
            let color = if (gx + gy) % 2 == 0 { 0x101B2D } else { 0x0C1423 };
            c.fill_rect(BOARD_X + gx * CELL, BOARD_Y + gy * CELL, CELL, CELL, color);
        }
    }
    // Food (apple).
    let fx = BOARD_X + state.food.0 as i32 * CELL + CELL / 2;
    let fy = BOARD_Y + state.food.1 as i32 * CELL + CELL / 2;
    c.disc(fx, fy, 8, C_RED);
    c.disc(fx - 2, fy - 2, 2, 0xFFB4B4);

    // Snake segments.
    for i in 0..state.len {
        let (sx, sy) = state.body[i];
        let px = BOARD_X + sx as i32 * CELL;
        let py = BOARD_Y + sy as i32 * CELL;
        let (outer, inner) = if i == 0 {
            (0x6EE7B7, 0xB8FFE0)
        } else if i % 2 == 0 {
            (C_GREEN, 0x4AD295)
        } else {
            (0x2B9160, 0x3CB97D)
        };
        c.round_rect(px + 2, py + 2, CELL - 4, CELL - 4, 6, outer);
        c.round_rect(px + 5, py + 5, CELL - 10, CELL - 10, 4, inner);
    }
    // Eyes on the head.
    if state.len > 0 {
        let (hx, hy) = state.body[0];
        let px = BOARD_X + hx as i32 * CELL;
        let py = BOARD_Y + hy as i32 * CELL;
        let (ex, ey) = match state.dir {
            0 => (10, 6),
            1 => (CELL - 8, 10),
            2 => (10, CELL - 8),
            _ => (6, 10),
        };
        c.round_rect(px + ex - 1, py + ey - 1, 4, 4, 2, C_APP_BG);
        if state.dir == 0 || state.dir == 2 {
            c.round_rect(px + CELL - ex - 3, py + ey - 1, 4, 4, 2, C_APP_BG);
        } else {
            c.round_rect(px + ex - 1, py + CELL - ey - 3, 4, 4, 2, C_APP_BG);
        }
    }

    // Right panel.
    c.round_rect(672, 56, 384, 420, 16, C_CARD);
    c.round_outline(672, 56, 384, 420, 16, 1, C_CARD_BORDER);

    c.text(696, 72, "SCORE", 2, C_MUTED, None);
    let mut sb = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(sb, "{}", state.score);
    }
    c.text(696, 96, sb.as_str(), 4, C_ACCENT, None);

    c.text(900, 72, "BEST", 2, C_MUTED, None);
    let mut bb = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(bb, "{}", state.best);
    }
    c.text(900, 96, bb.as_str(), 4, C_TEXT, None);

    c.fill_rect(696, 150, 336, 2, C_DIVIDER);
    let mut lb = TextBuf::new();
    {
        use core::fmt::Write;
        let _ = write!(lb, "Length  {}", state.len);
    }
    c.text(696, 166, lb.as_str(), 2, C_TEXT, None);

    let (status, color) = if !state.alive {
        ("GAME OVER", C_RED)
    } else if state.paused {
        ("PAUSED", 0xF5C518)
    } else {
        ("RUNNING", C_GREEN)
    };
    c.round_rect(696, 198, 336, 44, 14, C_INPUT);
    c.round_outline(696, 198, 336, 44, 14, 1, C_CARD_BORDER);
    let sw = status.len() as i32 * 16;
    c.text(696 + (336 - sw) / 2, 212, status, 2, color, None);

    c.text(696, 260, "Arrows / WASD steer", 2, C_MUTED, None);
    c.text(696, 288, "P  pause", 2, C_MUTED, None);
    c.text(696, 316, "Space  restarts game", 2, C_MUTED, None);

    // Restart button.
    c.round_rect(RESTART_X, RESTART_Y, RESTART_W, RESTART_H, 14, 0x14325A);
    c.round_outline(RESTART_X, RESTART_Y, RESTART_W, RESTART_H, 14, 1, C_ACCENT);
    let rw = 7 * 16;
    c.text(
        RESTART_X + (RESTART_W - rw) / 2,
        RESTART_Y + (RESTART_H - 16) / 2,
        "Restart",
        2,
        0xFFFFFF,
        None,
    );
}

// ===========================================================================
// Files app (implemented in files_app.rs)
// ===========================================================================

#[path = "files_app.rs"]
mod files_app;
pub use files_app::{files_attach, files_drag, files_key, files_press, files_release, files_render, FilesState};

// ===========================================================================
// Settings app (implemented in settings_app.rs)
// ===========================================================================

#[path = "settings_app.rs"]
mod settings_app;
pub use settings_app::{
    settings_activate, settings_key, settings_press, settings_render, SettingsAction,
    SettingsState,
};
