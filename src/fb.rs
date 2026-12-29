//! Framebuffer console + GUI drawing primitives.
//!
//! Draws 8x8 `font8x8` glyphs (scaled 2x) straight into the UEFI GOP 32bpp
//! linear framebuffer. After `ExitBootServices` this is our own console —
//! no firmware services are used.
//!
//! The console keeps a character grid so its text can be re-rendered at an
//! arbitrary viewport (the terminal window of the GUI) and moved/resized.
//! `frame()` gives the GUI a locked drawing context that keeps the software
//! mouse cursor on top of everything.

use core::fmt;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use alloc::vec::Vec;
use font8x8::UnicodeFonts;
use spin::{Mutex, MutexGuard};

const COLOR_FG: u32 = 0xE0E0E0;
const COLOR_BG: u32 = 0x0E1524;

const MAX_COLS: usize = 160;
const MAX_ROWS: usize = 100;
const HISTORY_LINES: usize = 512;
const SELECTION_BG: u32 = 0x2B5B8C;

/// Reference desktop dimensions corresponding to 1.0x UI scale (1000 per-mille).
pub const BASE_W: usize = 1280;
pub const BASE_H: usize = 800;
const MAX_FONT_SCALE: usize = 12;
const MAX_CURSOR_SCALE: usize = 6;
/// Width budget for the compact dock: Apps launcher plus the active app.
const DOCK_LABEL_CHARS: usize = 12;
/// Manual UI scale override in per-mille (0 = automatic based on resolution).
static SCALE_OVERRIDE: AtomicI32 = AtomicI32::new(0);
static RELAYOUT_PENDING: AtomicBool = AtomicBool::new(false);

/// Automatic uniform UI scale factor in per-mille (1000 = 1.0x at 1280x800).
/// Resolutions smaller than 1280x800 keep 1000 so compact layouts remain intact.
pub fn auto_scale_milli(width: usize, height: usize) -> i32 {
    let sx = (width as i64 * 1000) / BASE_W as i64;
    let sy = (height as i64 * 1000) / BASE_H as i64;
    sx.min(sy).max(1000) as i32
}

/// Active uniform UI scale factor in per-mille (manual override if set,
/// otherwise automatic based on resolution).
pub fn ui_scale_milli(width: usize, height: usize) -> i32 {
    let ov = SCALE_OVERRIDE.load(Ordering::Acquire);
    if ov != 0 {
        ov
    } else {
        auto_scale_milli(width, height)
    }
}

/// Set or clear (`None` = auto) the manual UI scale override (500..=4000).
pub fn set_scale_override(scale_milli: Option<i32>) {
    let v = scale_milli.map(|s| s.clamp(500, 4000)).unwrap_or(0);
    SCALE_OVERRIDE.store(v, Ordering::Release);
}

/// Return the manual UI scale override in per-mille, or `None` for auto.
pub fn scale_override() -> Option<i32> {
    let v = SCALE_OVERRIDE.load(Ordering::Acquire);
    if v != 0 { Some(v) } else { None }
}

/// Request the GUI event loop to recompute layout and repaint at the current
/// resolution (used after changing the UI scale).
pub fn request_relayout() {
    RELAYOUT_PENDING.store(true, Ordering::Release);
}

pub fn take_relayout_request() -> bool {
    RELAYOUT_PENDING.swap(false, Ordering::AcqRel)
}

/// Scale a pixel measurement (designed at 1280x800) by `scale_milli`.
#[inline]
pub fn scale_px(px: i32, scale_milli: i32) -> i32 {
    (((px as i64) * (scale_milli as i64) + 500) / 1000) as i32
}

fn font_scale_for(width: usize, height: usize) -> usize {
    let ov = SCALE_OVERRIDE.load(Ordering::Acquire);
    if ov == 0 && (width < 1024 || height < 600) {
        return 1;
    }
    let ui = if ov != 0 { ov } else { auto_scale_milli(width, height) };
    let min_scale = if ov != 0 { 1 } else { 2 };
    let mut s = ((2 * ui + 500) / 1000).clamp(min_scale, MAX_FONT_SCALE as i32) as usize;
    // Ensure the compact dock always fits with minimum padding and gaps.
    while s > 1 && DOCK_LABEL_CHARS * 8 * s + 200 > width.saturating_sub(16) {
        s -= 1;
    }
    s
}

fn cursor_scale_for(font_scale: usize) -> usize {
    ((font_scale + 1) / 2).clamp(1, MAX_CURSOR_SCALE)
}

/// Current font and cursor integer scales for diagnostics (`scale` command).
pub fn current_scales() -> (usize, usize) {
    if let Some(c) = CONSOLE.try_lock().as_ref().and_then(|g| g.as_ref()) {
        return (c.scale, c.cursor_scale);
    }
    let (w, h) = screen_size();
    let f = font_scale_for(w, h);
    (f, cursor_scale_for(f))
}

#[derive(Clone, Copy)]
struct TerminalSelection {
    anchor_row: usize,
    anchor_col: usize,
    focus_row: usize,
    focus_col: usize,
    dragging: bool,
}

impl TerminalSelection {
    fn bounds(self) -> ((usize, usize), (usize, usize)) {
        let anchor = (self.anchor_row, self.anchor_col);
        let focus = (self.focus_row, self.focus_col);
        if anchor <= focus { (anchor, focus) } else { (focus, anchor) }
    }

    fn contains(self, row: usize, col: usize) -> bool {
        let (start, end) = self.bounds();
        (row, col) >= start && (row, col) <= end
    }
}

/// Software mouse cursor (arrow) bitmap: B = black outline, W = white fill,
/// '.' = transparent.
const CURSOR_W: usize = 12;
const CURSOR_H: usize = 16;
const CURSOR: [&[u8]; CURSOR_H] = [
    b"B...........",
    b"BB..........",
    b"BWB.........",
    b"BWWB........",
    b"BWWWB.......",
    b"BWWWWB......",
    b"BWWWWWB.....",
    b"BWWWWWWB....",
    b"BWWWWWWWB...",
    b"BWWWWWWWWB..",
    b"BWWWWWWWWWB.",
    b"BWWWWWBBBBBB",
    b"BWWBWWB.....",
    b"BWB.BWWB....",
    b"BB..BWWB....",
    b"B....BWWB...",
];

/// Fill `count` consecutive 32bpp pixels using `rep stosd` (much faster than
/// a per-pixel loop, especially under TCG).
#[inline]
pub(crate) fn fill_row(dst: *mut u32, count: usize, color: u32) {
    if count == 0 {
        return;
    }
    unsafe {
        core::arch::asm!(
            "cld",
            "rep stosd",
            inout("rdi") dst => _,
            inout("ecx") count => _,
            inout("eax") color => _,
            options(nostack),
        );
    }
}

/// Copy `count` consecutive 32bpp pixels (source and destination must not
/// overlap; `copy_rect` handles overlap by ordering rows/columns).
#[inline]
pub(crate) fn copy_row(dst: *mut u32, src: *const u32, count: usize) {
    if count == 0 {
        return;
    }
    unsafe {
        core::arch::asm!(
            "cld",
            "rep movsd",
            inout("rdi") dst => _,
            inout("rsi") src => _,
            inout("ecx") count => _,
            options(nostack),
        );
    }
}

pub struct FbConsole {
    base: *mut u8,
    width: usize,
    height: usize,
    stride: usize,
    is_rgb: bool,
    scale: usize,
    cols: usize,
    rows: usize,
    col: usize,
    row: usize,
    fg: u32,
    bg: u32,
    view_x: usize,
    view_y: usize,
    view_w: usize,
    view_h: usize,
    cells: [[u8; MAX_COLS]; MAX_ROWS],
    history: Vec<[u8; MAX_COLS]>,
    history_head: usize,
    history_len: usize,
    scroll_offset: usize,
    selection: Option<TerminalSelection>,
    text_visible: bool,
    cursor_x: usize,
    cursor_y: usize,
    cursor_scale: usize,
    cursor_drawn: bool,
    cursor_bg: Vec<u32>,
    /// Bounding box of pixels written since the last host present
    /// (`x0, y0, x1, y1`; x1/y1 exclusive).
    dirty: Option<(usize, usize, usize, usize)>,
}

// The console exclusively owns the framebuffer; it is only accessed through
// the global Mutex below.
unsafe impl Send for FbConsole {}

impl FbConsole {
    #[inline]
    fn mark_dirty(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        self.dirty = Some(match self.dirty {
            None => (x0, y0, x1, y1),
            Some((dx0, dy0, dx1, dy1)) => {
                (dx0.min(x0), dy0.min(y0), dx1.max(x1), dy1.max(y1))
            }
        });
    }

