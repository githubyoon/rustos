//! Framebuffer desktop environment: a modern top panel, adaptive app dock and
//! a draggable window hosting built-in apps (Terminal, Files, Paint, Clock,
//! System Monitor, Snake, Settings). Title-bar double-click and dragging a
//! window up to the top edge enter fullscreen.
//!
//! Everything is painted straight into the GOP framebuffer (no compositor,
//! no firmware calls after `ExitBootServices`). The apps render into an
//! off-screen buffer and are presented in one pass, and window drags blit
//! existing pixels, so updates do not flash blank frames.

use core::sync::atomic::Ordering;
use alloc::string::String;

use crate::apps::{
    self, FilesState, MonitorState, PaintAction, PaintState, SettingsAction, SettingsState,
    SnakeState, APP_H, APP_W,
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

// Palette (0xRRGGBB) — modern dark "midnight glass" look.
const C_BAR: u32 = 0x0B1220;
const C_DOCK: u32 = 0x0E1626;
const C_BAR_LINE: u32 = 0x1D2A42;
const C_TEXT: u32 = 0xF4F7FC;
const C_DIM: u32 = 0x91A1B9;
const C_ACCENT: u32 = 0x5AAEFF;
const C_WIN_BG: u32 = 0x0E1524;
const C_WIN_BORDER: u32 = 0x2C3C59;
const C_TITLE: u32 = 0x121C2F;
const C_TITLE_SEP: u32 = 0x1F2D46;
const C_SHADOW: u32 = 0x03050A;
const C_PANEL: u32 = 0x101828;
const C_PANEL_BORDER: u32 = 0x293858;
const C_PILL: u32 = 0x141F34;

const C_BTN: u32 = 0x131C2E;
const C_BTN_BORDER: u32 = 0x26344E;
const C_BTN_HOVER: u32 = 0x1C2A44;
const C_BTN_HOVER_BORDER: u32 = 0x4DA8FF;
const C_BTN_ACCENT: u32 = 0x17365E;
const C_BTN_ACCENT_BORDER: u32 = 0x4DA8FF;
const C_BTN_ACCENT_HOVER: u32 = 0x1E4475;
const C_BTN_DANGER_TEXT: u32 = 0xF3B8C0;
const C_BTN_DANGER_HOVER: u32 = 0x3D1B25;
const C_BTN_DANGER_HOVER_BORDER: u32 = 0xE5525F;

// Vertical alignment of wallpaper gradient bands.
const WALL_BAND: i32 = 6;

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
    Settings,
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
            AppKind::Settings => "Settings - RustOS      ",
        }
    }

    /// Short label used by the dock and application launcher.
    fn label(self) -> &'static str {
        match self {
            AppKind::Terminal => "Terminal",
            AppKind::Files => "Files",
            AppKind::Paint => "Paint",
            AppKind::Clock => "Clock",
            AppKind::Monitor => "Monitor",
            AppKind::Snake => "Snake",
            AppKind::Settings => "Settings",
        }
    }

    /// Accent colour used for the window title icon and dock indicator.
    fn color(self) -> u32 {
        match self {
            AppKind::Terminal => 0x38BDF8,
            AppKind::Files => 0xFBBF24,
            AppKind::Paint => 0xF472B6,
            AppKind::Clock => 0xA78BFA,
            AppKind::Monitor => 0x34D399,
            AppKind::Snake => 0xA3E635,
            AppKind::Settings => 0xE2E8F0,
        }
    }
}

/// Applications shown in the launcher popup (and reachable from there only;
/// the taskbar itself stays limited to the launcher + active window).
const MENU_APPS: [AppKind; 7] = [
    AppKind::Terminal,
    AppKind::Files,
    AppKind::Paint,
    AppKind::Clock,
    AppKind::Monitor,
    AppKind::Snake,
    AppKind::Settings,
];

/// System commands in the launcher footer: (label, shell command, danger).
const MENU_CMDS: [(&str, &str, bool); 4] = [
    ("Help", "help", false),
    ("Clear", "clear", false),
    ("Reboot", "reboot", true),
    ("Shutdown", "shutdown", true),
];

const DOCK_MAX_BUTTONS: usize = 2;

#[derive(Clone, Copy)]
struct DockLayout {
    rects: [(i32, i32, i32, i32); DOCK_MAX_BUTTONS],
    count: usize,
    pad: i32,
}

#[derive(Clone, Copy)]
struct LauncherLayout {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    scale: i32,
    text_scale: i32,
    app_rects: [(i32, i32, i32, i32); MENU_APPS.len()],
    cmd_rects: [(i32, i32, i32, i32); MENU_CMDS.len()],
}

#[derive(Clone, Copy)]
struct Layout {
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
    dock_y: i32,
    btn_y: i32,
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
    fullscreen: bool,
    pre_fullscreen_max: bool,
    win_visible: bool,

    active_app: AppKind,
    files: FilesState,
    paint: PaintState,
    monitor: MonitorState,
    snake: SnakeState,
    settings: SettingsState,

    dragging: bool,
    resizing: bool,
    drag_dx: i32,
    drag_dy: i32,
    last_title_click_tick: u64,
    last_title_click_pos: (i32, i32),
    hover_btn: i32,
    hover_launch: i32,
    hover_min: bool,
    hover_max: bool,
    hover_close: bool,

    dock_y: i32,
    btn_y: i32,
    launcher_open: bool,

    clock_buf: [u8; 32],
    clock_len: usize,
    wallpaper: usize,
    user_uid: u32,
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

fn compute_layout(w: i32, h: i32, cell: i32) -> Layout {
    let s = fb::ui_scale_milli(w.max(1) as usize, h.max(1) as usize);
    let sp = |px: i32| fb::scale_px(px, s);
    // The taskbar keeps at least the 100% scale and a 16px font cell so it
    // stays legible and anchored on-screen when the rest of the UI is scaled
    // down. Its reserved height is always part of the desktop layout.
    let dock_scale = s.max(1000);
    let dsp = |px: i32| fb::scale_px(px, dock_scale);
    let dock_cell = cell.max(16);
    let dock_btn_h = dsp(BTN_H).max(dock_cell + dsp(8));
    let dock_h = dsp(DOCK_H).max(dock_btn_h + dsp(16));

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
    }
    .max(1);
    let win_x = (w - win_w) / 2;
    let win_y = topbar_h + (avail_h - win_h) / 2;

    let dock_y = h - dock_h;
    let btn_y = dock_y + (dock_h - dock_btn_h) / 2;

    Layout {
        scale_milli: s,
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
    }
}

