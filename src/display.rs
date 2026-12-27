//! Runtime display mode management.
//!
//! Three backends are supported transparently:
//!
//! * **Bochs VBE DISPI** (QEMU `-vga std`, Bochs, VirtualBox): arbitrary
//!   `WxH` modes up to the device's video memory, switched through I/O
//!   ports.  When this backend is present we can safely call
//!   `ExitBootServices`.
//! * **VMware SVGA** (VMware Workstation/ESXi): direct register programming
//!   on the virtual SVGA adapter gives arbitrary `WxH` modes up to the
//!   adapter's configured maximum and VRAM, also exiting Boot Services.
//! * **UEFI GOP**: on real hardware the firmware's Graphics Output Protocol
//!   is used, keeping UEFI Boot Services alive so `SetMode` remains available
//!   at runtime.  Only modes advertised by the firmware can be selected, but
//!   this works on any UEFI machine with a linear RGBX/BGRX framebuffer.
//!
//! The GUI event loop drains queued requests between frames so a mode change
//! never races with rendering.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU8, AtomicUsize, Ordering};

use crate::{gop, svga, vbe};

#[derive(Clone, Copy, Debug)]
pub struct DisplayMode {
    pub base: usize,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub is_rgb: bool,
}

pub const MIN_W: u32 = 640;
pub const MIN_H: u32 = 480;
pub const MAX_W: u32 = 8192;
pub const MAX_H: u32 = 8192;

/// Standard modes offered in `res` listings and used as sensible defaults.
/// On Bochs VBE any other `WxH` within range and video memory is accepted.
pub const PRESETS: &[(u32, u32)] = &[
    (640, 480),
    (720, 480),
    (720, 576),
    (800, 600),
    (832, 624),
    (960, 540),
    (960, 640),
    (1024, 600),
    (1024, 768),
    (1152, 864),
    (1280, 720),
    (1280, 768),
    (1280, 800),
    (1280, 960),
    (1280, 1024),
    (1360, 768),
    (1366, 768),
    (1400, 1050),
    (1440, 900),
    (1600, 900),
    (1600, 1200),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (1920, 1440),
    (2048, 1152),
    (2048, 1536),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (3440, 1440),
    (3840, 2160),
    (4096, 2160),
    (5120, 2880),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    None,
    Vbe,
    Svga,
    Gop,
}

static BACKEND: AtomicU8 = AtomicU8::new(0);
static VBE_BASE: AtomicUsize = AtomicUsize::new(0);
static VBE_RGB: AtomicU8 = AtomicU8::new(0);
static SVGA_BASE: AtomicUsize = AtomicUsize::new(0);
static SVGA_RGB: AtomicU8 = AtomicU8::new(0);

static REQ_W: AtomicU32 = AtomicU32::new(0);
static REQ_H: AtomicU32 = AtomicU32::new(0);

fn backend() -> Backend {
    match BACKEND.load(Ordering::Acquire) {
        1 => Backend::Vbe,
        2 => Backend::Svga,
        3 => Backend::Gop,
        _ => Backend::None,
    }
}

fn set_backend(b: Backend) {
    let v = match b {
        Backend::None => 0,
        Backend::Vbe => 1,
        Backend::Svga => 2,
        Backend::Gop => 3,
    };
    BACKEND.store(v, Ordering::Release);
}

pub fn backend_name() -> &'static str {
    match backend() {
        Backend::Vbe => "Bochs VBE DISPI",
        Backend::Svga => "VMware SVGA",
        Backend::Gop => "UEFI GOP",
        Backend::None => "fixed framebuffer",
    }
}

/// True when Boot Services must stay resident for runtime GOP switching.
pub fn keeps_boot_services() -> bool {
    backend() == Backend::Gop
}

/// Basic resolution bounds check shared by all backends.
pub fn validate_basic(w: u32, h: u32) -> Result<(), &'static str> {
    if w < MIN_W || h < MIN_H {
        return Err("resolution too small (minimum 640x480)");
    }
    if w > MAX_W || h > MAX_H {
        return Err("resolution too large (maximum 8192x8192)");
    }
    Ok(())
}