    fn encode(&self, rgb: u32) -> u32 {
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        if self.is_rgb {
            // GOP PixelFormat::Rgb: little-endian bytes [R, G, B, X].
            (b << 16) | (g << 8) | r
        } else {
            // GOP PixelFormat::Bgr: little-endian bytes [B, G, R, X].
            (r << 16) | (g << 8) | b
        }
    }

    #[inline]
    fn put_pixel(&mut self, x: usize, y: usize, color: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        self.mark_dirty(x, y, x + 1, y + 1);
        unsafe {
            let p = self.base.add((y * self.stride + x) * 4) as *mut u32;
            ptr::write_volatile(p, color);
        }
    }

    #[inline]
    fn get_pixel(&self, x: usize, y: usize) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        unsafe {
            let p = self.base.add((y * self.stride + x) * 4) as *const u32;
            ptr::read_volatile(p)
        }
    }

    #[inline]
    fn blend_pixel_rgb(&mut self, x: usize, y: usize, rgb: u32, alpha: u32) {
        if x >= self.width || y >= self.height || alpha == 0 {
            return;
        }
        if alpha >= 255 {
            let color = self.encode(rgb);
            self.put_pixel(x, y, color);
            return;
        }
        let dst = decode_rgb_with(self.get_pixel(x, y), self.is_rgb);
        let a = alpha.min(255);
        let ia = 255 - a;
        let mut out = 0u32;
        for shift in [16u32, 8, 0] {
            let s = (rgb >> shift) & 0xFF;
            let d = (dst >> shift) & 0xFF;
            let v = (s * a + d * ia + 127) / 255;
            out |= (v & 0xFF) << shift;
        }
        let color = self.encode(out);
        self.put_pixel(x, y, color);
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        if w == 0 || h == 0 {
            return;
        }
        let x0 = x.min(self.width);
        let y0 = y.min(self.height);
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        self.mark_dirty(x0, y0, x1, y1);
        let count = x1 - x0;
        for yy in y0..y1 {
            let row = unsafe { (self.base as *mut u32).add(yy * self.stride + x0) };
            fill_row(row, count, color);
        }
    }

    /// Copy a rectangle of pixels within the framebuffer. Handles overlap by
    /// choosing the safe row/column direction, so the terminal window can be
    /// moved by blitting its pixels instead of repainting it from scratch.
    fn copy_rect(&mut self, sx: usize, sy: usize, dx: usize, dy: usize, w: usize, h: usize) {
        if w == 0 || h == 0 {
            return;
        }
        let base = self.base as *mut u32;
        let x1 = (dx + w).min(self.width);
        let y1 = (dy + h).min(self.height);
        if dx >= x1 || dy >= y1 {
            return;
        }
        self.mark_dirty(dx, dy, x1, y1);
        let stride = self.stride;
        if dy == sy && dx > sx {
            // Same rows, moving right: copy each row backwards.
            for row in 0..h {
                let src = unsafe { base.add((sy + row) * stride + sx) };
                let dst = unsafe { base.add((dy + row) * stride + dx) };
                let mut i = w;
                while i > 0 {
                    i -= 1;
                    unsafe { *dst.add(i) = *src.add(i) };
                }
            }
        } else if dy > sy {
            // Moving down: copy rows bottom-up so the source is not clobbered.
            for row in (0..h).rev() {
                let src = unsafe { base.add((sy + row) * stride + sx) };
                let dst = unsafe { base.add((dy + row) * stride + dx) };
                copy_row(dst, src, w);
            }
        } else {
            for row in 0..h {
                let src = unsafe { base.add((sy + row) * stride + sx) };
                let dst = unsafe { base.add((dy + row) * stride + dx) };
                copy_row(dst, src, w);
            }
        }
    }

    fn fill_rect_rgb(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: u32) {
        let color = self.encode(rgb);
        self.fill_rect(x, y, w, h, color);
    }

    fn clear_screen(&mut self) {
        self.selection = None;
        if self.text_visible {
            self.fill_rect_rgb(self.view_x, self.view_y, self.view_w, self.view_h, self.bg);
        }
        for r in 0..self.rows {
            for c in 0..self.cols {
                self.cells[r][c] = b' ';
            }
        }
        self.col = 0;
        self.row = 0;
        self.history_head = 0;
        self.history_len = 0;
        self.scroll_offset = 0;
        for line in &mut self.history { line.fill(b' '); }
    }

    /// Restore the framebuffer pixels that were covered by the cursor.
    fn erase_cursor(&mut self) {
        if !self.cursor_drawn {
            return;
        }
        let s = self.cursor_scale;
        let cw = CURSOR_W * s;
        let ch = CURSOR_H * s;
        if self.cursor_x + cw <= self.width && self.cursor_y + ch <= self.height {
            self.mark_dirty(
                self.cursor_x,
                self.cursor_y,
                self.cursor_x + cw,
                self.cursor_y + ch,
            );
            let base = self.base as *mut u32;
            for dy in 0..ch {
                let dst = unsafe { base.add((self.cursor_y + dy) * self.stride + self.cursor_x) };
                let src = unsafe { self.cursor_bg.as_ptr().add(dy * cw) };
                copy_row(dst, src, cw);
            }
        } else {
            for dy in 0..ch {
                for dx in 0..cw {
                    let px = self.cursor_bg[dy * cw + dx];
                    self.put_pixel(self.cursor_x + dx, self.cursor_y + dy, px);
                }
            }
        }
        self.cursor_drawn = false;
    }

    /// Save the pixels under the cursor and draw the arrow on top.
    fn draw_cursor(&mut self) {
        let s = self.cursor_scale;
        let cw = CURSOR_W * s;
        let ch = CURSOR_H * s;
        if self.cursor_drawn
            || self.cursor_x + cw > self.width
            || self.cursor_y + ch > self.height
        {
            return;
        }
        let black = self.encode(0x000000);
        let white = self.encode(0xFFFFFF);
        self.mark_dirty(
            self.cursor_x,
            self.cursor_y,
            self.cursor_x + cw,
            self.cursor_y + ch,
        );
        let base = self.base as *mut u32;
        for dy in 0..ch {
            let src_row = CURSOR[dy / s];
            let bg_off = dy * cw;
            let fb_row = unsafe { base.add((self.cursor_y + dy) * self.stride + self.cursor_x) };
            for dx in 0..cw {
                unsafe {
                    let p = fb_row.add(dx);
                    let old = ptr::read_volatile(p);
                    self.cursor_bg[bg_off + dx] = old;
                    match src_row[dx / s] {
                        b'B' => ptr::write_volatile(p, black),
                        b'W' => ptr::write_volatile(p, white),
                        _ => {}
                    }
                }
            }
        }
        self.cursor_drawn = true;
    }

    /// Move the logical cursor position without touching the framebuffer.
    /// Caller controls erase/draw so pixel backup stays consistent.
    fn move_cursor_raw(&mut self, dx: i32, dy: i32) {
        let cw = CURSOR_W * self.cursor_scale;
        let ch = CURSOR_H * self.cursor_scale;
        let max_x = self.width.saturating_sub(cw);
        let max_y = self.height.saturating_sub(ch);
        let nx = ((self.cursor_x as i32).saturating_add(dx)).clamp(0, max_x as i32) as usize;
        let ny = ((self.cursor_y as i32).saturating_add(dy)).clamp(0, max_y as i32) as usize;
        if nx != self.cursor_x || ny != self.cursor_y {
            self.cursor_x = nx;
            self.cursor_y = ny;
            CURSOR_X.store(nx as i32, Ordering::Relaxed);
            CURSOR_Y.store(ny as i32, Ordering::Relaxed);
        }
    }

    /// Move to an absolute pixel position (also discards pending deltas).
    fn set_cursor_raw(&mut self, x: usize, y: usize) {
        let cw = CURSOR_W * self.cursor_scale;
        let ch = CURSOR_H * self.cursor_scale;
        let max_x = self.width.saturating_sub(cw);
        let max_y = self.height.saturating_sub(ch);
        let nx = x.min(max_x);
        let ny = y.min(max_y);
        if nx != self.cursor_x || ny != self.cursor_y {
            self.cursor_x = nx;
            self.cursor_y = ny;
            CURSOR_X.store(nx as i32, Ordering::Relaxed);
            CURSOR_Y.store(ny as i32, Ordering::Relaxed);
        }
    }

    /// Apply queued mouse input (relative deltas and/or absolute position)
    /// to the logical cursor position. Does not touch the framebuffer.
    fn apply_pending(&mut self) {
        let px = PENDING_DX.swap(0, Ordering::Relaxed);
        let py = PENDING_DY.swap(0, Ordering::Relaxed);
        let ax = ABS_X.swap(-1, Ordering::Relaxed);
        let ay = ABS_Y.swap(-1, Ordering::Relaxed);
        if ax >= 0 && ay >= 0 {
            self.set_cursor_raw(ax as usize, ay as usize);
        } else if px != 0 || py != 0 {
            self.move_cursor_raw(px, py);
        }
    }

    /// Run `f` with the software cursor hidden, then redraw it. Pending
    /// mouse input arriving while `f` runs is applied after erasing the
    /// cursor, so text drawn under the arrow is never wiped out later.
    fn with_cursor_hidden(&mut self, f: impl FnOnce(&mut Self)) {
        self.erase_cursor();
        self.apply_pending();
        f(self);
        loop {
            self.draw_cursor();
            let has_pending = PENDING_DX.load(Ordering::Relaxed) != 0
                || PENDING_DY.load(Ordering::Relaxed) != 0
                || ABS_X.load(Ordering::Relaxed) >= 0;
            if !has_pending {
                break;
            }
            self.erase_cursor();
            self.apply_pending();
        }
    }

    #[inline]
    fn cell_origin(&self, col: usize, row: usize) -> (usize, usize) {
        (
            self.view_x + col * 8 * self.scale,
            self.view_y + row * 8 * self.scale,
        )
    }

    /// Draw one glyph at a pixel position. `bg` = None means transparent.
    /// Rows are assembled in a small scratch buffer and copied with one row
    /// copy per scanline, which is much faster than per-pixel volatile stores
    /// (especially under QEMU TCG).
    fn draw_glyph_at(&mut self, x: usize, y: usize, ch: char, fg: u32, bg: Option<u32>) {
        let step = self.scale;
        self.draw_glyph_scaled(x, y, ch, fg, bg, step);
    }

    /// Draw one glyph using an explicit integer scale (1 = 8x8, 2 = 16x16, ...).
    fn draw_glyph_scaled(
        &mut self,
        x: usize,
        y: usize,
        ch: char,
        fg: u32,
        bg: Option<u32>,
        step: usize,
    ) {
        let glyph = font8x8::BASIC_FONTS.get(ch).unwrap_or([0u8; 8]);
        if x >= self.width || y >= self.height {
            return;
        }
        let gw = 8 * step;
        let gh = 8 * step;
        self.mark_dirty(x, y, (x + gw).min(self.width), (y + gh).min(self.height));
        if step <= MAX_FONT_SCALE {
            let mut rowbuf = [0u32; 8 * MAX_FONT_SCALE];
            let clip_w = (x + gw).min(self.width) - x;
            match bg {
                Some(bg) => {
                    for (r, &bits) in glyph.iter().enumerate() {
                        let py0 = y + r * step;
                        if py0 >= self.height {
                            break;
                        }
                        for bit in 0..8 {
                            let c = if bits & (1 << bit) != 0 { fg } else { bg };
                            for k in 0..step {
                                rowbuf[bit * step + k] = c;
                            }
                        }
                        let py1 = (py0 + step).min(self.height);
                        for yy in py0..py1 {
                            let dst = unsafe {
                                (self.base as *mut u32).add(yy * self.stride + x)
                            };
                            copy_row(dst, rowbuf.as_ptr(), clip_w);
                        }
                    }
                }
                None => {
                    for (r, &bits) in glyph.iter().enumerate() {
                        let py0 = y + r * step;
                        if py0 >= self.height {
                            break;
                        }
                        let py1 = (py0 + step).min(self.height);
                        let mut bit = 0;
                        while bit < 8 {
                            if bits & (1 << bit) == 0 {
                                bit += 1;
                                continue;
                            }
                            let start = bit;
                            while bit < 8 && bits & (1 << bit) != 0 {
                                bit += 1;
                            }
                            let px0 = x + start * step;
                            if px0 >= self.width {
                                break;
                            }
                            let px1 = (x + bit * step).min(self.width);
                            for yy in py0..py1 {
                                let dst = unsafe {
                                    (self.base as *mut u32).add(yy * self.stride + px0)
                                };
                                fill_row(dst, px1 - px0, fg);
                            }
                        }
                    }
                }
            }
            return;
        }
        // Large-scale fallback (not used by the current 1x/2x UI scalers).
        for (r, bits) in glyph.iter().enumerate() {
            let py0 = y + r * step;
            if py0 >= self.height {
                break;
            }
            for bit in 0..8 {
                let on = bits & (1 << bit) != 0;
                let color = if on {
                    fg
                } else {
                    match bg {
                        Some(c) => c,
                        None => continue,
                    }
                };
                let px0 = x + bit * step;
                if px0 >= self.width {
                    break;
                }
                let px1 = (px0 + step).min(self.width);
                let py1 = (py0 + step).min(self.height);
                for yy in py0..py1 {
                    let row = unsafe { (self.base as *mut u32).add(yy * self.stride) };
                    for xx in px0..px1 {
                        unsafe { ptr::write_volatile(row.add(xx), color) };
                    }
                }
            }
        }
    }

    fn draw_cell(&mut self, col: usize, row: usize) {
        if !self.text_visible || self.scroll_offset > 0 || col >= self.cols || row >= self.rows {
            return;
        }
        let (x, y) = self.cell_origin(col, row);
        let ch = self.cells[row][col] as char;
        let fg = self.encode(self.fg);
        let bg = self.encode(self.bg);
        // Draw background and glyph in a single pass. Never clear the cell
        // first: without double buffering that would be visible as a blink.
        self.draw_glyph_at(x, y, ch, fg, Some(bg));
    }

    /// Repaint the whole console viewport from the character grid. Each cell
    /// is painted opaquely in one pass, so there is no blank intermediate
    /// frame (the old content is overwritten cell by cell).
    fn render_all(&mut self) {
        if !self.text_visible {
            return;
        }
        let fg = self.encode(self.fg);
        let bg = self.encode(self.bg);
        for r in 0..self.rows {
            let line = self.line_for_view(r);
            for c in 0..self.cols {
                let ch = line[c] as char;
                let (x, y) = self.cell_origin(c, r);
                let cell_bg = if self.selection.map_or(false, |s| s.contains(r, c)) {
                    self.encode(SELECTION_BG)
                } else {
                    bg
                };
                self.draw_glyph_at(x, y, ch, fg, Some(cell_bg));
            }
        }
    }

    fn draw_row(&mut self, row: usize) {
        if !self.text_visible || row >= self.rows {
            return;
        }
        let fg = self.encode(self.fg);
        let bg = self.encode(self.bg);
        let line = self.line_for_view(row);
        for c in 0..self.cols {
            let ch = line[c] as char;
            let (x, y) = self.cell_origin(c, row);
            let cell_bg = if self.selection.map_or(false, |s| s.contains(row, c)) {
                self.encode(SELECTION_BG)
            } else {
                bg
            };
            self.draw_glyph_at(x, y, ch, fg, Some(cell_bg));
        }
    }

    fn clear_selection(&mut self) {
        if self.selection.take().is_some() {
            self.render_all();
        }
    }

    fn line_for_view(&self, row: usize) -> [u8; MAX_COLS] {
        let total = self.history_len + self.rows;
        let start = total.saturating_sub(self.rows.saturating_add(self.scroll_offset));
        let logical = start.saturating_add(row);
        if logical < self.history_len {
            let oldest = (self.history_head + HISTORY_LINES - self.history_len) % HISTORY_LINES;
            self.history[(oldest + logical) % HISTORY_LINES]
        } else {
            let screen_row = logical.saturating_sub(self.history_len).min(self.rows.saturating_sub(1));
            self.cells[screen_row]
        }
    }

    fn cell_at_pixel(&self, x: i32, y: i32, clamp: bool) -> Option<(usize, usize)> {
        let cell = 8 * self.scale;
        let grid_w = self.cols * cell;
        let grid_h = self.rows * cell;
        if grid_w == 0 || grid_h == 0 {
            return None;
        }
        let (px, py) = if clamp {
            (
                (x.max(0) as usize).clamp(self.view_x, self.view_x + grid_w - 1),
                (y.max(0) as usize).clamp(self.view_y, self.view_y + grid_h - 1),
            )
        } else {
            if x < self.view_x as i32
                || y < self.view_y as i32
                || x as usize >= self.view_x + grid_w
                || y as usize >= self.view_y + grid_h
            {
                return None;
            }
            (x as usize, y as usize)
        };
        Some(((py - self.view_y) / cell, (px - self.view_x) / cell))
    }

    fn redraw_selection_delta(&mut self, old: Option<TerminalSelection>, new: Option<TerminalSelection>) {
        if !self.text_visible {
            return;
        }
        let fg = self.encode(self.fg);
        let normal_bg = self.encode(self.bg);
        let selected_bg = self.encode(SELECTION_BG);
        for row in 0..self.rows {
            let line = self.line_for_view(row);
            for col in 0..self.cols {
                let was_selected = old.map_or(false, |selection| selection.contains(row, col));
                let is_selected = new.map_or(false, |selection| selection.contains(row, col));
                if was_selected != is_selected {
                    let (x, y) = self.cell_origin(col, row);
                    self.draw_glyph_at(
                        x,
                        y,
                        line[col] as char,
                        fg,
                        Some(if is_selected { selected_bg } else { normal_bg }),
                    );
                }
            }
        }
    }

    /// Set the rectangle the text console renders into. Keeping the same
    /// character geometry (cols/rows) preserves the text grid, so dragging
    /// the terminal window does not lose scrollback.
    fn set_viewport(&mut self, x: usize, y: usize, w: usize, h: usize) {
        let x = x.min(self.width.saturating_sub(1));
        let y = y.min(self.height.saturating_sub(1));
        let w = w.min(self.width - x).max(1);
        let h = h.min(self.height - y).max(1);
        let cols = (w / (8 * self.scale)).max(1).min(MAX_COLS);
        let rows = (h / (8 * self.scale)).max(1).min(MAX_ROWS);
        let old_cols = self.cols;
        let old_rows = self.rows;
        let geometry_changed = cols != self.cols || rows != self.rows;
        self.view_x = x;
        self.view_y = y;
        self.view_w = w;
        self.view_h = h;
        self.cols = cols;
        self.rows = rows;
        self.selection = None;
        if geometry_changed {
            // Keep the overlapping visible text (and scrollback) when the
            // window is maximized, restored or resized; only the newly
            // exposed rows/columns start blank.
            for r in 0..MAX_ROWS {
                for c in 0..MAX_COLS {
                    if r >= rows || c >= cols || r >= old_rows || c >= old_cols {
                        self.cells[r][c] = b' ';
                    }
                }
            }
            if self.row >= rows {
                self.row = rows - 1;
            }
            if self.col >= cols {
                self.col = cols - 1;
            }
            self.scroll_offset = 0;
        }
    }

    fn scroll_up(&mut self) {
        if self.rows <= 1 {
            return;
        }
        self.history[self.history_head] = self.cells[0];
        self.history_head = (self.history_head + 1) % HISTORY_LINES;
        self.history_len = (self.history_len + 1).min(HISTORY_LINES);
        if self.scroll_offset > 0 {
            self.scroll_offset = (self.scroll_offset + 1).min(self.history_len);
        }
        for r in 1..self.rows {
            self.cells[r - 1] = self.cells[r];
        }
        for c in 0..MAX_COLS {
            self.cells[self.rows - 1][c] = b' ';
        }
        if !self.text_visible {
            return;
        }
        if self.scroll_offset > 0 {
            self.render_all();
            return;
        }
        // Scroll the pixels that are already on screen up by one text row,
        // then only paint the newly exposed bottom row. This avoids wiping
        // and redrawing the whole terminal window on every scroll.
        let cell = 8 * self.scale;
        let grid_w = self.cols * cell;
        let grid_h = self.rows * cell;
        if grid_h > cell {
            self.copy_rect(
                self.view_x,
                self.view_y + cell,
                self.view_x,
                self.view_y,
                grid_w,
                grid_h - cell,
            );
        }
        self.draw_row(self.rows - 1);
    }

    fn newline(&mut self) {
        if self.row + 1 >= self.rows {
            self.scroll_up();
            self.row = self.rows - 1;
        } else {
            self.row += 1;
        }
        self.col = 0;
    }

    fn put_char(&mut self, ch: char) {
        self.clear_selection();
        match ch {
            '\n' => self.newline(),
            '\r' => self.col = 0,
            '\x08' => {
                // Move back one cell, crossing a soft-wrapped line boundary
                // if necessary, and erase the character there.
                if self.col > 0 {
                    self.col -= 1;
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.cols - 1;
                } else {
                    return;
                }
                self.cells[self.row][self.col] = b' ';
                self.draw_cell(self.col, self.row);
            }
            c if (c as u32) >= 0x20 => {
                if self.col >= self.cols {
                    self.newline();
                }
                let b = if (c as u32) < 0x80 { c as u8 } else { b'?' };
                self.cells[self.row][self.col] = b;
                self.draw_cell(self.col, self.row);
                self.col += 1;
                if self.col >= self.cols {
                    self.newline();
                }
            }
            _ => {}
        }
        DIRTY.store(true, Ordering::Relaxed);
    }
}