impl Gui {
    fn new(w: usize, h: usize) -> Self {
        let w = w as i32;
        let h = h as i32;
        let cell = fb::cell_size().0.max(8) as i32;
        let l = compute_layout(w, h, cell);
        let ticks = TICKS.load(Ordering::Relaxed);
        let mut gui = Gui {
            w,
            h,
            cell,
            scale_milli: l.scale_milli,
            topbar_h: l.topbar_h,
            dock_h: l.dock_h,
            title_h: l.title_h,
            btn_h: l.btn_h,
            close_w: l.close_w,
            close_h: l.close_h,
            win_pad: l.win_pad,
            border: l.border,
            shadow: l.shadow,
            outline_t: l.outline_t,
            bar_line_h: l.bar_line_h,
            accent_w: l.accent_w,
            sep_h: l.sep_h,
            wall_band: l.wall_band,
            win_x: l.win_x,
            win_y: l.win_y,
            win_w: l.win_w,
            win_h: l.win_h,
            normal_rect: (l.win_x, l.win_y, l.win_w, l.win_h),
            maximized: false,
            fullscreen: false,
            pre_fullscreen_max: false,
            win_visible: true,
            active_app: AppKind::Terminal,
            files: FilesState::new(),
            paint: PaintState::new(),
            monitor: MonitorState::new(),
            snake: SnakeState::new(ticks),
            settings: SettingsState::new(),
            dragging: false,
            resizing: false,
            drag_dx: 0,
            drag_dy: 0,
            last_title_click_tick: 0,
            last_title_click_pos: (-1, -1),
            hover_btn: -1,
            hover_launch: -1,
            hover_min: false,
            hover_max: false,
            hover_close: false,
            dock_y: l.dock_y,
            btn_y: l.btn_y,
            launcher_open: false,
            clock_buf: [0; 32],
            clock_len: 0,
            wallpaper: crate::config::wallpaper(),
            user_uid: crate::users::current_uid(),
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
        let l = compute_layout(w, h, cell);
        self.w = w;
        self.h = h;
        self.cell = cell;
        self.scale_milli = l.scale_milli;
        self.topbar_h = l.topbar_h;
        self.dock_h = l.dock_h;
        self.title_h = l.title_h;
        self.btn_h = l.btn_h;
        self.close_w = l.close_w;
        self.close_h = l.close_h;
        self.win_pad = l.win_pad;
        self.border = l.border;
        self.shadow = l.shadow;
        self.outline_t = l.outline_t;
        self.bar_line_h = l.bar_line_h;
        self.accent_w = l.accent_w;
        self.sep_h = l.sep_h;
        self.wall_band = l.wall_band;
        self.win_x = l.win_x;
        self.win_y = l.win_y;
        self.win_w = l.win_w;
        self.win_h = l.win_h;
        self.normal_rect = (l.win_x, l.win_y, l.win_w, l.win_h);
        self.maximized = false;
        self.fullscreen = false;
        self.pre_fullscreen_max = false;
        self.last_title_click_tick = 0;
        self.last_title_click_pos = (-1, -1);
        self.dock_y = l.dock_y;
        self.btn_y = l.btn_y;
        self.hover_btn = -1;
        self.hover_launch = -1;
        self.launcher_open = false;
        self.hover_min = false;
        self.hover_max = false;
        self.hover_close = false;
        self.dragging = false;
        self.resizing = false;
    }

    #[inline]
    fn sp(&self, px: i32) -> i32 {
        fb::scale_px(px, self.scale_milli)
    }

    #[inline]
    fn dock_scale(&self) -> i32 {
        self.scale_milli.max(1000)
    }

    #[inline]
    fn dsp(&self, px: i32) -> i32 {
        fb::scale_px(px, self.dock_scale())
    }

    #[inline]
    fn dock_cell(&self) -> i32 {
        self.cell.max(16)
    }

    fn dock_btn_h(&self) -> i32 {
        self.dsp(BTN_H).max(self.dock_cell() + self.dsp(8))
    }

    /// Current taskbar geometry: an Apps launcher button, plus the active app
    /// button while a window is visible. Both are recomputed from `dock_scale`
    /// so the bar stays legible and inside the screen at any UI scale.
    fn dock_layout(&self) -> DockLayout {
        let cell = self.dock_cell();
        let mut pad = self.dsp(16);
        let mut gap = self.dsp(8);
        let min_pad = 2;
        let min_gap = 2;
        let count = if self.win_visible { 2 } else { 1 };
        let mut total;
        loop {
            let w0 = 4 * cell + pad * 2;
            let w1 = 8 * cell + pad * 2;
            total = w0 + if count > 1 { gap + w1 } else { 0 };
            if total <= self.w - self.dsp(8) || (pad <= min_pad && gap <= min_gap) {
                break;
            }
            if pad > min_pad {
                pad = (pad - 2).max(min_pad);
            }
            if gap > min_gap {
                gap = (gap - 1).max(min_gap);
            }
        }
        let mut rects = [(0, 0, 0, 0); DOCK_MAX_BUTTONS];
        let mut x = ((self.w - total) / 2).max(self.dsp(4));
        let y = self.btn_y;
        let h = self.dock_btn_h();
        rects[0] = (x, y, 4 * cell + pad * 2, h);
        x += rects[0].2 + gap;
        if count == 2 {
            rects[1] = (x, y, 8 * cell + pad * 2, h);
        }
        DockLayout {
            rects,
            count,
            pad: self.dsp(8).max(4),
        }
    }

    fn dock_hit(&self, x: i32, y: i32) -> i32 {
        if self.fullscreen || y < self.btn_y || y >= self.btn_y + self.dock_btn_h() {
            return -1;
        }
        let l = self.dock_layout();
        for i in 0..l.count {
            let (rx, ry, rw, rh) = l.rects[i];
            if x >= rx && x < rx + rw && y >= ry && y < ry + rh {
                return i as i32;
            }
        }
        -1
    }

    /// Popup launcher geometry above the taskbar. It prefers the dock scale
    /// but shrinks (down to 90%) when the screen is too small for the panel.
    fn launcher_layout(&self) -> LauncherLayout {
        let mut ms = self.dock_scale().clamp(1000, 1600);
        let mut panel_w;
        let mut panel_h;
        loop {
            let ts = ((2 * ms + 500) / 1000).clamp(2, 3);
            let tcell = 8 * ts;
            let pad = fb::scale_px(20, ms);
            let gap = fb::scale_px(10, ms);
            let cmd_gap = fb::scale_px(8, ms);
            let min_tile = 8 * tcell + fb::scale_px(20, ms);
            let min_cmd = 8 * tcell + fb::scale_px(16, ms);
            let grid_need = 4 * min_tile + 3 * gap + 2 * pad;
            let cmd_need = 4 * min_cmd + 3 * cmd_gap + 2 * pad;
            panel_w = fb::scale_px(620, ms).max(grid_need).max(cmd_need);
            panel_h = fb::scale_px(352, ms);
            if (panel_w <= self.w - 16 && panel_h <= self.dock_y - 8) || ms <= 600 {
                break;
            }
            ms -= 50;
        }
        let msp = |px: i32| fb::scale_px(px, ms);
        let ts = ((2 * ms + 500) / 1000).clamp(2, 3);
        let tcell = 8 * ts;
        let w = panel_w;
        let h = panel_h;
        let x = (self.w - w) / 2;
        let y = (self.dock_y - msp(10) - h).max(msp(8));
        let pad = msp(20);
        let gap = msp(10);
        let inner = w - pad * 2;
        let tile_w = ((inner - gap * 3) / 4).max(8 * tcell + msp(20));
        let tile_h = msp(86);
        let grid_y = y + msp(64);
        let mut app_rects = [(0, 0, 0, 0); MENU_APPS.len()];
        for i in 0..MENU_APPS.len() {
            let col = i % 4;
            let row = i / 4;
            app_rects[i] = (
                x + pad + col as i32 * (tile_w + gap),
                grid_y + row as i32 * (tile_h + gap),
                tile_w,
                tile_h,
            );
        }
        let cmd_gap = msp(8);
        let cmd_w = ((inner - cmd_gap * 3) / 4).max(8 * tcell + msp(16));
        let cmd_y = y + msp(296);
        let cmd_h = msp(40);
        let mut cmd_rects = [(0, 0, 0, 0); MENU_CMDS.len()];
        for i in 0..MENU_CMDS.len() {
            cmd_rects[i] = (
                x + pad + i as i32 * (cmd_w + cmd_gap),
                cmd_y,
                cmd_w,
                cmd_h,
            );
        }
        LauncherLayout {
            x,
            y,
            w,
            h,
            scale: ms,
            text_scale: ts,
            app_rects,
            cmd_rects,
        }
    }

    fn launcher_hit(&self, x: i32, y: i32) -> i32 {
        if !self.launcher_open || self.fullscreen {
            return -1;
        }
        let l = self.launcher_layout();
        for i in 0..MENU_APPS.len() {
            let (rx, ry, rw, rh) = l.app_rects[i];
            if x >= rx && x < rx + rw && y >= ry && y < ry + rh {
                return i as i32;
            }
        }
        for i in 0..MENU_CMDS.len() {
            let (rx, ry, rw, rh) = l.cmd_rects[i];
            if x >= rx && x < rx + rw && y >= ry && y < ry + rh {
                return (MENU_APPS.len() + i) as i32;
            }
        }
        -1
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

    fn paint_ctrl(&self, f: &mut Frame, rect: (i32, i32, i32, i32), kind: u8, hovered: bool) {
        let (x, y, w, h) = rect;
        let d = w.min(h);
        let cx = x + (w - d) / 2;
        let cy = y + (h - d) / 2;
        let (fill, border, icon) = match kind {
            3 => {
                if hovered {
                    (0xE5484D, 0xE5484D, 0xFFFFFF)
                } else {
                    (0x1B2538, 0x2C3A54, 0xE6EDF7)
                }
            }
            _ => {
                if hovered {
                    (0x2B3A54, C_ACCENT, 0xFFFFFF)
                } else {
                    (0x1B2538, 0x2C3A54, 0xC9D4E5)
                }
            }
        };
        f.round_rect(cx, cy, d, d, d / 2, fill);
        f.round_outline(cx, cy, d, d, d / 2, self.outline_t.max(1), border);
        let t = self.outline_t.max(1);
        let mid_x = cx + d / 2;
        let mid_y = cy + d / 2;
        match kind {
            1 => {
                let lw = (d * 36 / 100).max(6);
                f.rect(mid_x - lw / 2, mid_y - t / 2, lw, t, icon);
            }
            2 => {
                let s = (d * 32 / 100).max(8);
                f.outline(mid_x - s / 2, mid_y - s / 2, s, s, t, icon);
            }
            _ => {
                let s = (d * 28 / 100).max(7);
                let sx = mid_x - s / 2;
                let sy = mid_y - s / 2;
                for i in 0..s {
                    f.rect(sx + i, sy + i, t, t, icon);
                    f.rect(sx + i, sy + s - 1 - i, t, t, icon);
                }
            }
        }
    }

    fn draw_window_controls(&self, f: &mut Frame) {
        self.paint_ctrl(f, self.min_rect(), 1, self.hover_min);
        self.paint_ctrl(f, self.max_rect(), 2, self.hover_max);
        self.paint_ctrl(f, self.close_rect(), 3, self.hover_close);
    }

    fn toggle_maximize(&mut self) {
        let (ox, oy, ow, oh) = (self.win_x, self.win_y, self.win_w, self.win_h);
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
        // Restoring shrinks the frame: wipe the old maximized box (and its
        // shadow) back to wallpaper first so no chrome is left behind.
        {
            let mut f = fb::frame();
            self.paint_wallpaper_rect(
                &mut f,
                ox,
                oy,
                ow + self.shadow,
                oh + self.shadow,
            );
        }
        self.show_window();
    }

    fn repaint_all(&self) {
        let mut f = fb::frame();
        self.paint(&mut f);
        let (vx, vy, vw, vh) = self.viewport();
        f.console_viewport(vx, vy, vw, vh);
    }

    fn enter_fullscreen(&mut self) {
        if self.fullscreen || !self.win_visible {
            return;
        }
        self.pre_fullscreen_max = self.maximized;
        if !self.maximized {
            self.normal_rect = (self.win_x, self.win_y, self.win_w, self.win_h);
        }
        self.maximized = false;
        self.fullscreen = true;
        self.dragging = false;
        self.last_title_click_tick = 0;
        self.last_title_click_pos = (-1, -1);
        self.resizing = false;
        self.launcher_open = false;
        self.hover_launch = -1;
        self.hover_btn = -1;
        self.hover_min = false;
        self.hover_max = false;
        self.hover_close = false;
        self.win_x = 0;
        self.win_y = 0;
        self.win_w = self.w;
        self.win_h = self.h;
        self.repaint_all();
    }

    fn exit_fullscreen(&mut self) {
        if !self.fullscreen {
            return;
        }
        self.fullscreen = false;
        if self.pre_fullscreen_max {
            self.maximized = true;
            self.win_x = self.win_pad;
            self.win_y = self.topbar_h + self.win_pad;
            self.win_w = (self.w - self.win_pad * 2).max(1);
            self.win_h = (self.h - self.dock_h - self.win_y - self.win_pad).max(1);
        } else {
            self.maximized = false;
            (self.win_x, self.win_y, self.win_w, self.win_h) = self.normal_rect;
        }
        self.pre_fullscreen_max = false;
        self.hover_btn = -1;
        self.hover_min = false;
        self.hover_max = false;
        self.hover_close = false;
        self.repaint_all();
    }

    fn toggle_fullscreen(&mut self) {
        if self.fullscreen {
            self.exit_fullscreen();
        } else {
            self.enter_fullscreen();
        }
    }

    fn resize_to(&mut self, x: i32, y: i32) {
        let min_w = self.sp(480).min(self.w - self.win_pad * 2).max(1);
        let min_h = self.sp(220).min(self.h - self.topbar_h - self.dock_h - self.win_pad * 2).max(1);
        let nw = (x - self.win_x).clamp(min_w, (self.w - self.win_x - self.win_pad).max(min_w));
        let nh = (y - self.win_y).clamp(min_h, (self.h - self.dock_h - self.win_y - self.win_pad).max(min_h));
        if nw == self.win_w && nh == self.win_h {
            return;
        }
        let (ox, oy, ow, oh) = (self.win_x, self.win_y, self.win_w, self.win_h);
        self.win_w = nw;
        self.win_h = nh;
        self.normal_rect = (self.win_x, self.win_y, self.win_w, self.win_h);
        // Wipe the old frame (including its shadow) back to wallpaper before
        // painting the resized window so shrinking leaves no border trails.
        {
            let mut f = fb::frame();
            self.paint_wallpaper_rect(
                &mut f,
                ox,
                oy,
                ow + self.shadow,
                oh + self.shadow,
            );
        }
        self.show_window();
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
        let pal = crate::config::WALLPAPER_PALETTES[crate::config::wallpaper()];
        let top = self.topbar_h;
        let bottom = (self.h - self.dock_h).max(top + 1);
        let mid = top + (bottom - top) * 42 / 100;
        if y <= mid {
            lerp_rgb(pal[0], pal[1], y - top, (mid - top).max(1))
        } else {
            lerp_rgb(pal[1], pal[2], y - mid, (bottom - mid).max(1))
        }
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
        if !self.fullscreen {
            self.paint_topbar(f);
            self.paint_dock(f);
            if self.launcher_open {
                self.paint_launcher(f);
            }
        }
    }

    fn hint_rect(&self) -> (i32, i32, i32, i32) {
        let title = "No window open";
        let sub = "Open Apps in the taskbar";
        let tw = title.len().max(sub.len()) as i32 * self.cell;
        let w = tw + self.sp(64);
        let h = self.cell * 2 + self.sp(52);
        let top = self.topbar_h;
        let bottom = (self.h - self.dock_h).max(top + 1);
        let x = (self.w - w) / 2;
        let y = top + (bottom - top - h) / 2;
        (x, y, w, h)
    }

    fn paint_hint(&self, f: &mut Frame) {
        // Modern floating card while no window is open.
        let (x, y, w, h) = self.hint_rect();
        let r = self.sp(18).min(h / 2).max(8);
        f.round_rect(x + self.sp(1), y + self.sp(4), w, h, r, C_SHADOW);
        f.round_rect(x, y, w, h, r, C_PANEL);
        f.round_outline(x, y, w, h, r, self.outline_t.max(1), C_PANEL_BORDER);
        let title = "No window open";
        let sub = "Open Apps in the taskbar";
        let tx = x + (w - title.len() as i32 * self.cell) / 2;
        let ty = y + self.sp(16);
        f.text(tx, ty, title, 0xDCE6F5);
        let sx = x + (w - sub.len() as i32 * self.cell) / 2;
        f.text(sx, ty + self.cell + self.sp(10), sub, C_DIM);
    }

    fn paint_desktop(&self, f: &mut Frame) {
        self.paint_wallpaper_rect(f, 0, 0, self.w, self.h);
        if !self.win_visible {
            self.paint_hint(f);
        }
    }

    fn clock_pill(&self) -> (i32, i32, i32, i32) {
        let text_w = 23 * self.cell;
        let pad_x = self.sp(12);
        let pill_w = text_w + pad_x * 2;
        let pill_h = self.cell + self.sp(8);
        let pill_x = self.w - self.sp(16) - pill_w;
        let pill_y = (self.topbar_h - pill_h) / 2;
        (pill_x, pill_y, pill_w, pill_h)
    }

    fn clock_text_origin(&self) -> (i32, i32) {
        let (px, py, _, ph) = self.clock_pill();
        (px + self.sp(12), py + (ph - self.cell) / 2)
    }

    fn mode_pill(&self) -> (i32, i32, i32, i32) {
        let dot = self.sp(7).max(5);
        let pad_l = self.sp(10);
        let gap = self.sp(7);
        let pad_r = self.sp(12);
        let pill_w = pad_l + dot + gap + MODE_W * self.cell + pad_r;
        let pill_h = self.cell + self.sp(8);
        let (cx, _cy, _, _) = self.clock_pill();
        let pill_x = cx - self.sp(10) - pill_w;
        let pill_y = (self.topbar_h - pill_h) / 2;
        (pill_x, pill_y, pill_w, pill_h)
    }

    fn mode_text_origin(&self) -> (i32, i32) {
        let (px, py, _, ph) = self.mode_pill();
        let dot = self.sp(7).max(5);
        let pad_l = self.sp(10);
        let gap = self.sp(7);
        (px + pad_l + dot + gap, py + (ph - self.cell) / 2)
    }

    fn paint_topbar(&self, f: &mut Frame) {
        f.rect(0, 0, self.w, self.topbar_h, C_BAR);
        f.rect(0, self.topbar_h - self.bar_line_h, self.w, self.bar_line_h, C_BAR_LINE);

        // Gradient logo tile + product name + version pill.
        let logo_s = self.sp(26).max(self.cell + self.sp(6));
        let logo_x = self.sp(16);
        let logo_y = (self.topbar_h - logo_s) / 2;
        let lr = self.sp(8).min(logo_s / 2).max(4);
        f.round_rect_gradient(logo_x, logo_y, logo_s, logo_s, lr, 0x38BDF8, 0x6366F1);
        let ltx = logo_x + (logo_s - self.cell) / 2;
        let lty = logo_y + (logo_s - self.cell) / 2;
        f.text(ltx, lty, "R", 0xFFFFFF);

        let text_y = (self.topbar_h - self.cell) / 2;
        let mut x = logo_x + logo_s + self.sp(12);
        f.text(x, text_y, "RustOS", C_TEXT);
        x += 6 * self.cell + self.sp(10);
        let vh = self.cell + self.sp(6);
        let vy = (self.topbar_h - vh) / 2;
        let vw = 4 * self.cell + self.sp(14);
        f.round_rect(x, vy, vw, vh, vh / 2, C_PILL);
        f.round_outline(x, vy, vw, vh, vh / 2, self.outline_t.max(1), C_PANEL_BORDER);
        f.text(x + self.sp(7), text_y, "v0.3", C_DIM);

        // Right side: pointer-mode pill + live RTC clock pill.
        let (cp_x, cp_y, cp_w, cp_h) = self.clock_pill();
        let cpr = cp_h / 2;
        f.round_rect(cp_x, cp_y, cp_w, cp_h, cpr, C_PILL);
        f.round_outline(cp_x, cp_y, cp_w, cp_h, cpr, self.outline_t.max(1), C_PANEL_BORDER);
        let (ctx, cty) = self.clock_text_origin();
        f.text(ctx, cty, self.clock_str(), C_TEXT);

        let (mp_x, mp_y, mp_w, mp_h) = self.mode_pill();
        let mpr = mp_h / 2;
        f.round_rect(mp_x, mp_y, mp_w, mp_h, mpr, C_PILL);
        f.round_outline(mp_x, mp_y, mp_w, mp_h, mpr, self.outline_t.max(1), C_PANEL_BORDER);
        let (mode, color) = mouse_mode();
        let dot = self.sp(7).max(5);
        let dot_x = mp_x + self.sp(10);
        let dot_y = mp_y + (mp_h - dot) / 2;
        f.round_rect(dot_x, dot_y, dot, dot, dot / 2, color);
        let (mtx, mty) = self.mode_text_origin();
        f.text(mtx, mty, mode, color);
    }

    fn paint_dock(&self, f: &mut Frame) {
        let l = self.dock_layout();
        if l.count == 0 {
            return;
        }
        let pad = l.pad;
        let btn_h = self.dock_btn_h();
        let r0 = l.rects[0];
        let rn = l.rects[l.count - 1];
        let x0 = (r0.0 - pad).max(self.dsp(2));
        let x1 = (rn.0 + rn.2 + pad).min(self.w - self.dsp(2));
        let y = self.btn_y - pad;
        let h = btn_h + pad * 2;
        let r = self.dsp(18).min(h / 2).max(6);
        f.round_rect(x0 + self.dsp(1), y + self.dsp(3), x1 - x0, h, r, C_SHADOW);
        f.round_rect(x0, y, x1 - x0, h, r, C_DOCK);
        f.round_outline(x0, y, x1 - x0, h, r, self.outline_t.max(1), C_PANEL_BORDER);
        for i in 0..l.count {
            self.draw_dock_button(f, i);
        }
    }

    fn dock_button_style(&self, idx: usize) -> (u32, u32, u32) {
        let hovered = self.hover_btn == idx as i32;
        if idx == 0 {
            if hovered {
                (C_BTN_ACCENT_HOVER, C_BTN_ACCENT_BORDER, 0xFFFFFF)
            } else {
                (C_BTN_ACCENT, C_BTN_ACCENT_BORDER, 0xFFFFFF)
            }
        } else if hovered {
            (C_BTN_ACCENT_HOVER, 0xD6ECFF, 0xFFFFFF)
        } else {
            (C_BTN_ACCENT, C_BTN_ACCENT_BORDER, 0xFFFFFF)
        }
    }

    fn draw_dock_button(&self, f: &mut Frame, idx: usize) {
        let l = self.dock_layout();
        if idx >= l.count {
            return;
        }
        let (x, y, w, h) = l.rects[idx];
        let (label, color) = if idx == 0 {
            ("Apps", C_ACCENT)
        } else {
            (self.active_app.label(), self.active_app.color())
        };
        let (fill, border, text) = self.dock_button_style(idx);
        let r = self.dsp(11).min(h / 2).max(4);
        f.round_rect(x, y, w, h, r, fill);
        f.round_outline(x, y, w, h, r, self.dsp(1).max(1), border);
        let cell = self.dock_cell();
        let ts = (cell / 8).max(2);
        let dot = (cell * 3 / 8).max(4);
        let tw = label.len() as i32 * cell;
        let side = ((w - tw) / 2).max(0);
        let dot_x = x + (side - dot).max(0) / 2;
        let dy = y + (h - dot) / 2;
        f.round_rect(dot_x, dy, dot, dot, dot / 2, color);
        let tx = x + (w - tw) / 2;
        let ty = y + (h - cell) / 2;
        f.text_scaled(tx, ty, label, ts, text);
    }

    /// Repaint the whole taskbar strip (wallpaper + dock) after the active app
    /// button appears, disappears, or changes label.
    fn repaint_dock_strip(&self, f: &mut Frame) {
        if self.fullscreen {
            return;
        }
        let top = (self.h - self.dock_h).max(0);
        self.paint_wallpaper_rect(f, 0, top, self.w, self.h - top);
        self.paint_dock(f);
    }

    fn paint_launcher(&self, f: &mut Frame) {
        let l = self.launcher_layout();
        let msp = |px: i32| fb::scale_px(px, l.scale);
        let ts = l.text_scale;
        let tcell = 8 * ts;
        let radius = msp(18);
        f.round_rect(l.x + msp(2), l.y + msp(6), l.w, l.h, radius, C_SHADOW);
        f.round_rect(l.x, l.y, l.w, l.h, radius, C_PANEL);
        f.round_outline(l.x, l.y, l.w, l.h, radius, self.outline_t.max(1), C_PANEL_BORDER);

        let pad = msp(20);
        f.text_scaled(l.x + pad, l.y + msp(16), "Applications", ts, C_TEXT);
        f.text_scaled(
            l.x + l.w - pad - 6 * tcell,
            l.y + msp(16),
            "RustOS",
            ts,
            C_DIM,
        );

        for (i, app) in MENU_APPS.iter().enumerate() {
            let (rx, ry, rw, rh) = l.app_rects[i];
            let hovered = self.hover_launch == i as i32;
            let active = self.win_visible && self.active_app == *app;
            let (fill, border, txt) = if hovered {
                (C_BTN_ACCENT_HOVER, C_BTN_ACCENT_BORDER, 0xFFFFFF)
            } else if active {
                (C_BTN_ACCENT, C_BTN_ACCENT_BORDER, 0xFFFFFF)
            } else {
                (C_BTN, C_BTN_BORDER, C_TEXT)
            };
            f.round_rect(rx, ry, rw, rh, msp(12), fill);
            f.round_outline(rx, ry, rw, rh, msp(12), if hovered || active { 2 } else { 1 }, border);
            let isz = msp(30);
            let ix = rx + (rw - isz) / 2;
            let iy = ry + msp(10);
            f.round_rect(ix, iy, isz, isz, msp(9), app.color());
            let initial = &app.label()[..1];
            f.text_scaled(
                ix + (isz - tcell) / 2,
                iy + (isz - tcell) / 2,
                initial,
                ts,
                0x08111F,
            );
            let label = app.label();
            let tw = label.len() as i32 * tcell;
            f.text_scaled(rx + (rw - tw) / 2, ry + msp(52), label, ts, txt);
        }

        let section_y = l.y + msp(266);
        f.text_scaled(l.x + pad, section_y, "SYSTEM", ts, C_DIM);
        f.rect(l.x + pad + 6 * tcell + msp(10), section_y + tcell / 2, l.w - pad * 2 - 6 * tcell - msp(10), 1, C_TITLE_SEP);

        for (i, &(label, _cmd, danger)) in MENU_CMDS.iter().enumerate() {
            let (rx, ry, rw, rh) = l.cmd_rects[i];
            let hovered = self.hover_launch == (MENU_APPS.len() + i) as i32;
            let (fill, border, txt) = if danger {
                if hovered {
                    (C_BTN_DANGER_HOVER, C_BTN_DANGER_HOVER_BORDER, 0xFFFFFF)
                } else {
                    (C_BTN, C_BTN_BORDER, C_BTN_DANGER_TEXT)
                }
            } else if hovered {
                (C_BTN_HOVER, C_BTN_HOVER_BORDER, 0xFFFFFF)
            } else {
                (C_BTN, C_BTN_BORDER, C_TEXT)
            };
            f.round_rect(rx, ry, rw, rh, msp(10), fill);
            f.round_outline(rx, ry, rw, rh, msp(10), if hovered { 2 } else { 1 }, border);
            let tw = label.len() as i32 * tcell;
            f.text_scaled(rx + (rw - tw) / 2, ry + (rh - tcell) / 2, label, ts, txt);
        }
    }

    fn prepare_app(&self) {
        match self.active_app {
            AppKind::Terminal => {}
            AppKind::Files => apps::files_render(&self.files),
            AppKind::Paint => apps::paint_render(&self.paint),
            AppKind::Clock => apps::clock_render(),
            AppKind::Monitor => apps::monitor_render(&self.monitor),
            AppKind::Snake => apps::snake_render(&self.snake),
            AppKind::Settings => apps::settings_render(&self.settings),
        }
    }

    fn paint_title(&self, f: &mut Frame, opaque: bool) {
        let icon = self.active_app.color();
        let dot = self.sp(9).max(6);
        let tx = self.win_x + self.win_pad + self.sp(4);
        let ty = self.win_y + (self.title_h - self.cell) / 2;
        let dy = self.win_y + (self.title_h - dot) / 2;
        f.round_rect(tx, dy, dot, dot, dot * 3 / 10, icon);
        let tx = tx + dot + self.sp(8);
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
        let r = if self.fullscreen {
            0
        } else {
            self.sp(14).min(h / 2).min(w / 2).max(8)
        };

        if !self.fullscreen {
            // Layered soft shadow contained within the window+shadow box.
            f.round_rect(x + self.sp(4), y + self.sp(6), w, h, r, 0x05070D);
            f.round_rect(x + self.sp(1), y + self.sp(2), w, h, r, C_SHADOW);
        }

        // Rounded body, then a rounded-top title bar.
        if self.fullscreen {
            f.rect(x, y, w, h, C_WIN_BG);
            f.rect(x, y, w, self.title_h, C_TITLE);
        } else {
            f.round_rect(x, y, w, h, r, C_WIN_BG);
            f.round_rect(x, y, w, self.title_h, r, C_TITLE);
            f.rect(x, y + self.title_h - r, w, r, C_TITLE);
        }
        self.paint_title(f, false);

        let (ctrl_x, _, _, _) = self.min_rect();
        let hint = if self.fullscreen {
            "double-click title bar to exit fullscreen"
        } else {
            "double-click: fullscreen - drag up: fullscreen"
        };
        let hint_w = hint.len() as i32 * self.cell;
        let gap = self.sp(16);
        let title_end = x + self.win_pad + self.sp(4)
            + self.sp(9).max(6)
            + self.sp(8)
            + 23 * self.cell;
        if ctrl_x - gap - hint_w > title_end + gap {
            f.text(
                ctrl_x - gap - hint_w,
                y + (self.title_h - self.cell) / 2,
                hint,
                C_DIM,
            );
        }
        self.draw_window_controls(f);

        f.rect(x + self.sp(1), y + self.title_h, w - self.sp(2), self.sep_h, C_TITLE_SEP);

        self.paint_content(f);

        if !self.fullscreen {
            f.round_outline(x, y, w, h, r, self.outline_t.max(1), C_WIN_BORDER);
        }
    }

    fn present_full(&self) {
        let (ax, ay, dw, dh) = self.app_rect();
        let mut f = fb::frame();
        apps::present_fit(&mut f, ax, ay, dw, dh);
        // Live apps (Clock, Monitor, Snake) present straight into the window
        // area; keep the launcher popup above them while it is open.
        if self.launcher_open && !self.fullscreen {
            self.paint_launcher(&mut f);
        }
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
            AppKind::Settings => apps::settings_activate(&mut self.settings),
            _ => {}
        }
        self.win_visible = true;
        self.hover_min = false;
        self.hover_max = false;
        self.hover_close = false;
        self.prepare_app();
        let (hx, hy, hw, hh) = self.hint_rect();
        let mut f = fb::frame();
        // Clear the desktop hint card (if it was visible) before painting.
        self.paint_wallpaper_rect(
            &mut f,
            hx,
            hy,
            hw + self.sp(2),
            hh + self.sp(5),
        );
        self.paint_window(&mut f);
        self.repaint_dock_strip(&mut f);
    }

    /// Fill the window area with wallpaper and show the desktop hint, without
    /// touching the rest of the screen.
    fn hide_window(&mut self) {
        if self.fullscreen {
            self.exit_fullscreen();
        }
        self.win_visible = false;
        self.hover_min = false;
        self.hover_max = false;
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
        self.repaint_dock_strip(&mut f);
    }

    /// Switch the active app while the window stays visible: overwrite only
    /// the client content, title text and affected dock buttons.
    fn switch_to(&mut self, app: AppKind) {
        if app == self.active_app {
            return;
        }
        let ticks = TICKS.load(Ordering::Relaxed);
        self.active_app = app;
        apps::paint_release(&mut self.paint);
        match app {
            AppKind::Files => apps::files_attach(&mut self.files),
            AppKind::Monitor => apps::monitor_attach(&mut self.monitor, ticks),
            AppKind::Snake => apps::snake_attach(&mut self.snake, ticks),
            AppKind::Settings => apps::settings_activate(&mut self.settings),
            _ => {}
        }
        self.prepare_app();
        let mut f = fb::frame();
        self.paint_content(&mut f);
        self.paint_title(&mut f, true);
        self.repaint_dock_strip(&mut f);
    }

    /// Close the launcher popup and show the chosen app.
    fn launch_from_menu(&mut self, app: AppKind) {
        self.launcher_open = false;
        self.hover_launch = -1;
        self.hover_btn = -1;
        if self.win_visible {
            if self.active_app != app {
                self.switch_to(app);
            }
        } else {
            self.active_app = app;
            self.show_window();
        }
        self.repaint_all();
    }

    /// Close the launcher popup, ensure the Terminal is visible, and run a
    /// system command from the launcher footer.
    fn command_from_menu(&mut self, cmd: &'static str, shell: &mut Shell) {
        self.launcher_open = false;
        self.hover_launch = -1;
        self.hover_btn = -1;
        if !self.win_visible {
            self.active_app = AppKind::Terminal;
            self.show_window();
        } else if self.active_app != AppKind::Terminal {
            self.switch_to(AppKind::Terminal);
        }
        self.repaint_all();
        shell.submit(cmd);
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
        if self.fullscreen {
            return;
        }
        let mut f = fb::frame();
        let (x, y) = self.clock_text_origin();
        // Opaque per-glyph draw inside the clock pill: seconds update in place.
        let text = self.clock_str();
        f.text_bg(x, y, text, C_TEXT, C_PILL);
    }

    /// The desktop is first painted before the pointer driver is probed, so
    /// refresh the mouse-mode label once the real mode is known. Opaque text
    /// overwrite avoids any flash in the status bar.
    fn update_mouse_mode(&mut self) {
        let mut f = fb::frame();
        let (mp_x, mp_y, _, mp_h) = self.mode_pill();
        let dot = self.sp(7).max(5);
        let dot_x = mp_x + self.sp(10);
        let dot_y = mp_y + (mp_h - dot) / 2;
        let (mode, color) = mouse_mode();
        f.round_rect(dot_x, dot_y, dot, dot, dot / 2, color);
        let (x, y) = self.mode_text_origin();
        f.text_bg(x, y, mode, color, C_PILL);
    }

    fn set_hover(&mut self, x: i32, y: i32) {
        if self.dragging {
            return;
        }
        let new_btn = self.dock_hit(x, y);
        let new_launch = self.launcher_hit(x, y);
        let new_min = !self.launcher_open
            && self.win_visible
            && Self::hit_rect(x, y, self.min_rect());
        let new_max = !self.launcher_open
            && self.win_visible
            && Self::hit_rect(x, y, self.max_rect());
        let new_close = !self.launcher_open && self.hit_close(x, y);
        if new_btn == self.hover_btn
            && new_launch == self.hover_launch
            && new_min == self.hover_min
            && new_max == self.hover_max
            && new_close == self.hover_close
        {
            return;
        }
        let old_btn = self.hover_btn;
        let old_launch = self.hover_launch;
        let ctrl_changed = new_min != self.hover_min
            || new_max != self.hover_max
            || new_close != self.hover_close;
        self.hover_btn = new_btn;
        self.hover_launch = new_launch;
        self.hover_min = new_min;
        self.hover_max = new_max;
        self.hover_close = new_close;

        let mut f = fb::frame();
        if old_btn != new_btn {
            if old_btn >= 0 {
                self.draw_dock_button(&mut f, old_btn as usize);
            }
            if new_btn >= 0 {
                self.draw_dock_button(&mut f, new_btn as usize);
            }
        }
        if old_launch != new_launch && self.launcher_open {
            self.paint_launcher(&mut f);
        }
        if ctrl_changed && self.win_visible {
            self.draw_window_controls(&mut f);
        }
    }

    fn on_press(&mut self, x: i32, y: i32, shell: &mut Shell) {
        if self.launcher_open {
            let hit = self.launcher_hit(x, y);
            if hit >= 0 {
                let idx = hit as usize;
                if idx < MENU_APPS.len() {
                    self.launch_from_menu(MENU_APPS[idx]);
                } else {
                    let cmd = MENU_CMDS[idx - MENU_APPS.len()].1;
                    self.command_from_menu(cmd, shell);
                }
                return;
            }
            // Clicking outside (including the Apps button) or on panel chrome
            // closes the launcher and consumes the click.
            self.launcher_open = false;
            self.hover_launch = -1;
            self.hover_btn = -1;
            self.repaint_all();
            return;
        }
        if self.hit_close(x, y) {
            self.hide_window();
            return;
        }
        if self.win_visible && Self::hit_rect(x, y, self.min_rect()) {
            self.hide_window();
            return;
        }
        if self.win_visible && Self::hit_rect(x, y, self.max_rect()) {
            if self.fullscreen {
                self.exit_fullscreen();
            } else {
                self.toggle_maximize();
            }
            return;
        }
        if self.win_visible && !self.maximized && !self.fullscreen
            && x >= self.win_x + self.win_w - self.sp(18)
            && x < self.win_x + self.win_w
            && y >= self.win_y + self.win_h - self.sp(18)
            && y < self.win_y + self.win_h
        {
            self.resizing = true;
            return;
        }

        let dock = self.dock_hit(x, y);
        if dock == 0 {
            if !self.fullscreen {
                self.launcher_open = true;
                self.hover_launch = -1;
                self.hover_btn = 0;
                self.repaint_all();
            }
            return;
        }
        if dock == 1 {
            if self.win_visible {
                self.hide_window();
            }
            return;
        }

        // Title bar: double-click toggles fullscreen; a single press starts
        // dragging (unless the window is maximized or fullscreen).
        let on_title = self.win_visible
            && x >= self.win_x
            && x < self.win_x + self.win_w
            && y >= self.win_y
            && y < self.win_y + self.title_h;
        if on_title {
            let now = TICKS.load(Ordering::Relaxed);
            let double = self.last_title_click_pos.0 >= 0
                && now.saturating_sub(self.last_title_click_tick) <= (TIMER_HZ / 2).max(1)
                && (x - self.last_title_click_pos.0).abs() <= self.sp(12)
                && (y - self.last_title_click_pos.1).abs() <= self.sp(12);
            if double {
                self.last_title_click_pos = (-1, -1);
                self.toggle_fullscreen();
            } else {
                self.last_title_click_tick = now;
                self.last_title_click_pos = (x, y);
                if !self.maximized && !self.fullscreen {
                    self.dragging = true;
                    self.drag_dx = x - self.win_x;
                    self.drag_dy = y - self.win_y;
                }
            }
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
                AppKind::Settings => {
                    let action = apps::settings_press(&mut self.settings, lx, ly);
                    self.after_settings_action(action, shell);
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

    fn after_settings_action(&mut self, action: SettingsAction, shell: &mut Shell) {
        match action {
            SettingsAction::None => {
                apps::settings_render(&self.settings);
                if self.win_visible && self.active_app == AppKind::Settings {
                    self.present_full();
                }
            }
            SettingsAction::Wallpaper => {
                self.wallpaper = crate::config::wallpaper();
                apps::settings_render(&self.settings);
                self.repaint_all();
            }
            SettingsAction::Relayout => {}
            SettingsAction::OpenTerminal => {
                if self.win_visible {
                    self.switch_to(AppKind::Terminal);
                } else {
                    self.active_app = AppKind::Terminal;
                    self.show_window();
                }
            }
            SettingsAction::Run(cmd) => {
                if self.win_visible {
                    self.switch_to(AppKind::Terminal);
                } else {
                    self.active_app = AppKind::Terminal;
                    self.show_window();
                }
                shell.submit(cmd);
            }
        }
    }

    fn drag_to(&mut self, x: i32, y: i32) {
        if self.resizing {
            self.resize_to(x, y);
            return;
        }
        if !self.dragging {
            return;
        }
        if y <= self.topbar_h + self.sp(6) {
            // Restore the pre-drag window rect so leaving fullscreen returns
            // to where the drag started, not the top-clamped drag position.
            if !self.maximized {
                (self.win_x, self.win_y, self.win_w, self.win_h) = self.normal_rect;
            }
            self.enter_fullscreen();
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
    f.rect(0, 0, sw, sh, 0x070B17);
    let cr = sp(20).min(cw / 4).min(ch / 4);
    f.round_rect(x + sp(6), y + sp(10), cw, ch, cr, 0x02040A);
    f.round_rect(x, y, cw, ch, cr, 0x101828);
    f.round_outline(x, y, cw, ch, cr, 1, 0x253350);

    // Header: gradient logo tile + title.
    let ls = sp(38).max(cell + sp(8));
    let lx = x + sp(26);
    let ly = y + sp(22);
    let lr = sp(10).min(ls / 2);
    f.round_rect_gradient(lx, ly, ls, ls, lr, 0x38BDF8, 0x6366F1);
    f.text(lx + (ls - cell) / 2, ly + (ls - cell) / 2, "R", 0xFFFFFF);
    let hx = lx + ls + sp(12);
    f.text(hx, y + sp(20), "RustOS setup", 0xF1F5FB);
    f.text(hx, y + sp(20) + cell + sp(4), "First-time account wizard", 0x8B9BB4);

    f.text(x + sp(30), y + sp(88), "Create the root password and first user account.", 0xAFC2D5);
    f.text(x + sp(30), y + sp(112), "The desktop starts as the first user.", 0xAFC2D5);

    let labels = ["Root password", "Confirm root password", "First username", "User password", "Confirm user password"];
    let label_gap = sp(18).max(cell + sp(2));
    for (i, label) in labels.iter().enumerate() {
        let fy = y + sp(150) + i as i32 * sp(56);
        let is_active = i == active;
        f.text(
            x + sp(30),
            fy,
            label,
            if is_active { 0x4DA8FF } else { 0xD0DCE8 },
        );
        let box_h = sp(30).max(cell + sp(8));
        let bx = x + sp(28);
        let by = fy + label_gap;
        let bw = cw - sp(56);
        let br = sp(10).min(box_h / 2);
        f.round_rect(bx, by, bw, box_h, br, 0x0A1120);
        f.round_outline(
            bx,
            by,
            bw,
            box_h,
            br,
            if is_active { 2 } else { 1 },
            if is_active { 0x4DA8FF } else { 0x2A3854 },
        );
        let shown = if matches!(i, 0 | 1 | 3 | 4) { "*".repeat(fields[i].len()) } else { fields[i].clone() };
        f.text(x + sp(40), by + (box_h - cell) / 2, &shown, 0xF4F8FC);
    }
    f.text(x + sp(30), y + sp(444), "Tab/Enter: next. Backspace: edit.", 0x8B9BB4);
    f.text(x + sp(30), y + sp(468), "Enter on final field to finish.", 0x8B9BB4);
    if !message.is_empty() {
        f.text(x + sp(30), y + sp(492), message, 0xF87171);
    }
    drop(f);
    let _ = fb::present_if_dirty();
}

/// Run the first-boot account wizard before the normal shell starts.
pub fn first_boot_setup() {
    let mut fields = alloc::vec![String::new(), String::new(), String::new(), String::new(), String::new()];
    let mut active = 0usize;
    let mut message = String::new();
    crate::kprintln!("RustOS first-boot setup: set the root password and create the default user.");
    // The notice is printed first so the wizard's initial paint hides the
    // console text instead of drawing it over the form fields.
    draw_first_boot(&fields, active, &message);
    loop {
        let poll_ticks = TICKS.load(Ordering::Relaxed);
        crate::input::poll();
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
        if TICKS.load(Ordering::Relaxed) == poll_ticks {
            cpu_int::enable_and_hlt();
        }
    }
}

/// Main desktop event loop: routes keyboard/serial input, updates apps and
/// handles mouse clicks, drawing and window dragging.
pub fn run(shell: &mut Shell) -> ! {
    let (w, h) = fb::screen_size();
    let mut gui = Gui::new(w, h);
    // `gui::init()` painted the boot desktop before the shell reloaded the
    // active user's saved settings (wallpaper, scale, ...). Repaint once now
    // so persisted appearance is visible immediately on the first frame.
    gui.prepare_app();
    gui.repaint_all();
    gui.update_mouse_mode();

    let mut prev_left = mouse::BUTTONS.load(Ordering::Relaxed) & 1 != 0;
    let mut last_cursor = (i32::MIN, i32::MIN);
    let mut last_second = u64::MAX;

    loop {
        let poll_ticks = TICKS.load(Ordering::Relaxed);
        crate::input::poll();
        let active_wp = crate::config::wallpaper();
        let active_uid = crate::users::current_uid();
        if gui.wallpaper != active_wp || gui.user_uid != active_uid {
            if gui.user_uid != active_uid && gui.active_app == AppKind::Settings {
                apps::settings_activate(&mut gui.settings);
            }
            gui.wallpaper = active_wp;
            gui.user_uid = active_uid;
            gui.prepare_app();
            gui.repaint_all();
        }

        // Apply a queued runtime resolution switch between frames.
        if let Some((rw, rh, save)) = crate::display::take_request() {
            let _ = fb::take_relayout_request();
            match crate::display::set_mode(rw, rh) {
                Ok(mode) => {
                    let old_is_rgb = fb::is_rgb();
                    if fb::resize_mode(&mode) {
                        if save {
                            crate::config::save_res(mode.width, mode.height);
                        }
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
            if gui.launcher_open {
                if c == 27 || c == b'\n' || c == b'\r' {
                    gui.launcher_open = false;
                    gui.hover_launch = -1;
                    gui.hover_btn = -1;
                    gui.repaint_all();
                }
                continue;
            }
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
            } else if gui.win_visible && gui.active_app == AppKind::Settings {
                let action = apps::settings_key(&mut gui.settings, c);
                gui.after_settings_action(action, shell);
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
        if TICKS.load(Ordering::Relaxed) == poll_ticks {
            cpu_int::enable_and_hlt();
        }
    }
}
