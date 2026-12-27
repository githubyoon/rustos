//! Framebuffer desktop environment: status bar, app launcher dock and a
//! draggable window that hosts built-in apps (Terminal, Paint, Clock,
//! System Monitor, Snake).
//!
//! Everything is painted straight into the GOP framebuffer (no compositor,
//! no firmware calls after `ExitBootServices`). The apps render into an
//! off-screen buffer and are presented in one pass, and window drags blit
//! existing pixels, so updates do not flash blank frames.

use core::sync::atomic::Ordering;
use alloc::string::String;

use crate::apps::{
    self, FilesState, MonitorState, PaintAction, PaintState, SnakeState, APP_H, APP_W,
};
use crate::fb::{self, Frame};
use crate::interrupts::{TICKS, TIMER_HZ};
use crate::keyboard;
use crate::mouse;
use crate::shell::Shell;
use crate::vmmouse;
use x86_64::instructions::interrupts as cpu_int;

const TOPBAR_H: i32 = 44;
const DOCK_H: i32 = 64;
const TITLE_H: i32 = 40;
const BTN_H: i32 = 36;
const CLOSE_W: i32 = 34;
const CLOSE_H: i32 = 26;

// Palette (0xRRGGBB).
const C_BAR: u32 = 0x0A111A;
const C_BAR_LINE: u32 = 0x273A52;
const C_TEXT: u32 = 0xE8F1FA;
const C_DIM: u32 = 0x7C92AB;
const C_ACCENT: u32 = 0x4CC2FF;
const C_WIN_BG: u32 = 0x101018;
const C_WIN_BORDER: u32 = 0x3A5678;
const C_TITLE: u32 = 0x1E3047;
const C_TITLE_SEP: u32 = 0x2C4563;
const C_SHADOW: u32 = 0x070C12;

const C_BTN: u32 = 0x18273A;
const C_BTN_BORDER: u32 = 0x34506F;
const C_BTN_HOVER: u32 = 0x27415F;
const C_BTN_HOVER_BORDER: u32 = 0x63B4EA;
const C_BTN_ACCENT: u32 = 0x1C4763;
const C_BTN_ACCENT_BORDER: u32 = 0x4CC2FF;
const C_BTN_ACCENT_HOVER: u32 = 0x285F85;
const C_BTN_DANGER: u32 = 0x4A1F2A;
const C_BTN_DANGER_BORDER: u32 = 0x8C4455;
const C_BTN_DANGER_HOVER: u32 = 0x8A2F42;
const C_BTN_DANGER_HOVER_BORDER: u32 = 0xE07A8C;

// Desktop wallpaper gradient endpoints.
const C_WALL_TOP: u32 = 0x091321;
const C_WALL_BOTTOM: u32 = 0x1B1630;
const WALL_BAND: i32 = 8;

const MODE_W: i32 = 11; // fixed width of the mouse-mode label in cells