impl fmt::Write for FbConsole {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            self.put_char(ch);
        }
        Ok(())
    }
}

static CONSOLE: Mutex<Option<FbConsole>> = Mutex::new(None);
static TERMINAL_CLIPBOARD: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Move the terminal viewport through its scrollback. Positive values show
/// older output; negative values move back toward the live prompt.
pub fn scroll_console(lines: i32) {
    let mut guard = CONSOLE.lock();
    if let Some(console) = guard.as_mut() {
        console.with_cursor_hidden(|c| {
            let old = c.scroll_offset;
            if lines > 0 {
                c.scroll_offset = c.scroll_offset.saturating_add(lines as usize).min(c.history_len);
            } else {
                c.scroll_offset = c.scroll_offset.saturating_sub(lines.unsigned_abs() as usize);
            }
            if old != c.scroll_offset {
                c.clear_selection();
                c.render_all();
            }
        });
    }
}

/// Return the terminal viewport to the newest output before accepting input.
pub fn scroll_to_bottom() {
    let mut guard = CONSOLE.lock();
    if let Some(console) = guard.as_mut() {
        console.with_cursor_hidden(|c| {
            c.clear_selection();
            if c.scroll_offset != 0 {
                c.scroll_offset = 0;
                c.render_all();
            }
        });
    }
}