/// Parse a `WIDTHxHEIGHT` string (also accepts `WIDTHXHEIGHT` or `*`).
pub fn parse_mode(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let sep = s.find(|c| c == 'x' || c == 'X' || c == '*')?;
    let (a, b) = s.split_at(sep);
    let b = &b[1..];
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let w = a.trim().parse::<u32>().ok()?;
    let h = b.trim().parse::<u32>().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

fn configure_initial_mode() -> Result<DisplayMode, &'static str> {
    let current = gop::current_display_probe()?;

    // Prefer a directly programmable adapter (Bochs VBE, then VMware SVGA)
    // so arbitrary resolutions work and Boot Services can be exited.  The
    // optional `force-gop` feature skips both to exercise the real-hardware
    // UEFI GOP path under QEMU.
    #[cfg(not(feature = "force-gop"))]
    {
        if vbe::available() {
            // A fresh boot uses the familiar 1280x800 desktop when it fits.
            let target = (1280u32, 800u32);
            if let Ok(stride) = vbe::set_mode(target.0, target.1) {
                VBE_BASE.store(current.base, Ordering::Relaxed);
                VBE_RGB.store(current.is_rgb as u8, Ordering::Relaxed);
                set_backend(Backend::Vbe);
                return Ok(DisplayMode {
                    base: current.base,
                    width: target.0 as usize,
                    height: target.1 as usize,
                    stride: stride as usize,
                    is_rgb: current.is_rgb,
                });
            }
        }

        if svga::probe() {
            // VMware's UEFI GOP only advertises a short fixed mode list;
            // programming the SVGA registers unlocks the full resolution
            // range and removes the need to keep Boot Services alive.
            let target = (1280u32, 800u32);
            if let Ok(stride) = svga::set_mode(target.0, target.1) {
                SVGA_BASE.store(current.base, Ordering::Relaxed);
                SVGA_RGB.store(current.is_rgb as u8, Ordering::Relaxed);
                set_backend(Backend::Svga);
                return Ok(DisplayMode {
                    base: current.base,
                    width: target.0 as usize,
                    height: target.1 as usize,
                    stride: stride as usize,
                    is_rgb: current.is_rgb,
                });
            }
        }
    }

    // Real-hardware path: keep UEFI Boot Services alive and use GOP SetMode.
    let mode = gop::init()?;
    set_backend(Backend::Gop);
    Ok(mode)
}

/// Initialize the display backend and return the active framebuffer geometry.
/// Must be called before our own GDT/IDT takeover.
pub fn init() -> Result<DisplayMode, &'static str> {
    configure_initial_mode()
}

/// Check whether `w` x `h` can be selected with the active backend.
pub fn check_mode(w: u32, h: u32) -> Result<(), &'static str> {
    validate_basic(w, h)?;
    match backend() {
        Backend::Vbe => vbe::fits(w, h),
        Backend::Svga => svga::fits(w, h),
        Backend::Gop => gop::has_mode(w, h),
        Backend::None => Err("display backend not initialized"),
    }
}

/// Switch to `w` x `h` immediately and return the new framebuffer geometry.
pub fn set_mode(w: u32, h: u32) -> Result<DisplayMode, &'static str> {
    validate_basic(w, h)?;
    match backend() {
        Backend::Vbe => {
            let stride = vbe::set_mode(w, h)?;
            Ok(DisplayMode {
                base: VBE_BASE.load(Ordering::Relaxed),
                width: w as usize,
                height: h as usize,
                stride: stride as usize,
                is_rgb: VBE_RGB.load(Ordering::Relaxed) != 0,
            })
        }
        Backend::Svga => {
            let stride = svga::set_mode(w, h)?;
            Ok(DisplayMode {
                base: SVGA_BASE.load(Ordering::Relaxed),
                width: w as usize,
                height: h as usize,
                stride: stride as usize,
                is_rgb: SVGA_RGB.load(Ordering::Relaxed) != 0,
            })
        }
        Backend::Gop => gop::set_mode(w, h),
        Backend::None => Err("display backend not initialized"),
    }
}

/// Push changed framebuffer pixels to the host display.  Only the VMware
/// SVGA backend needs explicit update commands; VBE/GOP scan out directly.
/// Returns false only when an SVGA update could not be queued yet.
pub fn present_rect(x: u32, y: u32, w: u32, h: u32) -> bool {
    match backend() {
        Backend::Svga => svga::update_rect(x, y, w, h),
        _ => true,
    }
}

/// List the modes currently available (presets filtered by backend limits,
/// or the mode list advertised by the firmware for GOP).
pub fn available_modes() -> Vec<(u32, u32)> {
    match backend() {
        Backend::Vbe => PRESETS
            .iter()
            .copied()
            .filter(|&(w, h)| vbe::fits(w, h).is_ok())
            .collect(),
        Backend::Svga => PRESETS
            .iter()
            .copied()
            .filter(|&(w, h)| svga::fits(w, h).is_ok())
            .collect(),
        Backend::Gop => gop::available_modes().unwrap_or_default(),
        Backend::None => Vec::new(),
    }
}

/// Human-readable hint printed by `res` for the active backend.
pub fn custom_mode_hint() -> alloc::string::String {
    match backend() {
        Backend::Vbe => alloc::string::String::from(
            "custom: res WxH  (width multiple of 8, 640x480..8192x8192 within video memory)",
        ),
        Backend::Svga => {
            let (mw, mh) = svga::max_mode().unwrap_or((MAX_W, MAX_H));
            alloc::format!(
                "custom: res WxH  (any 640x480..{}x{} within VMware SVGA video memory)",
                mw,
                mh
            )
        }
        Backend::Gop => alloc::string::String::from(
            "UEFI GOP: modes advertised by the firmware (list above)",
        ),
        Backend::None => alloc::string::String::new(),
    }
}

/// Queue a runtime resolution switch for the GUI event loop.
pub fn request(w: u32, h: u32) {
    REQ_W.store(w, Ordering::Release);
    REQ_H.store(h, Ordering::Release);
}

pub fn take_request() -> Option<(u32, u32)> {
    let w = REQ_W.swap(0, Ordering::AcqRel);
    let h = REQ_H.swap(0, Ordering::AcqRel);
    if w != 0 && h != 0 {
        Some((w, h))
    } else {
        None
    }
}
