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
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use spin::Mutex;

use crate::serial::{inl, outl};
use crate::{gop, svga, vbe};

const PCI_CONFIG_ADDR: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;

#[derive(Clone, Copy)]
pub struct GpuInfo {
    pub vendor_id: u16,
    pub device_id: u16,
    pub subclass: u8,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
}

impl GpuInfo {
    pub fn vendor_name(&self) -> &'static str {
        match self.vendor_id {
            0x8086 => "Intel",
            0x1002 | 0x1022 => "AMD",
            0x10DE => "NVIDIA",
            0x15AD => "VMware",
            0x1234 => "QEMU/Bochs",
            0x1AF4 => "VirtIO",
            0x1B36 => "QEMU QXL",
            0x80EE => "VirtualBox",
            0x1414 => "Hyper-V",
            0x1013 => "Cirrus",
            _ => "PCI",
        }
    }
}

fn pci_read32(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    unsafe {
        outl(PCI_CONFIG_ADDR, addr);
        inl(PCI_CONFIG_DATA)
    }
}

/// Read-only scan for the primary PCI display controller (class `0x03`).
/// Prefers VGA-compatible controllers (`subclass 0x00`) over 3D/other display
/// devices when multiple GPUs are present (e.g. Intel iGPU + NVIDIA dGPU).
fn scan_primary_gpu() -> Option<GpuInfo> {
    let mut fallback: Option<GpuInfo> = None;
    for bus in 0..=255u16 {
        let bus = bus as u8;
        for dev in 0..32u8 {
            let id = pci_read32(bus, dev, 0, 0x00);
            if id == 0xFFFF_FFFF {
                continue;
            }
            let header = pci_read32(bus, dev, 0, 0x0C);
            let functions = if (header >> 16) & 0x80 != 0 { 8u8 } else { 1u8 };
            for func in 0..functions {
                let id = pci_read32(bus, dev, func, 0x00);
                if id == 0xFFFF_FFFF {
                    continue;
                }
                let class_reg = pci_read32(bus, dev, func, 0x08);
                let base_class = (class_reg >> 24) as u8;
                if base_class != 0x03 {
                    continue;
                }
                let subclass = (class_reg >> 16) as u8;
                let info = GpuInfo {
                    vendor_id: (id & 0xFFFF) as u16,
                    device_id: (id >> 16) as u16,
                    subclass,
                    bus,
                    dev,
                    func,
                };
                if subclass == 0x00 {
                    return Some(info);
                }
                if fallback.is_none() {
                    fallback = Some(info);
                }
            }
        }
    }
    fallback
}

/// Snapshot of display diagnostics captured during boot.
#[derive(Clone, Copy)]
pub struct Diagnostics {
    pub gpu: Option<GpuInfo>,
    pub edid: Option<gop::EdidInfo>,
    pub gop_handles: usize,
}

static DIAGNOSTICS: Mutex<Diagnostics> = Mutex::new(Diagnostics {
    gpu: None,
    edid: None,
    gop_handles: 0,
});

pub fn diagnostics() -> Diagnostics {
    *DIAGNOSTICS.lock()
}

fn record_diagnostics(gpu: Option<GpuInfo>, edid: Option<gop::EdidInfo>, gop_handles: usize) {
    *DIAGNOSTICS.lock() = Diagnostics {
        gpu,
        edid,
        gop_handles,
    };
}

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

static AUTO_W: AtomicU32 = AtomicU32::new(0);
static AUTO_H: AtomicU32 = AtomicU32::new(0);
static AUTO_SRC: AtomicU8 = AtomicU8::new(0);

static REQ_W: AtomicU32 = AtomicU32::new(0);
static REQ_H: AtomicU32 = AtomicU32::new(0);
static REQ_SAVE: AtomicBool = AtomicBool::new(true);