/// Begin selecting terminal cells at a framebuffer pixel position.
pub fn terminal_selection_start(x: i32, y: i32) -> bool {
    let mut guard = CONSOLE.lock();
    let Some(console) = guard.as_mut() else {
        return false;
    };
    let Some((row, col)) = console.cell_at_pixel(x, y, false) else {
        return false;
    };
    console.with_cursor_hidden(|c| {
        let old = c.selection;
        let new = Some(TerminalSelection {
            anchor_row: row,
            anchor_col: col,
            focus_row: row,
            focus_col: col,
            dragging: true,
        });
        c.selection = new;
        c.redraw_selection_delta(old, new);
    });
    true
}

/// Extend or shrink the active selection while the left mouse button is held.
pub fn terminal_selection_update(x: i32, y: i32) {
    let mut guard = CONSOLE.lock();
    let Some(console) = guard.as_mut() else {
        return;
    };
    let Some((row, col)) = console.cell_at_pixel(x, y, true) else {
        return;
    };
    console.with_cursor_hidden(|c| {
        let Some(mut selection) = c.selection else {
            return;
        };
        if !selection.dragging || (selection.focus_row, selection.focus_col) == (row, col) {
            return;
        }
        let old = Some(selection);
        selection.focus_row = row;
        selection.focus_col = col;
        let new = Some(selection);
        c.selection = new;
        c.redraw_selection_delta(old, new);
    });
}

/// Finish the current selection without clearing its highlight.
pub fn terminal_selection_end() {
    if let Some(console) = CONSOLE.lock().as_mut() {
        if let Some(mut selection) = console.selection {
            selection.dragging = false;
            console.selection = Some(selection);
        }
    }
}

/// Copy the selected terminal cells into the OS's internal clipboard and
/// persist them under `/config/<username>/clipboard`.
pub fn terminal_copy_selection() -> bool {
    let copied = {
        let guard = CONSOLE.lock();
        let Some(console) = guard.as_ref() else {
            return false;
        };
        let Some(selection) = console.selection else {
            return false;
        };
        let (start, end) = selection.bounds();
        let mut copied = Vec::new();
        for row in start.0..=end.0 {
            if row >= console.rows {
                break;
            }
            let line = console.line_for_view(row);
            let from = if row == start.0 { start.1 } else { 0 };
            let to = if row == end.0 {
                end.1.saturating_add(1).min(console.cols)
            } else {
                console.cols
            };
            let mut trimmed_to = to;
            while trimmed_to > from && line[trimmed_to - 1] == b' ' {
                trimmed_to -= 1;
            }
            copied.extend_from_slice(&line[from..trimmed_to]);
            if row < end.0 {
                copied.push(b'\n');
            }
            if copied.len() >= MAX_COLS * MAX_ROWS {
                break;
            }
        }
        copied
    };
    crate::config::save_clipboard(&copied);
    *TERMINAL_CLIPBOARD.lock() = copied;
    true
}