fn mouse_mode() -> (&'static str, u32) {
    if vmmouse::enabled() {
        ("vmmouse abs", C_ACCENT)
    } else {
        ("PS/2 mouse ", C_DIM)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppKind {
    Terminal,
    Files,
    Paint,
    Clock,
    Monitor,
    Snake,
}

impl AppKind {
    /// Window title padded to a fixed 23-cell width so switching apps can
    /// overwrite it in place without clearing the title bar.
    fn title(self) -> &'static str {
        match self {
            AppKind::Terminal => "Terminal - RustOS shell",
            AppKind::Files => "Files - RustOS Manager ",
            AppKind::Paint => "Paint - RustOS Draw    ",
            AppKind::Clock => "Clock - RustOS Time    ",
            AppKind::Monitor => "Monitor - RustOS System",
            AppKind::Snake => "Snake - RustOS Game    ",
        }
    }
}

#[derive(Clone, Copy)]
enum BtnAction {
    App(AppKind),
    Command(&'static str),
}

#[derive(Clone, Copy)]
struct Btn {
    label: &'static str,
    action: BtnAction,
    /// 0 = normal, 1 = app launcher, 2 = destructive.
    kind: u8,
}

const BTNS: [Btn; 10] = [
    Btn { label: "Terminal", action: BtnAction::App(AppKind::Terminal), kind: 1 },
    Btn { label: "Files", action: BtnAction::App(AppKind::Files), kind: 1 },
    Btn { label: "Paint", action: BtnAction::App(AppKind::Paint), kind: 1 },
    Btn { label: "Clock", action: BtnAction::App(AppKind::Clock), kind: 1 },
    Btn { label: "Monitor", action: BtnAction::App(AppKind::Monitor), kind: 1 },
    Btn { label: "Snake", action: BtnAction::App(AppKind::Snake), kind: 1 },
    Btn { label: "Help", action: BtnAction::Command("help"), kind: 0 },
    Btn { label: "Clear", action: BtnAction::Command("clear"), kind: 0 },
    Btn { label: "Reboot", action: BtnAction::Command("reboot"), kind: 2 },
    Btn { label: "Shutdown", action: BtnAction::Command("shutdown"), kind: 2 },
];

fn app_button_index(app: AppKind) -> Option<usize> {
    BTNS.iter()
        .position(|b| matches!(b.action, BtnAction::App(a) if a == app))
}

struct StrBuf {
    buf: [u8; 64],
    len: usize,
}

impl StrBuf {
    fn new() -> Self {
        StrBuf { buf: [0; 64], len: 0 }
    }
}

impl core::fmt::Write for StrBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let n = (self.buf.len() - self.len).min(bytes.len());
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

struct Gui {
    w: i32,
    h: i32,
    cell: i32,
    scale_milli: i32,

    topbar_h: i32,
    dock_h: i32,
    title_h: i32,
    btn_h: i32,
    close_w: i32,
    close_h: i32,
    win_pad: i32,
    border: i32,
    shadow: i32,
    outline_t: i32,
    bar_line_h: i32,
    accent_w: i32,
    sep_h: i32,
    wall_band: i32,

    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    normal_rect: (i32, i32, i32, i32),
    maximized: bool,
    win_visible: bool,

    active_app: AppKind,
    files: FilesState,
    paint: PaintState,
    monitor: MonitorState,
    snake: SnakeState,

    dragging: bool,
    resizing: bool,
    drag_dx: i32,
    drag_dy: i32,
    hover_btn: i32,
    hover_close: bool,

    dock_y: i32,
    btn_y: i32,
    btn_x: [i32; BTNS.len()],
    btn_w: [i32; BTNS.len()],

    clock_buf: [u8; 32],
    clock_len: usize,
}

/// Fill the strips of rect `(cx,cy,cw,ch)` that lie outside inner rect
/// `(ax,ay,aw,ah)` with `color` (no full-area clear).
fn fill_outside_rect(
    f: &mut Frame,
    cx: i32,
    cy: i32,
    cw: i32,
    ch: i32,
    ax: i32,
    ay: i32,
    aw: i32,
    ah: i32,
    color: u32,
) {
    let top_h = (ay - cy).max(0);
    if top_h > 0 {
        f.rect(cx, cy, cw, top_h, color);
    }
    let bottom_y = ay + ah;
    let bottom_h = ((cy + ch) - bottom_y).max(0);
    if bottom_h > 0 {
        f.rect(cx, bottom_y, cw, bottom_h, color);
    }
    let left_w = (ax - cx).max(0);
    if left_w > 0 && ah > 0 {
        f.rect(cx, ay, left_w, ah, color);
    }
    let right_x = ax + aw;
    let right_w = ((cx + cw) - right_x).max(0);
    if right_w > 0 && ah > 0 {
        f.rect(right_x, ay, right_w, ah, color);
    }
}

fn lerp_rgb(a: u32, b: u32, num: i32, den: i32) -> u32 {
    let t = num.clamp(0, den).max(0) as u64;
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

fn compute_layout(
    w: i32,
    h: i32,
    cell: i32,
) -> (
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    [i32; BTNS.len()],
    [i32; BTNS.len()],
) {
    let s = fb::ui_scale_milli(w.max(1) as usize, h.max(1) as usize);
    let sp = |px: i32| fb::scale_px(px, s);

    let bar_line_h = sp(2).max(1);
    let border = sp(2).max(1);
    let win_pad = sp(8).max(4);
    let shadow = sp(8).max(4);
    let outline_t = sp(1).max(1);
    let accent_w = sp(6).max(2);
    let sep_h = sp(1).max(1);
    let wall_band = sp(WALL_BAND).max(WALL_BAND);

    let topbar_h = sp(TOPBAR_H).max(cell + sp(12));
    let btn_h = sp(BTN_H).max(cell + sp(8));
    let dock_h = sp(DOCK_H).max(btn_h + sp(16));
    let title_h = sp(TITLE_H).max(cell + sp(10));
    let close_w = sp(CLOSE_W).max(cell + sp(12));
    let close_h = sp(CLOSE_H).max(cell + sp(6));

    let min_margin = sp(16);
    let avail_h = (h - topbar_h - dock_h).max(1);
    let win_w = if s != 1000 {
        (w - sp(100)).max(sp(480).min(w - min_margin)).min(w - min_margin)
    } else {
        (w - 100).min(1180).max(480).min(w - 16)
    };
    let win_h = if s != 1000 {
        (avail_h - sp(112))
            .max(sp(220).min(avail_h - min_margin))
            .min(avail_h - min_margin)
    } else {
        (avail_h - 110).min(580).max(220).min(avail_h - 16)
    };
    let win_x = (w - win_w) / 2;
    let win_y = topbar_h + (avail_h - win_h) / 2;

    // Compute dock button widths; tighten padding/gap on tighter screens.
    let n = BTNS.len();
    let mut pad = sp(16);
    let mut gap = sp(6);
    let min_pad = 8;
    let min_gap = 2;
    let side_margin = 16;
    let mut widths = [0i32; BTNS.len()];
    let mut total;
    loop {
        total = 0;
        for i in 0..n {
            widths[i] = BTNS[i].label.len() as i32 * cell + pad * 2;
            total += widths[i];
        }
        total += gap * (n as i32 - 1);
        if total <= w - side_margin || (pad <= min_pad && gap <= min_gap) {
            break;
        }
        if pad > min_pad {
            pad = (pad - 2).max(min_pad);
        }
        if pad < sp(10).max(10) && gap > min_gap {
            gap = (gap - 1).max(min_gap);
        }
    }
    let mut btn_x = [0i32; BTNS.len()];
    let mut x = ((w - total) / 2).max(4);
    for i in 0..n {
        btn_x[i] = x;
        x += widths[i] + gap;
    }
    let dock_y = h - dock_h;
    let btn_y = dock_y + (dock_h - btn_h) / 2;

    (
        s, topbar_h, dock_h, title_h, btn_h, close_w, close_h, win_pad, border, shadow, outline_t,
        bar_line_h, accent_w, sep_h, wall_band, win_x, win_y, win_w, win_h, dock_y, btn_y, btn_x,
        widths,
    )
}

impl Gui {
    fn new(w: usize, h: usize) -> Self {
        let w = w as i32;
        let h = h as i32;
        let cell = fb::cell_size().0.max(8) as i32;
        let (
            scale_milli,
            topbar_h,
            dock_h,
            title_h,
            btn_h,
            close_w,
            close_h,
            win_pad,
            border,
            shadow,
            outline_t,
            bar_line_h,
            accent_w,
            sep_h,
            wall_band,
            win_x,
            win_y,
            win_w,
            win_h,
            dock_y,
            btn_y,
            btn_x,
            btn_w,
        ) = compute_layout(w, h, cell);

        let ticks = TICKS.load(Ordering::Relaxed);
        let mut gui = Gui {
            w,
            h,
            cell,
            scale_milli,
            topbar_h,
            dock_h,
            title_h,
            btn_h,
            close_w,
            close_h,
            win_pad,
            border,
            shadow,
            outline_t,
            bar_line_h,
            accent_w,
            sep_h,
            wall_band,
            win_x,
            win_y,
            win_w,
            win_h,
            normal_rect: (win_x, win_y, win_w, win_h),
            maximized: false,
            win_visible: true,
            active_app: AppKind::Terminal,
            files: FilesState::new(),
            paint: PaintState::new(),
            monitor: MonitorState::new(),
            snake: SnakeState::new(ticks),
            dragging: false,
            resizing: false,
            drag_dx: 0,
            drag_dy: 0,
            hover_btn: -1,
            hover_close: false,
            dock_y,
            btn_y,
            btn_x,
            btn_w,
            clock_buf: [0; 32],
            clock_len: 0,
        };
        gui.refresh_clock();
        gui
    }

    /// Recompute the window and dock geometry after a display mode change,
    /// preserving all app state (Paint canvas/colours, monitor, snake).
    fn relayout(&mut self, w: usize, h: usize) {
        let w = w as i32;
        let h = h as i32;
        let cell = fb::cell_size().0.max(8) as i32;
        let (
            scale_milli,
            topbar_h,
            dock_h,
            title_h,
            btn_h,
            close_w,
            close_h,
            win_pad,
            border,
            shadow,
            outline_t,
            bar_line_h,
            accent_w,
            sep_h,
            wall_band,
            win_x,
            win_y,
            win_w,
            win_h,
            dock_y,
            btn_y,
            btn_x,
            btn_w,
        ) = compute_layout(w, h, cell);

        self.w = w;
        self.h = h;
        self.cell = cell;
        self.scale_milli = scale_milli;
        self.topbar_h = topbar_h;
        self.dock_h = dock_h;
        self.title_h = title_h;
        self.btn_h = btn_h;
        self.close_w = close_w;
        self.close_h = close_h;
        self.win_pad = win_pad;
        self.border = border;
        self.shadow = shadow;
        self.outline_t = outline_t;
        self.bar_line_h = bar_line_h;
        self.accent_w = accent_w;
        self.sep_h = sep_h;
        self.wall_band = wall_band;
        self.win_x = win_x;
        self.win_y = win_y;
        self.win_w = win_w;
        self.win_h = win_h;
        self.normal_rect = (win_x, win_y, win_w, win_h);
        self.maximized = false;
        self.dock_y = dock_y;
        self.btn_y = btn_y;
        self.btn_x = btn_x;
        self.btn_w = btn_w;
        self.hover_btn = -1;
        self.hover_close = false;
        self.dragging = false;
        self.resizing = false;
    }

    #[inline]
    fn sp(&self, px: i32) -> i32 {
        fb::scale_px(px, self.scale_milli)
    }

    fn viewport(&self) -> (i32, i32, i32, i32) {
        (
            self.win_x + self.win_pad,
            self.win_y + self.title_h + self.win_pad,
            self.win_w - self.win_pad * 2,
            self.win_h - self.title_h - self.win_pad * 2,
        )
    }

    fn grid_size(&self) -> (i32, i32) {
        let (_, _, vw, vh) = self.viewport();
        (
            ((vw / self.cell).max(1)) * self.cell,
            ((vh / self.cell).max(1)) * self.cell,
        )
    }

    /// Destination rectangle of the active app inside the window viewport.
    /// The apps draw into a fixed 1080x500 canvas; on smaller viewports the
    /// canvas is uniformly scaled down, and on resolutions larger than
    /// 1280x800 it is uniformly scaled up by the desktop UI scale factor
    /// (nearest-neighbour). Mouse coordinates map back into native coordinates.
    fn app_rect(&self) -> (i32, i32, i32, i32) {
        let (vx, vy, vw, vh) = self.viewport();
        let (vw, vh) = (vw.max(1), vh.max(1));
        let (dw, dh) = if self.scale_milli != 1000 {
            let tw = self.sp(APP_W).max(1);
            let th = self.sp(APP_H).max(1);
            if tw <= vw && th <= vh {
                (tw, th)
            } else if (vw as i64) * (APP_H as i64) <= (vh as i64) * (APP_W as i64) {
                (
                    vw,
                    (((vw as i64) * (APP_H as i64)) / (APP_W as i64)).max(1) as i32,
                )
            } else {
                (
                    (((vh as i64) * (APP_W as i64)) / (APP_H as i64)).max(1) as i32,
                    vh,
                )
            }
        } else if vw >= APP_W && vh >= APP_H {
            (APP_W, APP_H)
        } else if (vw as i64) * (APP_H as i64) <= (vh as i64) * (APP_W as i64) {
            // Width-limited: fill viewport width, scale height proportionally.
            let dw = vw;
            let dh = (((vw as i64) * (APP_H as i64)) / (APP_W as i64)).max(1) as i32;
            (dw, dh)
        } else {
            // Height-limited: fill viewport height, scale width proportionally.
            let dh = vh;
            let dw = (((vh as i64) * (APP_W as i64)) / (APP_H as i64)).max(1) as i32;
            (dw, dh)
        };
        (vx + (vw - dw) / 2, vy + (vh - dh) / 2, dw, dh)
    }

    /// Rectangle occupied by the active content inside the window.
    fn content_rect(&self) -> (i32, i32, i32, i32) {
        match self.active_app {
            AppKind::Terminal => {
                let (vx, vy, _, _) = self.viewport();
                let (gw, gh) = self.grid_size();
                (vx, vy, gw, gh)
            }
            _ => self.app_rect(),
        }
    }

    fn app_local(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        if !self.win_visible || self.active_app == AppKind::Terminal {
            return None;
        }
        let (ax, ay, dw, dh) = self.app_rect();
        if x >= ax && x < ax + dw && y >= ay && y < ay + dh {
            let lx = (((x - ax) as i64 * APP_W as i64) / dw as i64) as i32;
            let ly = (((y - ay) as i64 * APP_H as i64) / dh as i64) as i32;
            Some((lx.min(APP_W - 1), ly.min(APP_H - 1)))
        } else {
            None
        }
    }

    fn close_rect(&self) -> (i32, i32, i32, i32) {
        (
            self.win_x + self.win_w - self.close_w - self.win_pad,
            self.win_y + (self.title_h - self.close_h) / 2,
            self.close_w,
            self.close_h,
        )
    }

    fn max_rect(&self) -> (i32, i32, i32, i32) {
        let (cx, cy, cw, ch) = self.close_rect();
        (cx - self.close_w - self.sp(5), cy, cw, ch)
    }

    fn min_rect(&self) -> (i32, i32, i32, i32) {
        let (mx, my, _, mh) = self.max_rect();
        (mx - self.close_w - self.sp(5), my, self.close_w, mh)
    }

    fn hit_rect(x: i32, y: i32, r: (i32, i32, i32, i32)) -> bool {
        x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
    }

    fn draw_window_controls(&self, f: &mut Frame) {
        let (mx, my, mw, mh) = self.max_rect();
        let (ix, iy, iw, ih) = self.min_rect();
        for (x, y, w, h) in [(ix, iy, iw, ih), (mx, my, mw, mh)] {
            f.rect(x, y, w, h, 0x2B3F58);
            f.outline(x, y, w, h, self.outline_t, 0x45648A);
        }
        f.rect(ix + self.sp(7), iy + ih / 2, iw - self.sp(14), self.outline_t.max(1), C_TEXT);
        let inset = self.sp(7).max(2);
        f.outline(mx + inset, my + inset, mw - inset * 2, mh - inset * 2, self.outline_t.max(1), C_TEXT);
    }

    fn toggle_maximize(&mut self) {
        if self.maximized {
            (self.win_x, self.win_y, self.win_w, self.win_h) = self.normal_rect;
            self.maximized = false;
        } else {
            self.normal_rect = (self.win_x, self.win_y, self.win_w, self.win_h);
            self.win_x = self.win_pad;
            self.win_y = self.topbar_h + self.win_pad;
            self.win_w = (self.w - self.win_pad * 2).max(1);
            self.win_h = (self.h - self.dock_h - self.win_y - self.win_pad).max(1);
            self.maximized = true;
        }
        self.dragging = false;
        self.show_window();
    }

    fn resize_to(&mut self, x: i32, y: i32) {
        let min_w = self.sp(480).min(self.w - self.win_pad * 2).max(1);
        let min_h = self.sp(220).min(self.h - self.topbar_h - self.dock_h - self.win_pad * 2).max(1);
        self.win_w = (x - self.win_x).clamp(min_w, (self.w - self.win_x - self.win_pad).max(min_w));
        self.win_h = (y - self.win_y).clamp(min_h, (self.h - self.dock_h - self.win_y - self.win_pad).max(min_h));
        self.normal_rect = (self.win_x, self.win_y, self.win_w, self.win_h);
        self.show_window();
    }

    fn hit_button(&self, x: i32, y: i32) -> i32 {
        if y < self.btn_y || y >= self.btn_y + self.btn_h {
            return -1;
        }
        for i in 0..BTNS.len() {
            if x >= self.btn_x[i] && x < self.btn_x[i] + self.btn_w[i] {
                return i as i32;
            }
        }
        -1
    }

    fn hit_close(&self, x: i32, y: i32) -> bool {
        if !self.win_visible {
            return false;
        }
        let (cx, cy, cw, ch) = self.close_rect();
        x >= cx && x < cx + cw && y >= cy && y < cy + ch
    }

    fn refresh_clock(&mut self) {
        let mut s = StrBuf::new();
        if let Some(t) = crate::rtc::now() {
            let _ = core::fmt::write(
                &mut s,
                format_args!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                    t.year, t.month, t.day, t.hour, t.minute, t.second
                ),
            );
        } else {
            let _ = core::fmt::write(&mut s, format_args!("RTC unavailable        "));
        }
        let n = s.len.min(self.clock_buf.len());
        self.clock_buf[..n].copy_from_slice(&s.buf[..n]);
        self.clock_len = n;
    }

    fn clock_str(&self) -> &str {
        core::str::from_utf8(&self.clock_buf[..self.clock_len]).unwrap_or("")
    }

    fn wallpaper_color(&self, y: i32) -> u32 {
        let top = self.topbar_h;
        let bottom = (self.h - self.dock_h).max(top + 1);
        lerp_rgb(C_WALL_TOP, C_WALL_BOTTOM, y - top, bottom - top)
    }

    /// Paint a vertical-gradient wallpaper rect using globally aligned bands,
    /// so partial repaints (window drags, closing) match the original image.
    fn paint_wallpaper_rect(&self, f: &mut Frame, x: i32, y: i32, w: i32, h: i32) {
        let band_h = self.wall_band;
        let mut yy = y.max(0);
        let end = (y + h).min(self.h);
        while yy < end {
            let band = yy - yy.rem_euclid(band_h);
            let band_end = (band + band_h).min(end);
            let color = self.wallpaper_color(band + band_h / 2);
            f.rect(x, yy, w, band_end - yy, color);
            yy = band_end;
        }
    }

    fn paint(&self, f: &mut Frame) {
        self.paint_desktop(f);
        self.paint_window(f);
        self.paint_topbar(f);
        self.paint_dock(f);
    }

    fn paint_hint(&self, f: &mut Frame) {
        // Subtle centred hint while the window is closed.
        let lines = ["No window open", "Click an app in the dock to launch one"];
        let mid_y = (self.topbar_h + (self.h - self.dock_h)) / 2;
        let gap = self.sp(8);
        for (i, text) in lines.iter().enumerate() {
            let tw = text.len() as i32 * self.cell;
            let x = (self.w - tw) / 2;
            let y = mid_y - self.cell + i as i32 * (self.cell + gap);
            let color = if i == 0 { 0x9DB3CC } else { 0x5E7692 };
            f.text(x, y, text, color);
        }
    }

    fn paint_desktop(&self, f: &mut Frame) {
        self.paint_wallpaper_rect(f, 0, 0, self.w, self.h);
        if !self.win_visible {
            self.paint_hint(f);
        }
    }

    fn paint_topbar(&self, f: &mut Frame) {
        f.rect(0, 0, self.w, self.topbar_h, C_BAR);
        f.rect(0, self.topbar_h - self.bar_line_h, self.w, self.bar_line_h, C_BAR_LINE);

        // Logo mark + title.
        let logo_s = self.sp(20);
        let logo_x = self.sp(16);
        let logo_y = (self.topbar_h - logo_s) / 2;
        let inner = self.sp(5);
        let core = self.sp(8);
        f.rect(logo_x, logo_y, logo_s, logo_s, C_ACCENT);
        f.rect(
            logo_x + inner,
            logo_y + inner,
            (logo_s - inner * 2).max(1),
            (logo_s - inner * 2).max(1),
            C_BAR,
        );
        f.rect(
            logo_x + core,
            logo_y + core,
            (logo_s - core * 2).max(1),
            (logo_s - core * 2).max(1),
            C_ACCENT,
        );
        let text_y = (self.topbar_h - self.cell) / 2;
        let mut x = logo_x + logo_s + self.sp(10);
        f.text(x, text_y, "RustOS", C_TEXT);
        x += 6 * self.cell + self.sp(10);
        f.text(x, text_y, "v0.3", C_DIM);

        // Right side: pointer mode + live RTC clock.
        let clock_w = 23 * self.cell;
        let clock_x = self.w - self.sp(16) - clock_w;
        f.text(clock_x, text_y, self.clock_str(), C_TEXT);

        let (mode, color) = mouse_mode();
        let mode_x = clock_x - self.sp(18) - MODE_W * self.cell;
        f.text(mode_x, text_y, mode, color);
    }

    fn paint_dock(&self, f: &mut Frame) {
        f.rect(0, self.dock_y, self.w, self.dock_h, C_BAR);
        f.rect(0, self.dock_y, self.w, self.bar_line_h, C_BAR_LINE);
        for i in 0..BTNS.len() {
            self.draw_button(f, i);
        }
    }

    fn button_style(&self, idx: usize) -> (u32, u32, u32) {
        let b = &BTNS[idx];
        let hovered = self.hover_btn == idx as i32;
        let active = self.win_visible
            && matches!(b.action, BtnAction::App(a) if a == self.active_app);
        match b.kind {
            2 => {
                if hovered {
                    (C_BTN_DANGER_HOVER, C_BTN_DANGER_HOVER_BORDER, 0xFFFFFF)
                } else {
                    (C_BTN_DANGER, C_BTN_DANGER_BORDER, 0xFFE1E6)
                }
            }
            1 => {
                if active {
                    if hovered {
                        (C_BTN_ACCENT_HOVER, C_BTN_HOVER_BORDER, 0xFFFFFF)
                    } else {
                        (C_BTN_ACCENT, C_BTN_ACCENT_BORDER, C_TEXT)
                    }
                } else if hovered {
                    (C_BTN_HOVER, C_BTN_HOVER_BORDER, 0xFFFFFF)
                } else {
                    (C_BTN, C_BTN_BORDER, C_TEXT)
                }
            }
            _ => {
                if hovered {
                    (C_BTN_HOVER, C_BTN_HOVER_BORDER, 0xFFFFFF)
                } else {
                    (C_BTN, C_BTN_BORDER, C_TEXT)
                }
            }
        }
    }

    fn draw_button(&self, f: &mut Frame, idx: usize) {
        let b = &BTNS[idx];
        let (fill, border, text) = self.button_style(idx);
        let x = self.btn_x[idx];
        let y = self.btn_y;
        let w = self.btn_w[idx];
        f.rect(x, y, w, self.btn_h, fill);
        f.outline(x, y, w, self.btn_h, self.outline_t, border);
        let tw = b.label.len() as i32 * self.cell;
        let tx = x + (w - tw) / 2;
        let ty = y + (self.btn_h - self.cell) / 2;
        f.text(tx, ty, b.label, text);
    }

    fn draw_close_button(&self, f: &mut Frame, hovered: bool) {
        let (x, y, w, h) = self.close_rect();
        let (fill, border) = if hovered {
            (0xB33A4A, 0xE07A8C)
        } else {
            (0x2B3F58, 0x45648A)
        };
        f.rect(x, y, w, h, fill);
        f.outline(x, y, w, h, self.outline_t, border);
        let tx = x + (w - self.cell) / 2;
        let ty = y + (h - self.cell) / 2;
        f.text(tx, ty, "X", if hovered { 0xFFFFFF } else { C_TEXT });
    }

    fn prepare_app(&self) {
        match self.active_app {
            AppKind::Terminal => {}
            AppKind::Files => apps::files_render(&self.files),
            AppKind::Paint => apps::paint_render(&self.paint),
            AppKind::Clock => apps::clock_render(),
            AppKind::Monitor => apps::monitor_render(&self.monitor),
            AppKind::Snake => apps::snake_render(&self.snake),
        }
    }

    fn paint_title(&self, f: &mut Frame, opaque: bool) {
        let (x, _, _, _) = self.viewport();
        let tx = x + self.sp(10);
        let ty = self.win_y + (self.title_h - self.cell) / 2;
        let title = self.active_app.title();
        if opaque {
            f.text_bg(tx, ty, title, C_TEXT, C_TITLE);
        } else {
            f.text(tx, ty, title, C_TEXT);
        }
    }

    /// Paint the active content and fill the client background around it.
    fn paint_content(&self, f: &mut Frame) {
        let (vx, vy, vw, vh) = self.viewport();
        let (cx, cy, cw, ch) = self.content_rect();
        fill_outside_rect(f, vx, vy, vw, vh, cx, cy, cw, ch, C_WIN_BG);
        match self.active_app {
            AppKind::Terminal => {
                f.console_visible(true);
                f.console_viewport(vx, vy, vw, vh);
                f.render_console();
            }
            _ => {
                f.console_visible(false);
                apps::present_fit(f, cx, cy, cw, ch);
            }
        }
    }

    fn paint_window(&self, f: &mut Frame) {
        if !self.win_visible {
            f.console_visible(false);
            return;
        }
        let (x, y, w, h) = (self.win_x, self.win_y, self.win_w, self.win_h);

        // Drop shadow and window body outside the content rectangle. The
        // content itself is painted opaquely in one pass, so it never flashes
        // blank.
        f.rect(x + self.shadow, y + self.shadow, w, h, C_SHADOW);
        let (cx, cy, cw, ch) = self.content_rect();
        fill_outside_rect(f, x, y, w, h, cx, cy, cw, ch, C_WIN_BG);

        // Title bar and accent strip.
        let b = self.border;
        f.rect(x + b, y + b, w - b * 2, self.title_h - b, C_TITLE);
        f.rect(x + b, y + b, self.accent_w, self.title_h - b, C_ACCENT);
        self.paint_title(f, false);

        let (clx, _, _, _) = self.close_rect();
        let hint = "drag title bar to move";
        let hint_w = hint.len() as i32 * self.cell;
        let gap = self.sp(16);
        if clx - gap - hint_w > x + self.win_pad + self.sp(10) + 23 * self.cell + gap {
            f.text(
                clx - gap - hint_w,
                y + (self.title_h - self.cell) / 2,
                hint,
                C_DIM,
            );
        }
        self.draw_close_button(f, self.hover_close);
        self.draw_window_controls(f);

        f.rect(x + b, y + self.title_h, w - b * 2, self.sep_h, C_TITLE_SEP);

        self.paint_content(f);

        f.outline(x, y, w, h, b, C_WIN_BORDER);
    }

    fn present_full(&self) {
        let (ax, ay, dw, dh) = self.app_rect();
        let mut f = fb::frame();
        apps::present_fit(&mut f, ax, ay, dw, dh);
    }

    /// Show "Saving...", encode the BMP to the chosen RSFS path, then redraw
    /// the dialog (on error) or the main Paint view (on success).
    fn paint_save_flow(&mut self) {
        apps::paint_begin_save(&mut self.paint);
        apps::paint_render(&self.paint);
        self.present_full();
        apps::paint_save(&mut self.paint);
        apps::paint_render(&self.paint);
        self.present_full();
    }

    /// Repaint only the window rectangle (plus its shadow) when the window
    /// is reopened, and light up the active app button in the dock.
    fn show_window(&mut self) {
        let ticks = TICKS.load(Ordering::Relaxed);
        match self.active_app {
            AppKind::Files => apps::files_attach(&mut self.files),
            AppKind::Monitor => apps::monitor_attach(&mut self.monitor, ticks),
            AppKind::Snake => apps::snake_attach(&mut self.snake, ticks),
            _ => {}
        }
        self.win_visible = true;
        self.hover_close = false;
        self.prepare_app();
        let active_idx = app_button_index(self.active_app);
        let mut f = fb::frame();
        self.paint_window(&mut f);
        if let Some(i) = active_idx {
            self.draw_button(&mut f, i);
        }
    }

    /// Fill the window area with wallpaper and show the desktop hint, without
    /// touching the rest of the screen.
    fn hide_window(&mut self) {
        let active_idx = app_button_index(self.active_app);
        self.win_visible = false;
        self.hover_close = false;
        self.dragging = false;
        apps::paint_release(&mut self.paint);
        let (x, y, w, h) = (
            self.win_x,
            self.win_y,
            self.win_w + self.shadow,
            self.win_h + self.shadow,
        );
        let mut f = fb::frame();
        f.console_visible(false);
        self.paint_wallpaper_rect(&mut f, x, y, w, h);
        self.paint_hint(&mut f);
        if let Some(i) = active_idx {
            self.draw_button(&mut f, i);
        }
    }

    /// Switch the active app while the window stays visible: overwrite only
    /// the client content, title text and affected dock buttons.
    fn switch_to(&mut self, app: AppKind) {
        if app == self.active_app {
            return;
        }
        let ticks = TICKS.load(Ordering::Relaxed);
        let old_idx = app_button_index(self.active_app);
        let new_idx = app_button_index(app);
        self.active_app = app;
        apps::paint_release(&mut self.paint);
        match app {
            AppKind::Files => apps::files_attach(&mut self.files),
            AppKind::Monitor => apps::monitor_attach(&mut self.monitor, ticks),
            AppKind::Snake => apps::snake_attach(&mut self.snake, ticks),
            _ => {}
        }
        self.prepare_app();
        let mut f = fb::frame();
        self.paint_content(&mut f);
        self.paint_title(&mut f, true);
        if let Some(i) = old_idx {
            self.draw_button(&mut f, i);
        }
        if let Some(i) = new_idx {
            if Some(i) != old_idx {
                self.draw_button(&mut f, i);
            }
        }
    }

    /// Clear the part of the old window box that is not covered by the new
    /// box after a drag step.
    fn clear_exposed(
        &self,
        f: &mut Frame,
        ox: i32,
        oy: i32,
        ow: i32,
        oh: i32,
        nx: i32,
        ny: i32,
    ) {
        let ix0 = ox.max(nx);
        let ix1 = (ox + ow).min(nx + ow);
        let iy0 = oy.max(ny);
        let iy1 = (oy + oh).min(ny + oh);
        if ix0 >= ix1 || iy0 >= iy1 {
            self.paint_wallpaper_rect(f, ox, oy, ow, oh);
            return;
        }
        if oy < iy0 {
            self.paint_wallpaper_rect(f, ox, oy, ow, iy0 - oy);
        }
        if iy1 < oy + oh {
            self.paint_wallpaper_rect(f, ox, iy1, ow, (oy + oh) - iy1);
        }
        if ox < ix0 {
            self.paint_wallpaper_rect(f, ox, iy0, ix0 - ox, iy1 - iy0);
        }
        if ix1 < ox + ow {
            self.paint_wallpaper_rect(f, ix1, iy0, (ox + ow) - ix1, iy1 - iy0);
        }
    }

    fn update_clock(&mut self) {
        self.refresh_clock();
        let mut f = fb::frame();
        let clock_w = 23 * self.cell;
        let x = self.w - self.sp(16) - clock_w;
        let y = (self.topbar_h - self.cell) / 2;
        // Opaque per-glyph draw: no pre-clear of the clock area, so the
        // seconds update in place without blinking.
        let text = self.clock_str();
        f.text_bg(x, y, text, C_TEXT, C_BAR);
    }

    /// The desktop is first painted before the pointer driver is probed, so
    /// refresh the mouse-mode label once the real mode is known. Opaque text
    /// overwrite avoids any flash in the status bar.
    fn update_mouse_mode(&mut self) {
        let mut f = fb::frame();
        let clock_w = 23 * self.cell;
        let clock_x = self.w - self.sp(16) - clock_w;
        let mode_x = clock_x - self.sp(18) - MODE_W * self.cell;
        let y = (self.topbar_h - self.cell) / 2;
        let (mode, color) = mouse_mode();
        f.text_bg(mode_x, y, mode, color, C_BAR);
    }

    fn set_hover(&mut self, x: i32, y: i32) {
        if self.dragging {
            return;
        }
        let new_btn = self.hit_button(x, y);
        let new_close = self.hit_close(x, y);
        if new_btn == self.hover_btn && new_close == self.hover_close {
            return;
        }
        let old_btn = self.hover_btn;
        let old_close = self.hover_close;
        self.hover_btn = new_btn;
        self.hover_close = new_close;

        let mut f = fb::frame();
        if old_btn >= 0 && old_btn != new_btn {
            self.draw_button(&mut f, old_btn as usize);
        }
        if new_btn >= 0 && new_btn != old_btn {
            self.draw_button(&mut f, new_btn as usize);
        }
        if old_close != new_close && self.win_visible {
            self.draw_close_button(&mut f, new_close);
        }
    }

    fn on_press(&mut self, x: i32, y: i32, shell: &mut Shell) {
        if self.hit_close(x, y) {
            self.hide_window();
            return;
        }
        if self.win_visible && Self::hit_rect(x, y, self.min_rect()) {
            self.hide_window();
            return;
        }
        if self.win_visible && Self::hit_rect(x, y, self.max_rect()) {
            self.toggle_maximize();
            return;
        }
        if self.win_visible && !self.maximized
            && x >= self.win_x + self.win_w - self.sp(18)
            && x < self.win_x + self.win_w
            && y >= self.win_y + self.win_h - self.sp(18)
            && y < self.win_y + self.win_h
        {
            self.resizing = true;
            return;
        }

        let btn = self.hit_button(x, y);
        if btn >= 0 {
            match BTNS[btn as usize].action {
                BtnAction::App(app) => {
                    if self.win_visible && self.active_app == app {
                        self.hide_window();
                    } else if self.win_visible {
                        self.switch_to(app);
                    } else {
                        self.active_app = app;
                        self.show_window();
                    }
                }
                BtnAction::Command(cmd) => {
                    if !self.win_visible {
                        self.active_app = AppKind::Terminal;
                        self.show_window();
                    } else if self.active_app != AppKind::Terminal {
                        self.switch_to(AppKind::Terminal);
                    }
                    shell.submit(cmd);
                }
            }
            return;
        }

        // Start dragging when the title bar is pressed.
        if self.win_visible && !Self::hit_rect(x, y, self.close_rect())
            && !Self::hit_rect(x, y, self.max_rect())
            && !Self::hit_rect(x, y, self.min_rect())
            && !self.maximized
            && x >= self.win_x
            && x < self.win_x + self.win_w
            && y >= self.win_y
            && y < self.win_y + self.title_h
        {
            self.dragging = true;
            self.drag_dx = x - self.win_x;
            self.drag_dy = y - self.win_y;
            return;
        }

        // Clicks inside the active app.
        if let Some((lx, ly)) = self.app_local(x, y) {
            match self.active_app {
                AppKind::Paint => {
                    let action = apps::paint_press(&mut self.paint, lx, ly);
                    match action {
                        PaintAction::Full => {
                            apps::paint_render(&self.paint);
                            self.present_full();
                        }
                        PaintAction::Rect(rx, ry, rw, rh) => {
                            let (ax, ay, dw, dh) = self.app_rect();
                            let mut f = fb::frame();
                            apps::present_rect_fit(&mut f, ax, ay, dw, dh, rx, ry, rw, rh);
                        }
                        PaintAction::Save => self.paint_save_flow(),
                        PaintAction::None => {}
                    }
                }
                AppKind::Files => {
                    if apps::files_press(&mut self.files, lx, ly) {
                        apps::files_render(&self.files);
                        self.present_full();
                    }
                }
                AppKind::Snake => {
                    let ticks = TICKS.load(Ordering::Relaxed);
                    if apps::snake_click(&mut self.snake, lx, ly, ticks) {
                        apps::snake_render(&self.snake);
                        self.present_full();
                    }
                }
                _ => {}
            }
        }
    }

    fn on_release(&mut self, x: i32, y: i32) {
        self.dragging = false;
        self.resizing = false;
        if self.win_visible && self.active_app == AppKind::Files {
            if let Some((lx, ly)) = self.app_local(x, y) {
                if apps::files_release(&mut self.files, lx, ly) {
                    apps::files_render(&self.files);
                    self.present_full();
                }
            }
        }
        apps::paint_release(&mut self.paint);
    }

    fn drag_to(&mut self, x: i32, y: i32) {
        if self.resizing {
            self.resize_to(x, y);
            return;
        }
        if !self.dragging {
            return;
        }
        let min_x = self.win_pad;
        let max_x = (self.w - self.win_w - self.win_pad).max(min_x);
        let min_y = self.topbar_h + self.win_pad;
        let max_y = (self.h - self.dock_h - self.win_h - self.win_pad).max(min_y);
        let nx = (x - self.drag_dx).clamp(min_x, max_x);
        let ny = (y - self.drag_dy).clamp(min_y, max_y);
        if nx == self.win_x && ny == self.win_y {
            return;
        }
        let ox = self.win_x;
        let oy = self.win_y;
        let bw = self.win_w + self.shadow;
        let bh = self.win_h + self.shadow;
        self.win_x = nx;
        self.win_y = ny;
        let mut f = fb::frame();
        // Blit the existing window (chrome + active app pixels) to the new
        // spot, then clear only the strips of the old box that were uncovered.
        f.copy_rect(ox, oy, nx, ny, bw, bh);
        self.clear_exposed(&mut f, ox, oy, bw, bh, nx, ny);
        let (vx, vy, vw, vh) = self.viewport();
        f.console_viewport(vx, vy, vw, vh);
    }
}

/// Prepare the console text viewport and paint the initial desktop.
/// Must be called right after `fb::init` and before any boot messages are
/// printed, so the text grid is created with the terminal's geometry.
pub fn init() {
    apps::init();
    let (w, h) = fb::screen_size();
    let gui = Gui::new(w, h);
    // Paint the complete desktop once, before any boot messages are printed.
    // Boot text and the shell prompt then appear incrementally inside the
    // already-painted terminal window, so nothing has to be repainted.
    let mut f = fb::frame();
    gui.paint(&mut f);
    let (vx, vy, vw, vh) = gui.viewport();
    f.console_viewport(vx, vy, vw, vh);
}

fn draw_first_boot(fields: &[String], active: usize, message: &str) {
    let (sw, sh) = fb::screen_size();
    let s = fb::ui_scale_milli(sw, sh);
    let sp = |px: i32| fb::scale_px(px, s);
    let cell = fb::cell_size().0.max(8) as i32;
    let (sw, sh) = (sw as i32, sh as i32);
    let cw = sp(620).min(sw - sp(16));
    let ch = sp(520).min(sh - sp(16));
    let x = (sw - cw) / 2;
    let y = (sh - ch) / 2;
    let mut f = fb::frame();
    f.rect(0, 0, sw, sh, 0x07111D);
    f.rect(x + sp(8), y + sp(10), cw, ch, 0x03070C);
    f.rect(x, y, cw, ch, 0x111E2B);
    f.rect(x, y, cw, sp(58), 0x1D344A);
    f.text(x + sp(24), y + (sp(58) - cell) / 2, "RustOS first-time setup", 0xEAF5FF);
    f.text(x + sp(30), y + sp(82), "Set the root password.", 0xAFC2D5);
    f.text(x + sp(30), y + sp(112), "Create the first user account.", 0xAFC2D5);
    f.text(x + sp(30), y + sp(136), "Desktop starts as the first user.", 0xAFC2D5);
    let labels = ["Root password", "Confirm root password", "First username", "User password", "Confirm user password"];
    let label_gap = sp(18).max(cell + sp(2));
    for (i, label) in labels.iter().enumerate() {
        let fy = y + sp(158) + i as i32 * sp(58);
        f.text(x + sp(30), fy, label, if i == active { 0x65C8FF } else { 0xD0DCE8 });
        let box_h = sp(30).max(cell + sp(8));
        f.rect(x + sp(28), fy + label_gap, cw - sp(56), box_h, if i == active { 0x19344A } else { 0x172633 });
        let shown = if matches!(i, 0 | 1 | 3 | 4) { "*".repeat(fields[i].len()) } else { fields[i].clone() };
        f.text(x + sp(40), fy + label_gap + (box_h - cell) / 2, &shown, 0xF4F8FC);
    }
    f.text(x + sp(30), y + sp(458), "Tab/Enter: next. Backspace: edit.", 0x8FA5BA);
    f.text(x + sp(30), y + sp(482), "Enter on final field to finish.", 0x8FA5BA);
    if !message.is_empty() { f.text(x + sp(30), y + sp(506), message, 0xFF8C9B); }
    drop(f);
    let _ = fb::present_if_dirty();
}

/// Run the first-boot account wizard before the normal shell starts.
pub fn first_boot_setup() {
    let mut fields = alloc::vec![String::new(), String::new(), String::new(), String::new(), String::new()];
    let mut active = 0usize;
    let mut message = String::new();
    draw_first_boot(&fields, active, &message);
    crate::kprintln!("RustOS first-boot setup: set the root password and create the default user.");
    loop {
        let key = keyboard::pop().or_else(crate::serial::try_read);
        if let Some(c) = key {
            message.clear();
            if c == b'\t' { active = (active + 1) % fields.len(); }
            else if c == b'\n' || c == b'\r' {
                if fields[active].is_empty() { message.push_str("This field cannot be empty."); }
                else if active + 1 < fields.len() { active += 1; }
                else if fields[0] != fields[1] { active = 1; message.push_str("Root passwords do not match."); }
                else if fields[3] != fields[4] { active = 4; message.push_str("User passwords do not match."); }
                else {
                    match crate::users::initialize(&fields[0], &fields[2], &fields[3]) {
                        Ok(()) => {
                            crate::kprintln!("Initial accounts created. Starting the {} session.", fields[2]);
                            return;
                        }
                        Err(e) => { message.push_str(e); }
                    }
                }
            } else if c == 8 || c == 127 { fields[active].pop(); }
            else if (0x20..0x7f).contains(&c) && fields[active].len() < 32 { fields[active].push(c as char); }
            draw_first_boot(&fields, active, &message);
        }
        cpu_int::enable_and_hlt();
    }
}

/// Main desktop event loop: routes keyboard/serial input, updates apps and
/// handles mouse clicks, drawing and window dragging.
pub fn run(shell: &mut Shell) -> ! {
    let (w, h) = fb::screen_size();
    let mut gui = Gui::new(w, h);
    gui.update_mouse_mode();

    let mut prev_left = mouse::BUTTONS.load(Ordering::Relaxed) & 1 != 0;
    let mut last_cursor = (i32::MIN, i32::MIN);
    let mut last_second = u64::MAX;

    loop {
        // Apply a queued runtime resolution switch between frames.
        if let Some((rw, rh)) = crate::display::take_request() {
            let _ = fb::take_relayout_request();
            match crate::display::set_mode(rw, rh) {
                Ok(mode) => {
                    let old_is_rgb = fb::is_rgb();
                    if fb::resize_mode(&mode) {
                        crate::config::save_res(mode.width, mode.height);
                        apps::reformat_paint(old_is_rgb, mode.is_rgb);
                        gui.relayout(mode.width, mode.height);
                        gui.prepare_app();
                        {
                            let mut f = fb::frame();
                            gui.paint(&mut f);
                            let (vx, vy, vw, vh) = gui.viewport();
                            f.console_viewport(vx, vy, vw, vh);
                        }
                        crate::kprintln!(
                            "res: resolution changed to {}x{} ({}, {}% scale)",
                            mode.width,
                            mode.height,
                            crate::display::backend_name(),
                            gui.scale_milli / 10
                        );
                        shell.print_prompt();
                        last_cursor = (i32::MIN, i32::MIN);
                        prev_left = mouse::BUTTONS.load(Ordering::Relaxed) & 1 != 0;
                    } else {
                        crate::kprintln!("res: framebuffer resize failed");
                    }
                }
                Err(e) => crate::kprintln!("res: {}", e),
            }
        } else if fb::take_relayout_request() {
            let (cw, ch) = fb::screen_size();
            fb::rescale_current();
            gui.relayout(cw, ch);
            gui.prepare_app();
            {
                let mut f = fb::frame();
                gui.paint(&mut f);
                let (vx, vy, vw, vh) = gui.viewport();
                f.console_viewport(vx, vy, vw, vh);
            }
            let (fs, cs) = fb::current_scales();
            let mode = if fb::scale_override().is_some() { "manual" } else { "auto" };
            crate::kprintln!(
                "scale: {}% ({}, {}x{}, font {}x, cursor {}x)",
                gui.scale_milli / 10,
                mode,
                cw,
                ch,
                fs,
                cs
            );
            shell.print_prompt();
            last_cursor = (i32::MIN, i32::MIN);
            prev_left = mouse::BUTTONS.load(Ordering::Relaxed) & 1 != 0;
        }

        let ticks = TICKS.load(Ordering::Relaxed);

        // Keyboard: Snake consumes keys while it is the visible app; every
        // other key goes to the shared shell line editor.
        while let Some(c) = keyboard::pop() {
            if gui.win_visible && gui.active_app == AppKind::Terminal && c == keyboard::KEY_COPY {
                fb::terminal_copy_selection();
            } else if gui.win_visible && gui.active_app == AppKind::Terminal && c == keyboard::KEY_PASTE {
                for byte in fb::terminal_paste() {
                    shell.feed(byte);
                }
            } else if gui.win_visible && gui.active_app == AppKind::Terminal && c == keyboard::KEY_PAGE_UP {
                fb::scroll_console(12);
            } else if gui.win_visible && gui.active_app == AppKind::Terminal && c == keyboard::KEY_PAGE_DOWN {
                fb::scroll_console(-12);
            } else if gui.win_visible
                && gui.active_app == AppKind::Paint
                && apps::paint_dialog_open(&gui.paint)
            {
                match apps::paint_key(&mut gui.paint, c) {
                    PaintAction::Full => {
                        apps::paint_render(&gui.paint);
                        gui.present_full();
                    }
                    PaintAction::Save => gui.paint_save_flow(),
                    _ => {}
                }
            } else if gui.win_visible && gui.active_app == AppKind::Files {
                if apps::files_key(&mut gui.files, c) {
                    apps::files_render(&gui.files);
                    gui.present_full();
                }
            } else if gui.win_visible && gui.active_app == AppKind::Snake {
                if apps::snake_key(&mut gui.snake, c, ticks) {
                    apps::snake_render(&gui.snake);
                    gui.present_full();
                }
            } else {
                shell.feed(c);
            }
        }
        if let Some(c) = crate::serial::try_read() {
            shell.feed(c);
        }

        // Refresh the RTC clock once per second (status bar + Clock app).
        let sec = ticks / TIMER_HZ;
        if sec != last_second {
            last_second = sec;
            gui.update_clock();
            if gui.win_visible && gui.active_app == AppKind::Clock {
                apps::clock_render();
                gui.present_full();
            }
        }

        // Live app updates.
        if gui.win_visible {
            match gui.active_app {
                AppKind::Monitor => {
                    if apps::monitor_tick(&mut gui.monitor, ticks) {
                        apps::monitor_render(&gui.monitor);
                        gui.present_full();
                    }
                }
                AppKind::Snake => {
                    if apps::snake_auto_step(&mut gui.snake, ticks) {
                        apps::snake_render(&gui.snake);
                        gui.present_full();
                    }
                }
                _ => {}
            }
        }

        // Mouse position and button edges.
        let (cx, cy) = fb::cursor_pos().unwrap_or((0, 0));
        let cx = cx as i32;
        let cy = cy as i32;
        let left = mouse::BUTTONS.load(Ordering::Relaxed) & 1 != 0;
        let moved = last_cursor != (cx, cy);
        let wheel = mouse::take_wheel_delta();
        if wheel != 0 && gui.win_visible && gui.active_app == AppKind::Terminal {
            let (vx, vy, vw, vh) = gui.viewport();
            if cx >= vx && cy >= vy && cx < vx + vw && cy < vy + vh {
                fb::scroll_console(wheel.saturating_mul(3));
            }
        }

        if left && !prev_left {
            gui.on_press(cx, cy, shell);
            if gui.win_visible && gui.active_app == AppKind::Terminal {
                let (vx, vy, vw, vh) = gui.viewport();
                if cx >= vx && cy >= vy && cx < vx + vw && cy < vy + vh {
                    fb::terminal_selection_start(cx, cy);
                }
            }
        }
        if (gui.dragging || gui.resizing) && moved {
            gui.drag_to(cx, cy);
        }
        if left && moved && gui.win_visible && gui.active_app == AppKind::Files {
            if let Some((lx, ly)) = gui.app_local(cx, cy) {
                apps::files_drag(&mut gui.files, lx, ly);
            }
        }
        if left && moved && gui.win_visible && gui.active_app == AppKind::Terminal {
            fb::terminal_selection_update(cx, cy);
        }
        // Continuous brush stroke while dragging inside the Paint canvas.
        if left
            && moved
            && !gui.dragging
            && gui.win_visible
            && gui.active_app == AppKind::Paint
        {
            if let Some((lx, ly)) = gui.app_local(cx, cy) {
                if let Some((rx, ry, rw, rh)) = apps::paint_drag(&mut gui.paint, lx, ly) {
                    let (ax, ay, dw, dh) = gui.app_rect();
                    let mut f = fb::frame();
                    apps::present_rect_fit(&mut f, ax, ay, dw, dh, rx, ry, rw, rh);
                }
            }
        }
        if !left && prev_left {
            fb::terminal_selection_end();
            gui.on_release(cx, cy);
        }
        if !gui.dragging && moved {
            gui.set_hover(cx, cy);
        }
        last_cursor = (cx, cy);
        prev_left = left;

        let _ = fb::take_dirty();
        let _ = fb::present_if_dirty();
        cpu_int::enable_and_hlt();
    }
}