fn encode_source(src: &str) -> u8 {
    match src {
        "monitor EDID active" => 1,
        "monitor EDID" => 2,
        "firmware GOP" => 3,
        "fallback preset" => 4,
        "first usable mode" => 5,
        "fallback 1280x800" => 6,
        _ => 0,
    }
}

fn decode_source(code: u8) -> &'static str {
    match code {
        1 => "monitor EDID active",
        2 => "monitor EDID",
        3 => "firmware GOP",
        4 => "fallback preset",
        5 => "first usable mode",
        6 => "fallback 1280x800",
        _ => "default",
    }
}

fn record_auto_mode(w: u32, h: u32, src: &str) {
    AUTO_W.store(w, Ordering::Release);
    AUTO_H.store(h, Ordering::Release);
    AUTO_SRC.store(encode_source(src), Ordering::Release);
}

/// Return the boot-detected preferred resolution and its source description.
pub fn auto_mode() -> Option<(u32, u32, &'static str)> {
    let w = AUTO_W.load(Ordering::Acquire);
    let h = AUTO_H.load(Ordering::Acquire);
    if w != 0 && h != 0 {
        Some((w, h, decode_source(AUTO_SRC.load(Ordering::Acquire))))
    } else {
        None
    }
}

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
    let gpu = scan_primary_gpu();
    if let Some(g) = gpu {
        crate::serial_println!(
            "[display] GPU: {} {:04x}:{:04x} (PCI {:02x}:{:02x}.{}, subclass {:02x})",
            g.vendor_name(),
            g.vendor_id,
            g.device_id,
            g.bus,
            g.dev,
            g.func,
            g.subclass
        );
    }

    let probe = gop::probe_initial_display()?;
    let current = probe.display;
    #[cfg(not(feature = "force-gop"))]
    let edid_pref = probe.edid.and_then(|e| e.preferred.map(|m| (m, e.source)));
    if let Some(info) = probe.edid {
        if let Some((ew, eh)) = info.preferred {
            crate::serial_println!(
                "[display] {} preferred resolution: {}x{} (name={:?}, mfg={:?}, prod={:#06x}, GOP handles={})",
                info.source,
                ew,
                eh,
                info.name_str().unwrap_or(""),
                info.manufacturer_str().unwrap_or(""),
                info.product_code,
                probe.handle_count
            );
        }
    } else {
        crate::serial_println!(
            "[display] no EDID preferred mode; firmware GOP is {}x{} (GOP handles={})",
            current.width,
            current.height,
            probe.handle_count
        );
    }

    // Prefer a directly programmable adapter (Bochs VBE, then VMware SVGA)
    // so arbitrary resolutions work and Boot Services can be exited.  The
    // optional `force-gop` feature skips both to exercise the real-hardware
    // UEFI GOP path under QEMU.
    #[cfg(not(feature = "force-gop"))]
    {
        if vbe::available() {
            // Try monitor EDID first, then the firmware's active GOP mode,
            // falling back to 1280x800 only if neither fits. Width must be a
            // multiple of 8 on Bochs VBE (e.g. 1366 -> 1360).
            let mut candidates: [(u32, u32, &str); 5] = [(0, 0, ""); 5];
            let mut count = 0usize;
            if let Some(((ew, eh), src)) = edid_pref {
                candidates[count] = (ew, eh, src);
                count += 1;
                if ew % 8 != 0 {
                    candidates[count] = (ew & !7, eh, src);
                    count += 1;
                }
            }
            let cw = current.width as u32;
            let ch = current.height as u32;
            if cw != 0 && ch != 0 {
                candidates[count] = (cw, ch, "firmware GOP");
                count += 1;
                if cw % 8 != 0 {
                    candidates[count] = (cw & !7, ch, "firmware GOP");
                    count += 1;
                }
            }
            candidates[count] = (1280, 800, "fallback 1280x800");
            count += 1;

            for &(tw, th, src) in &candidates[..count] {
                if let Ok(stride) = vbe::set_mode(tw, th) {
                    VBE_BASE.store(current.base, Ordering::Relaxed);
                    VBE_RGB.store(current.is_rgb as u8, Ordering::Relaxed);
                    set_backend(Backend::Vbe);
                    record_auto_mode(tw, th, src);
                    record_diagnostics(gpu, probe.edid, probe.handle_count);
                    crate::serial_println!(
                        "[display] Bochs VBE selected {}x{} ({})",
                        tw,
                        th,
                        src
                    );
                    return Ok(DisplayMode {
                        base: current.base,
                        width: tw as usize,
                        height: th as usize,
                        stride: stride as usize,
                        is_rgb: current.is_rgb,
                    });
                }
            }
        }

        if svga::probe() {
            // VMware's UEFI GOP only advertises a short fixed mode list;
            // programming the SVGA registers unlocks the full resolution
            // range and removes the need to keep Boot Services alive.
            // Try monitor EDID first, then the firmware's active GOP mode,
            // falling back to 1280x800 only if neither fits.
            let mut candidates: [(u32, u32, &str); 3] = [(0, 0, ""); 3];
            let mut count = 0usize;
            if let Some(((ew, eh), src)) = edid_pref {
                candidates[count] = (ew, eh, src);
                count += 1;
            }
            let cw = current.width as u32;
            let ch = current.height as u32;
            if cw != 0 && ch != 0 {
                candidates[count] = (cw, ch, "firmware GOP");
                count += 1;
            }
            candidates[count] = (1280, 800, "fallback 1280x800");
            count += 1;

            for &(tw, th, src) in &candidates[..count] {
                if let Ok(stride) = svga::set_mode(tw, th) {
                    SVGA_BASE.store(current.base, Ordering::Relaxed);
                    SVGA_RGB.store(current.is_rgb as u8, Ordering::Relaxed);
                    set_backend(Backend::Svga);
                    record_auto_mode(tw, th, src);
                    record_diagnostics(gpu, probe.edid, probe.handle_count);
                    crate::serial_println!(
                        "[display] VMware SVGA selected {}x{} ({})",
                        tw,
                        th,
                        src
                    );
                    return Ok(DisplayMode {
                        base: current.base,
                        width: tw as usize,
                        height: th as usize,
                        stride: stride as usize,
                        is_rgb: current.is_rgb,
                    });
                }
            }
        }
    }

    // Real-hardware path: keep UEFI Boot Services alive and use GOP SetMode.
    let (mode, src, gop_edid, handle_count) = gop::init()?;
    set_backend(Backend::Gop);
    record_auto_mode(mode.width as u32, mode.height as u32, src);
    record_diagnostics(gpu, gop_edid, handle_count);
    crate::serial_println!(
        "[display] UEFI GOP selected {}x{} ({}, {} handle(s))",
        mode.width,
        mode.height,
        src,
        handle_count
    );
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

/// Queue a manual runtime resolution switch for the GUI event loop (saved
/// to `/config/<user>/res` once applied).
pub fn request(w: u32, h: u32) {
    REQ_SAVE.store(true, Ordering::Release);
    REQ_W.store(w, Ordering::Release);
    REQ_H.store(h, Ordering::Release);
}

/// Queue switching back to the auto-detected monitor/driver resolution
/// without re-saving it as a manual override.
pub fn request_auto() {
    let w = AUTO_W.load(Ordering::Acquire);
    let h = AUTO_H.load(Ordering::Acquire);
    if w != 0 && h != 0 {
        REQ_SAVE.store(false, Ordering::Release);
        REQ_W.store(w, Ordering::Release);
        REQ_H.store(h, Ordering::Release);
    }
}

pub fn take_request() -> Option<(u32, u32, bool)> {
    let w = REQ_W.swap(0, Ordering::AcqRel);
    let h = REQ_H.swap(0, Ordering::AcqRel);
    if w != 0 && h != 0 {
        let save = REQ_SAVE.swap(true, Ordering::AcqRel);
        Some((w, h, save))
    } else {
        None
    }
}