/// Load the active user's saved clipboard from `/config/<username>/clipboard`.
pub fn load_clipboard() {
    let data = crate::config::load_clipboard().unwrap_or_default();
    *TERMINAL_CLIPBOARD.lock() = data;
}

/// Return a copy of the internal terminal clipboard for shell input.
pub fn terminal_paste() -> Vec<u8> {
    TERMINAL_CLIPBOARD.lock().clone()
}

/// Pending relative mouse delta, queued by the IRQ12 handler so it never
/// blocks on (or deadlocks with) the console lock held by normal printing.
static PENDING_DX: AtomicI32 = AtomicI32::new(0);
static PENDING_DY: AtomicI32 = AtomicI32::new(0);

/// Latest absolute cursor position (pixels), or -1 if none is queued.
static ABS_X: AtomicI32 = AtomicI32::new(-1);
static ABS_Y: AtomicI32 = AtomicI32::new(-1);

/// Published software cursor position, readable without taking the console
/// lock (so `info` still reports it while the mouse IRQ is busy drawing).
static CURSOR_X: AtomicI32 = AtomicI32::new(0);
static CURSOR_Y: AtomicI32 = AtomicI32::new(0);
static IS_RGB: AtomicBool = AtomicBool::new(false);
static SCREEN_W: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static SCREEN_H: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Encode a 0xRRGGBB colour for a specific framebuffer pixel format. Used by
/// off-screen app buffers so they can be blitted with a plain row copy.
#[inline(always)]
pub fn encode_rgb_with(rgb: u32, is_rgb: bool) -> u32 {
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    if is_rgb {
        (b << 16) | (g << 8) | r
    } else {
        (r << 16) | (g << 8) | b
    }
}

/// Encode a 0xRRGGBB colour for the active framebuffer pixel format.
#[inline]
pub fn encode_rgb(rgb: u32) -> u32 {
    encode_rgb_with(rgb, IS_RGB.load(Ordering::Relaxed))
}

/// True when the framebuffer layout is RGBX (rather than BGRX).
#[inline]
pub fn is_rgb() -> bool {
    IS_RGB.load(Ordering::Relaxed)
}

/// Decode an encoded pixel with a pre-read framebuffer format flag, so tight
/// loops (e.g. BMP export) do not reload the atomic on every pixel.
#[inline(always)]
pub fn decode_rgb_with(px: u32, is_rgb: bool) -> u32 {
    if is_rgb {
        let r = px & 0xFF;
        let g = (px >> 8) & 0xFF;
        let b = (px >> 16) & 0xFF;
        (r << 16) | (g << 8) | b
    } else {
        px & 0x00FF_FFFF
    }
}

/// Decode an encoded framebuffer pixel back to 0xRRGGBB.
#[inline]
#[allow(dead_code)]
pub fn decode_rgb(px: u32) -> u32 {
    decode_rgb_with(px, is_rgb())
}

/// Set when console text changed and the GUI should repaint.
static DIRTY: AtomicBool = AtomicBool::new(false);

/// Present the framebuffer to the host if anything was drawn since the last
/// call (used by the VMware SVGA backend, which requires explicit updates).
/// Only the bounding box of modified pixels is sent, keeping mouse/text
/// updates fast even at 4K/5K resolutions.
pub fn present_if_dirty() -> bool {
    let rect = {
        let mut guard = CONSOLE.lock();
        let Some(c) = guard.as_mut() else {
            return false;
        };
        let Some((x0, y0, x1, y1)) = c.dirty.take() else {
            return false;
        };
        if x0 >= x1 || y0 >= y1 {
            return false;
        }
        (
            x0 as u32,
            y0 as u32,
            (x1 - x0) as u32,
            (y1 - y0) as u32,
        )
    };
    let (x, y, w, h) = rect;
    if crate::display::present_rect(x, y, w, h) {
        true
    } else {
        // FIFO busy/full or host not ready: keep the region for the next
        // event-loop iteration so the update is not lost.
        let mut guard = CONSOLE.lock();
        if let Some(c) = guard.as_mut() {
            c.mark_dirty(x as usize, y as usize, (x + w) as usize, (y + h) as usize);
        }
        false
    }
}

/// Take over the UEFI GOP linear framebuffer (32bpp RGBX or BGRX).
pub fn init(base: usize, width: usize, height: usize, stride: usize, is_rgb: bool) {
    let scale = font_scale_for(width, height);
    let cursor_scale = cursor_scale_for(scale);
    let cursor_w = CURSOR_W * cursor_scale;
    let cursor_h = CURSOR_H * cursor_scale;
    let cols = (width / (8 * scale)).max(1).min(MAX_COLS);
    let rows = (height / (8 * scale)).max(1).min(MAX_ROWS);
    let mut console = FbConsole {
        base: base as *mut u8,
        width,
        height,
        stride,
        is_rgb,
        scale,
        cols,
        rows,
        col: 0,
        row: 0,
        fg: COLOR_FG,
        bg: COLOR_BG,
        view_x: 0,
        view_y: 0,
        view_w: width,
        view_h: height,
        cells: [[b' '; MAX_COLS]; MAX_ROWS],
        history: alloc::vec![[b' '; MAX_COLS]; HISTORY_LINES],
        history_head: 0,
        history_len: 0,
        scroll_offset: 0,
        selection: None,
        text_visible: true,
        cursor_x: (width.saturating_sub(cursor_w)) / 2,
        cursor_y: (height.saturating_sub(cursor_h)) / 2,
        cursor_scale,
        cursor_drawn: false,
        cursor_bg: alloc::vec![0; cursor_w * cursor_h],
        dirty: None,
    };
    IS_RGB.store(is_rgb, Ordering::Relaxed);
    SCREEN_W.store(width, Ordering::Relaxed);
    SCREEN_H.store(height, Ordering::Relaxed);
    console.clear_screen();
    console.draw_cursor();
    CURSOR_X.store(console.cursor_x as i32, Ordering::Relaxed);
    CURSOR_Y.store(console.cursor_y as i32, Ordering::Relaxed);
    *CONSOLE.lock() = Some(console);
}

/// Framebuffer dimensions without taking the console lock (safe in IRQ).
pub fn screen_size() -> (usize, usize) {
    (
        SCREEN_W.load(Ordering::Relaxed),
        SCREEN_H.load(Ordering::Relaxed),
    )
}

/// Reconfigure the console after the video mode was switched at runtime.
/// The framebuffer base, geometry, stride and pixel format may all change
/// (for example a GOP mode switch).  The character grid is cleared and the
/// GUI repaints the whole desktop into the new framebuffer.
pub fn resize_mode(mode: &crate::display::DisplayMode) -> bool {
    let width = mode.width;
    let height = mode.height;
    if width < 320 || height < 200 || mode.stride < width {
        return false;
    }
    let scale = font_scale_for(width, height);
    let cursor_scale = cursor_scale_for(scale);
    let cursor_w = CURSOR_W * cursor_scale;
    let cursor_h = CURSOR_H * cursor_scale;
    let cols = (width / (8 * scale)).max(1).min(MAX_COLS);
    let rows = (height / (8 * scale)).max(1).min(MAX_ROWS);
    let mut guard = CONSOLE.lock();
    let Some(c) = guard.as_mut() else {
        return false;
    };
    c.base = mode.base as *mut u8;
    c.width = width;
    c.height = height;
    c.stride = mode.stride;
    c.is_rgb = mode.is_rgb;
    c.scale = scale;
    c.cols = cols;
    c.rows = rows;
    c.col = 0;
    c.row = 0;
    c.view_x = 0;
    c.view_y = 0;
    c.view_w = width;
    c.view_h = height;
    for r in 0..MAX_ROWS {
        for col in 0..MAX_COLS {
            c.cells[r][col] = b' ';
        }
    }
    c.history_head = 0;
    c.history_len = 0;
    c.scroll_offset = 0;
    c.selection = None;
    c.text_visible = false;
    c.cursor_scale = cursor_scale;
    c.cursor_bg.resize(cursor_w * cursor_h, 0);
    c.cursor_drawn = false;
    c.dirty = None;
    let cx = width.saturating_sub(cursor_w) / 2;
    let cy = height.saturating_sub(cursor_h) / 2;
    c.cursor_x = cx;
    c.cursor_y = cy;
    IS_RGB.store(mode.is_rgb, Ordering::Relaxed);
    SCREEN_W.store(width, Ordering::Relaxed);
    SCREEN_H.store(height, Ordering::Relaxed);
    CURSOR_X.store(cx as i32, Ordering::Relaxed);
    CURSOR_Y.store(cy as i32, Ordering::Relaxed);
    true
}

/// Recompute font and cursor scales for the active framebuffer without
/// changing the display mode (called after a `scale` command).
pub fn rescale_current() {
    let mut guard = CONSOLE.lock();
    let Some(c) = guard.as_mut() else {
        return;
    };
    let scale = font_scale_for(c.width, c.height);
    let cursor_scale = cursor_scale_for(scale);
    let cursor_w = CURSOR_W * cursor_scale;
    let cursor_h = CURSOR_H * cursor_scale;
    c.scale = scale;
    c.cols = (c.width / (8 * scale)).max(1).min(MAX_COLS);
    c.rows = (c.height / (8 * scale)).max(1).min(MAX_ROWS);
    c.col = 0;
    c.row = 0;
    c.view_x = 0;
    c.view_y = 0;
    c.view_w = c.width;
    c.view_h = c.height;
    for r in 0..MAX_ROWS {
        for col in 0..MAX_COLS {
            c.cells[r][col] = b' ';
        }
    }
    c.history_head = 0;
    c.history_len = 0;
    c.scroll_offset = 0;
    c.selection = None;
    c.text_visible = false;
    c.cursor_scale = cursor_scale;
    c.cursor_bg.resize(cursor_w * cursor_h, 0);
    c.cursor_drawn = false;
    c.cursor_x = c.cursor_x.min(c.width.saturating_sub(cursor_w));
    c.cursor_y = c.cursor_y.min(c.height.saturating_sub(cursor_h));
    CURSOR_X.store(c.cursor_x as i32, Ordering::Relaxed);
    CURSOR_Y.store(c.cursor_y as i32, Ordering::Relaxed);
}

/// Width/height of one character cell (pixels).
pub fn cell_size() -> (usize, usize) {
    if let Some(mut guard) = CONSOLE.try_lock() {
        if let Some(c) = guard.as_mut() {
            return (8 * c.scale, 8 * c.scale);
        }
    }
    (16, 16)
}

#[allow(dead_code)] // for the fb_print!/fb_println! macros
pub fn print(args: fmt::Arguments) {
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.with_cursor_hidden(|c| {
            let _ = fmt::Write::write_fmt(c, args);
        });
    }
}

/// Write an already-formatted string to the framebuffer console.
pub fn print_str(s: &str) {
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.with_cursor_hidden(|c| {
            let _ = fmt::Write::write_str(c, s);
        });
    }
}

/// Best-effort print that never blocks (safe from panic/exception handlers
/// that might have interrupted a locked console).
pub fn try_print(args: fmt::Arguments) -> bool {
    if let Some(mut guard) = CONSOLE.try_lock() {
        if let Some(console) = guard.as_mut() {
            console.with_cursor_hidden(|c| {
                let _ = fmt::Write::write_fmt(c, args);
            });
            return true;
        }
    }
    false
}

pub fn clear() {
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.with_cursor_hidden(|c| c.clear_screen());
    }
}

/// Move the software mouse cursor by a relative delta (screen pixels).
/// Safe to call from an interrupt handler: if the console is busy the
/// movement is queued and applied by the next print or mouse event.
pub fn move_cursor(dx: i32, dy: i32) {
    PENDING_DX.fetch_add(dx, Ordering::Relaxed);
    PENDING_DY.fetch_add(dy, Ordering::Relaxed);
    if let Some(mut guard) = CONSOLE.try_lock() {
        if let Some(console) = guard.as_mut() {
            console.erase_cursor();
            console.apply_pending();
            console.draw_cursor();
        }
    }
}

/// Move the software cursor to an absolute framebuffer pixel position
/// (used by the absolute vmmouse device). Coalesces: the latest requested
/// position wins, and if the console is busy the next output applies it.
pub fn move_cursor_abs(x: usize, y: usize) {
    ABS_X.store(x as i32, Ordering::Relaxed);
    ABS_Y.store(y as i32, Ordering::Relaxed);
    if let Some(mut guard) = CONSOLE.try_lock() {
        if let Some(console) = guard.as_mut() {
            console.erase_cursor();
            console.apply_pending();
            console.draw_cursor();
        }
    }
}

/// Current cursor position (x, y) in screen pixels.
pub fn cursor_pos() -> Option<(usize, usize)> {
    // Flush only when a move is queued. The event loop polls this every
    // iteration; unconditionally erasing/redrawing the cursor used to dirty
    // its rectangle and trigger host presents even while completely idle.
    let pending = ABS_X.load(Ordering::Relaxed) >= 0
        || PENDING_DX.load(Ordering::Relaxed) != 0
        || PENDING_DY.load(Ordering::Relaxed) != 0;
    if pending {
        if let Some(mut guard) = CONSOLE.try_lock() {
            if let Some(console) = guard.as_mut() {
                console.erase_cursor();
                console.apply_pending();
                console.draw_cursor();
            }
        }
    }
    Some((
        CURSOR_X.load(Ordering::Relaxed) as usize,
        CURSOR_Y.load(Ordering::Relaxed) as usize,
    ))
}

/// True if console text changed since the last call.
pub fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::Relaxed)
}

pub struct FbInfo {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub cols: usize,
    pub rows: usize,
    pub format: &'static str,
}

pub fn info() -> Option<FbInfo> {
    CONSOLE.lock().as_ref().map(|c| FbInfo {
        width: c.width,
        height: c.height,
        stride: c.stride,
        cols: c.cols,
        rows: c.rows,
        format: if c.is_rgb {
            "UEFI GOP 32bpp RGBX"
        } else {
            "UEFI GOP 32bpp BGRX"
        },
    })
}

/// Drawing context for the GUI: holds the console lock, keeps the software
/// cursor hidden while widgets are painted, and redraws it on drop.
pub struct Frame {
    guard: MutexGuard<'static, Option<FbConsole>>,
}

#[inline]
pub(crate) fn lerp_rgb(a: u32, b: u32, num: i32, den: i32) -> u32 {
    let t = num.clamp(0, den.max(1)).max(0) as u64;
    let d = den.max(1) as u64;
    let mut out = 0u32;
    for shift in [16u32, 8, 0] {
        let ca = ((a >> shift) & 0xFF) as u64;
        let cb = ((b >> shift) & 0xFF) as u64;
        let c = (ca * (d - t) + cb * t) / d;
        out |= ((c & 0xFF) as u32) << shift;
    }
    out
}

/// 4x4 supersampled coverage (0..=16) of a pixel inside the quarter-disc of
/// radius `r`; `px`/`py` are distances in pixels from the corner edges.
pub(crate) fn round_coverage(px: i32, py: i32, r: i32) -> u32 {
    if r <= 0 {
        return 16;
    }
    let c = r * 4;
    let r2 = c * c;
    let mut hits = 0u32;
    for &sy in &[2, 6, 10, 14] {
        let dy = c - (py * 4 + sy);
        let dy2 = dy * dy;
        if dy2 > r2 {
            continue;
        }
        for &sx in &[2, 6, 10, 14] {
            let dx = c - (px * 4 + sx);
            if dx * dx + dy2 <= r2 {
                hits += 1;
            }
        }
    }
    hits
}

/// Horizontal span `(left, right)` of row `ry` in a rounded rectangle.
pub(crate) fn round_span(w: i32, h: i32, r: i32, ry: i32) -> (i32, i32) {
    let r = r.max(0).min(w / 2).min(h / 2);
    if r <= 1 || (ry >= r && ry < h - r) {
        return (0, w);
    }
    let yy = if ry < r { ry } else { h - 1 - ry };
    let dy2 = 2 * r - (2 * yy + 1);
    let rr = 4 * r * r;
    let mut inset = 0;
    while inset < r {
        let dx2 = 2 * r - (2 * inset + 1);
        if dx2 * dx2 + dy2 * dy2 <= rr {
            break;
        }
        inset += 1;
    }
    (inset, w - inset)
}

fn fill_clipped(c: &mut FbConsole, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(c.width as i32);
    let y1 = (y + h).min(c.height as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    c.fill_rect_rgb(
        x0 as usize,
        y0 as usize,
        (x1 - x0) as usize,
        (y1 - y0) as usize,
        rgb,
    );
}

impl Frame {
    fn console(&mut self) -> Option<&mut FbConsole> {
        self.guard.as_mut()
    }

    /// Fill a rectangle with a 0xRRGGBB colour.
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        if let Some(c) = self.console() {
            let x = x.max(0) as usize;
            let y = y.max(0) as usize;
            let x2 = (x as i32 + w).min(c.width as i32).max(0) as usize;
            let y2 = (y as i32 + h).min(c.height as i32).max(0) as usize;
            c.fill_rect_rgb(x, y, x2.saturating_sub(x), y2.saturating_sub(y), rgb);
        }
    }

    /// Anti-aliased rounded rectangle filled with one colour.
    pub fn round_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, rgb: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = r.max(0).min(w / 2).min(h / 2);
        if r <= 1 {
            self.rect(x, y, w, h, rgb);
            return;
        }
        let Some(c) = self.console() else { return; };
        let cw = w - 2 * r;
        for ry in 0..h {
            let yy = y + ry;
            if yy < 0 || yy >= c.height as i32 {
                continue;
            }
            let top = ry < r;
            let bottom = ry >= h - r;
            if !top && !bottom {
                fill_clipped(c, x, yy, w, 1, rgb);
                continue;
            }
            if cw > 0 {
                fill_clipped(c, x + r, yy, cw, 1, rgb);
            }
            let py = if top { ry } else { h - 1 - ry };
            for px in 0..r {
                let cov = round_coverage(px, py, r);
                if cov == 0 {
                    continue;
                }
                let alpha = (cov * 255 + 8) / 16;
                let lx = x + px;
                if lx >= 0 && lx < c.width as i32 {
                    if cov >= 16 {
                        let col = c.encode(rgb);
                        c.put_pixel(lx as usize, yy as usize, col);
                    } else {
                        c.blend_pixel_rgb(lx as usize, yy as usize, rgb, alpha);
                    }
                }
                let rx = x + w - 1 - px;
                if rx >= 0 && rx < c.width as i32 {
                    if cov >= 16 {
                        let col = c.encode(rgb);
                        c.put_pixel(rx as usize, yy as usize, col);
                    } else {
                        c.blend_pixel_rgb(rx as usize, yy as usize, rgb, alpha);
                    }
                }
            }
        }
    }

    /// Anti-aliased rounded rectangle with a vertical colour gradient.
    pub fn round_rect_gradient(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: i32,
        top: u32,
        bottom: u32,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = r.max(0).min(w / 2).min(h / 2);
        if r <= 1 {
            self.round_rect(x, y, w, h, r, top);
            return;
        }
        let Some(c) = self.console() else { return; };
        let cw = w - 2 * r;
        let den = (h - 1).max(1);
        for ry in 0..h {
            let yy = y + ry;
            if yy < 0 || yy >= c.height as i32 {
                continue;
            }
            let rgb = lerp_rgb(top, bottom, ry, den);
            let top_row = ry < r;
            let bottom_row = ry >= h - r;
            if !top_row && !bottom_row {
                fill_clipped(c, x, yy, w, 1, rgb);
                continue;
            }
            if cw > 0 {
                fill_clipped(c, x + r, yy, cw, 1, rgb);
            }
            let py = if top_row { ry } else { h - 1 - ry };
            for px in 0..r {
                let cov = round_coverage(px, py, r);
                if cov == 0 {
                    continue;
                }
                let alpha = (cov * 255 + 8) / 16;
                let lx = x + px;
                if lx >= 0 && lx < c.width as i32 {
                    if cov >= 16 {
                        let col = c.encode(rgb);
                        c.put_pixel(lx as usize, yy as usize, col);
                    } else {
                        c.blend_pixel_rgb(lx as usize, yy as usize, rgb, alpha);
                    }
                }
                let rx = x + w - 1 - px;
                if rx >= 0 && rx < c.width as i32 {
                    if cov >= 16 {
                        let col = c.encode(rgb);
                        c.put_pixel(rx as usize, yy as usize, col);
                    } else {
                        c.blend_pixel_rgb(rx as usize, yy as usize, rgb, alpha);
                    }
                }
            }
        }
    }

    /// Rounded outline of thickness `t` (interior left untouched).
    pub fn round_outline(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, t: i32, rgb: u32) {
        if w <= 0 || h <= 0 || t <= 0 {
            return;
        }
        let r = r.max(0).min(w / 2).min(h / 2);
        let t = t.min(w / 2).min(h / 2).max(1);
        let Some(c) = self.console() else { return; };
        let iw = w - 2 * t;
        let ih = h - 2 * t;
        let ir = (r - t).max(0);
        for ry in 0..h {
            let yy = y + ry;
            if yy < 0 || yy >= c.height as i32 {
                continue;
            }
            let (ox0, ox1) = round_span(w, h, r, ry);
            if ry >= t && ry < h - t && iw > 0 && ih > 0 {
                let (ix0, ix1) = round_span(iw, ih, ir, ry - t);
                let ix0 = ix0 + t;
                let ix1 = ix1 + t;
                if ix0 > ox0 {
                    fill_clipped(c, x + ox0, yy, ix0 - ox0, 1, rgb);
                }
                if ox1 > ix1 {
                    fill_clipped(c, x + ix1, yy, ox1 - ix1, 1, rgb);
                }
            } else {
                fill_clipped(c, x + ox0, yy, ox1 - ox0, 1, rgb);
            }
        }
    }

    /// 1px (or `t`px) outline.
    pub fn outline(&mut self, x: i32, y: i32, w: i32, h: i32, t: i32, rgb: u32) {
        self.rect(x, y, w, t, rgb);
        self.rect(x, y + h - t, w, t, rgb);
        self.rect(x, y, t, h, rgb);
        self.rect(x + w - t, y, t, h, rgb);
    }

    /// Draw a string with a transparent background.
    pub fn text(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        if let Some(c) = self.console() {
            let fg = c.encode(rgb);
            let step = (8 * c.scale) as i32;
            let mut px = x;
            for ch in s.chars() {
                if px + step > 0 && (px as usize) < c.width {
                    c.draw_glyph_at(
                        px.max(0) as usize,
                        y.max(0) as usize,
                        ch,
                        fg,
                        None,
                    );
                }
                px += step;
            }
        }
    }

    /// Draw a string at an explicit integer glyph scale (1 = 8px cells,
    /// 2 = 16px cells, ...), independent of the console font scale.
    pub fn text_scaled(&mut self, x: i32, y: i32, s: &str, scale: i32, rgb: u32) {
        if let Some(c) = self.console() {
            let fg = c.encode(rgb);
            let step = scale.max(1) as usize;
            let step_px = (8 * step) as i32;
            let mut px = x;
            for ch in s.chars() {
                if px + step_px > 0 && (px as usize) < c.width {
                    c.draw_glyph_scaled(px.max(0) as usize, y.max(0) as usize, ch, fg, None, step);
                }
                px += step_px;
            }
        }
    }

    /// Draw a string with an opaque background, one glyph per cell. Each cell
    /// is written completely in one pass so the old glyph is overwritten
    /// without a blank flash (used for live clock updates).
    pub fn text_bg(&mut self, x: i32, y: i32, s: &str, fg_rgb: u32, bg_rgb: u32) {
        if let Some(c) = self.console() {
            let fg = c.encode(fg_rgb);
            let bg = c.encode(bg_rgb);
            let step = (8 * c.scale) as i32;
            let mut px = x;
            for ch in s.chars() {
                if px + step > 0 && (px as usize) < c.width {
                    c.draw_glyph_at(
                        px.max(0) as usize,
                        y.max(0) as usize,
                        ch,
                        fg,
                        Some(bg),
                    );
                }
                px += step;
            }
        }
    }

    /// Copy a rectangle of already-painted pixels inside the framebuffer.
    pub fn copy_rect(&mut self, sx: i32, sy: i32, dx: i32, dy: i32, w: i32, h: i32) {
        if let Some(c) = self.console() {
            if w <= 0 || h <= 0 || sx < 0 || sy < 0 || dx < 0 || dy < 0 {
                return;
            }
            let (sx, sy, dx, dy, w, h) = (
                sx as usize,
                sy as usize,
                dx as usize,
                dy as usize,
                w as usize,
                h as usize,
            );
            if sx + w > c.width
                || dx + w > c.width
                || sy + h > c.height
                || dy + h > c.height
            {
                return;
            }
            c.copy_rect(sx, sy, dx, dy, w, h);
        }
    }

    /// Copy a rectangular region of already-encoded pixels from an off-screen
    /// buffer (`src` with row stride `src_stride`) to the framebuffer.
    pub fn blit(
        &mut self,
        dx: i32,
        dy: i32,
        src: &[u32],
        src_stride: usize,
        sx: usize,
        sy: usize,
        w: usize,
        h: usize,
    ) {
        if let Some(c) = self.console() {
            if dx < 0 || dy < 0 || w == 0 || h == 0 {
                return;
            }
            let (dx, dy) = (dx as usize, dy as usize);
            if dx + w > c.width
                || dy + h > c.height
                || sx + w > src_stride
                || sy.saturating_add(h).saturating_mul(src_stride) > src.len()
            {
                return;
            }
            c.mark_dirty(dx, dy, dx + w, dy + h);
            let base = c.base as *mut u32;
            for row in 0..h {
                let dst = unsafe { base.add((dy + row) * c.stride + dx) };
                let sp = unsafe { src.as_ptr().add((sy + row) * src_stride + sx) };
                copy_row(dst, sp, w);
            }
        }
    }

    /// Blit an app off-screen buffer to `(dx,dy,dw,dh)`, scaling with
    /// nearest-neighbour sampling when the destination differs from the
    /// source rectangle.  Used when a resolution's window viewport is smaller
    /// than the fixed 1080x500 app canvas.
    pub fn blit_scaled(
        &mut self,
        dx: i32,
        dy: i32,
        dw: i32,
        dh: i32,
        src: &[u32],
        src_stride: usize,
        sx: usize,
        sy: usize,
        sw: usize,
        sh: usize,
    ) {
        if dw <= 0 || dh <= 0 || sw == 0 || sh == 0 {
            return;
        }
        if dw as usize == sw && dh as usize == sh {
            self.blit(dx, dy, src, src_stride, sx, sy, sw, sh);
            return;
        }
        if let Some(c) = self.console() {
            if dx < 0 || dy < 0 {
                return;
            }
            let (dx, dy) = (dx as usize, dy as usize);
            let (dw, dh) = (dw as usize, dh as usize);
            if dx.saturating_add(dw) > c.width
                || dy.saturating_add(dh) > c.height
                || sx.saturating_add(sw) > src_stride
                || sy.saturating_add(sh).saturating_mul(src_stride) > src.len()
            {
                return;
            }
            c.mark_dirty(dx, dy, dx + dw, dy + dh);
            let base = c.base as *mut u32;
            let stride = c.stride;
            // Bresenham-style fixed-point stepping avoids two integer
            // divisions per destination pixel (which dominated scaled app
            // presentation under TCG).
            let step_x = ((sw as u64) << 32) / (dw as u64);
            let step_y = ((sh as u64) << 32) / (dh as u64);
            let mut yacc = 0u64;
            for row in 0..dh {
                let syi = sy + (yacc >> 32) as usize;
                yacc += step_y;
                let sp = unsafe { src.as_ptr().add(syi * src_stride + sx) };
                let dst = unsafe { base.add((dy + row) * stride + dx) };
                let mut xacc = 0u64;
                for x in 0..dw {
                    let sxi = (xacc >> 32) as usize;
                    xacc += step_x;
                    unsafe { *dst.add(x) = *sp.add(sxi) };
                }
            }
        }
    }

    /// Blit a sub-rectangle of an app off-screen buffer scaled from `(sw, sh)`
    /// to `(dw, dh)`, updating only the destination pixels covering source
    /// rect `(rx, ry, rw, rh)` (relative to `(sx, sy)`).  Coordinates match
    /// `blit_scaled` bit-for-bit so incremental updates leave no seams.
    pub fn blit_scaled_rect(
        &mut self,
        dx: i32,
        dy: i32,
        dw: i32,
        dh: i32,
        src: &[u32],
        src_stride: usize,
        sx: usize,
        sy: usize,
        sw: usize,
        sh: usize,
        rx: i32,
        ry: i32,
        rw: i32,
        rh: i32,
    ) {
        if dw <= 0 || dh <= 0 || sw == 0 || sh == 0 || rw <= 0 || rh <= 0 {
            return;
        }
        let rx0 = rx.max(0) as usize;
        let ry0 = ry.max(0) as usize;
        let rx1 = (rx.saturating_add(rw)).min(sw as i32) as usize;
        let ry1 = (ry.saturating_add(rh)).min(sh as i32) as usize;
        if rx0 >= rx1 || ry0 >= ry1 {
            return;
        }
        if dw as usize == sw && dh as usize == sh {
            self.blit(
                dx + rx0 as i32,
                dy + ry0 as i32,
                src,
                src_stride,
                sx + rx0,
                sy + ry0,
                rx1 - rx0,
                ry1 - ry0,
            );
            return;
        }
        if let Some(c) = self.console() {
            if dx < 0 || dy < 0 {
                return;
            }
            let (dx, dy) = (dx as usize, dy as usize);
            let (dw, dh) = (dw as usize, dh as usize);
            if dx.saturating_add(dw) > c.width
                || dy.saturating_add(dh) > c.height
                || sx.saturating_add(sw) > src_stride
                || sy.saturating_add(sh).saturating_mul(src_stride) > src.len()
            {
                return;
            }
            let dx0 = ((rx0 as u64 * dw as u64) / sw as u64).saturating_sub(1) as usize;
            let dy0 = ((ry0 as u64 * dh as u64) / sh as u64).saturating_sub(1) as usize;
            let dx1 = (((rx1 as u64 * dw as u64) + sw as u64 - 1) / sw as u64)
                .saturating_add(1)
                .min(dw as u64) as usize;
            let dy1 = (((ry1 as u64 * dh as u64) + sh as u64 - 1) / sh as u64)
                .saturating_add(1)
                .min(dh as u64) as usize;
            if dx0 >= dx1 || dy0 >= dy1 {
                return;
            }
            c.mark_dirty(dx + dx0, dy + dy0, dx + dx1, dy + dy1);
            let base = c.base as *mut u32;
            let stride = c.stride;
            let step_x = ((sw as u64) << 32) / (dw as u64);
            let step_y = ((sh as u64) << 32) / (dh as u64);
            let mut yacc = (dy0 as u64) * step_y;
            let xacc0 = (dx0 as u64) * step_x;
            for row in dy0..dy1 {
                let syi = sy + (yacc >> 32) as usize;
                yacc += step_y;
                let sp = unsafe { src.as_ptr().add(syi * src_stride + sx) };
                let dst = unsafe { base.add((dy + row) * stride + dx) };
                let mut xacc = xacc0;
                for x in dx0..dx1 {
                    let sxi = (xacc >> 32) as usize;
                    xacc += step_x;
                    unsafe { *dst.add(x) = *sp.add(sxi) };
                }
            }
        }
    }

    /// Set the console text viewport (terminal window client area).
    pub fn console_viewport(&mut self, x: i32, y: i32, w: i32, h: i32) {
        if let Some(c) = self.console() {
            let (cx, cy, cw, ch) = (
                x.max(0) as usize,
                y.max(0) as usize,
                w.max(1) as usize,
                h.max(1) as usize,
            );
            let cols = (cw / (8 * c.scale)).max(1);
            let rows = (ch / (8 * c.scale)).max(1);
            if cols != c.cols || rows != c.rows || cx != c.view_x || cy != c.view_y {
                c.set_viewport(cx, cy, cw, ch);
            }
        }
    }

    /// Repaint the console text grid into the current viewport.
    pub fn render_console(&mut self) {
        if let Some(c) = self.console() {
            c.render_all();
        }
    }

    /// Show or hide console text output (terminal window closed). When
    /// showing, the caller is expected to repaint and call `render_console`.
    pub fn console_visible(&mut self, visible: bool) {
        if let Some(c) = self.console() {
            c.text_visible = visible;
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if let Some(c) = self.console() {
            loop {
                c.apply_pending();
                c.draw_cursor();
                let has_pending = PENDING_DX.load(Ordering::Relaxed) != 0
                    || PENDING_DY.load(Ordering::Relaxed) != 0
                    || ABS_X.load(Ordering::Relaxed) >= 0;
                if !has_pending {
                    break;
                }
                c.erase_cursor();
            }
        }
    }
}

/// Acquire the GUI drawing context (erases the cursor, applies mouse input).
pub fn frame() -> Frame {
    let mut guard = CONSOLE.lock();
    if let Some(c) = guard.as_mut() {
        c.erase_cursor();
        c.apply_pending();
    }
    Frame { guard }
}

/// Print to the framebuffer console.
#[macro_export]
macro_rules! fb_print {
    ($($arg:tt)*) => ($crate::fb::print(core::format_args!($($arg)*)));
}

/// Print to the framebuffer console, with a newline.
#[macro_export]
macro_rules! fb_println {
    () => ($crate::fb::print(core::format_args!("\n")));
    ($($arg:tt)*) => ($crate::fb::print(core::format_args!("{}\n", core::format_args!($($arg)*))));
}
