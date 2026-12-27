//! Runtime UEFI Graphics Output Protocol (GOP) mode switching.
//!
//! On machines without the QEMU/Bochs VBE DISPI ports (real UEFI hardware),
//! UEFI Boot Services are kept alive after boot so the firmware's GOP can
//! still be called to switch modes at runtime.  Only modes advertised by the
//! firmware are available, but this works on any UEFI machine with a linear
//! 32bpp RGBX/BGRX framebuffer.
//!
//! After `interrupts::init()` the CPU runs on our own GDT/IDT, so every
//! runtime firmware call temporarily restores the firmware's original
//! GDTR/IDTR with interrupts disabled and restores ours afterwards.

use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};

use spin::Mutex;
use uefi::boot;
use uefi::proto::console::gop::{GraphicsOutput, Mode, PixelFormat};
use uefi::Identify;
use uefi::Handle;
use x86_64::instructions::interrupts as cpu_int;
use x86_64::instructions::segmentation::{Segment, CS, DS, ES, FS, GS, SS};
use x86_64::instructions::tables::{lgdt, lidt, sgdt, sidt, DescriptorTablePointer};
use x86_64::structures::gdt::SegmentSelector;

use crate::display::{DisplayMode, MAX_H, MAX_W, MIN_H, MIN_W};

static GOP_HANDLE: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct FirmwareTables {
    gdt: DescriptorTablePointer,
    idt: DescriptorTablePointer,
    cs: SegmentSelector,
    ss: SegmentSelector,
    ds: SegmentSelector,
    es: SegmentSelector,
    fs: SegmentSelector,
    gs: SegmentSelector,
}

static FW_TABLES: Mutex<Option<FirmwareTables>> = Mutex::new(None);

/// Preferred initial modes, in order. 1280x800 is a comfortable desktop size
/// and matches the classic QEMU setup; the rest are common UEFI modes.
const INIT_PREF: &[(u32, u32)] = &[
    (1280, 800),
    (1440, 900),
    (1600, 900),
    (1920, 1080),
    (1366, 768),
    (1280, 720),
    (1024, 768),
    (1600, 1200),
    (1920, 1200),
    (1680, 1050),
    (1280, 1024),
    (2560, 1440),
    (2560, 1600),
    (800, 600),
    (640, 480),
];

struct GraphicsOutputGuard {
    gop: boot::ScopedProtocol<GraphicsOutput>,
}

impl core::ops::Deref for GraphicsOutputGuard {
    type Target = GraphicsOutput;
    fn deref(&self) -> &Self::Target {
        &self.gop
    }
}

impl core::ops::DerefMut for GraphicsOutputGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.gop
    }
}

fn stored_handle() -> Result<Handle, &'static str> {
    let raw = GOP_HANDLE.load(Ordering::Acquire) as *mut c_void;
    if raw.is_null() {
        return Err("UEFI GOP handle not initialized");
    }
    // SAFETY: the handle came from the firmware and Boot Services remain
    // active, so it is still valid.
    unsafe { Handle::from_ptr(raw) }.ok_or("invalid UEFI GOP handle")
}

fn open_stored_gop() -> Result<GraphicsOutputGuard, &'static str> {
    let handle = stored_handle()?;
    let gop = boot::open_protocol_exclusive::<GraphicsOutput>(handle)
        .map_err(|_| "cannot open UEFI GOP (firmware mode switch unavailable)")?;
    Ok(GraphicsOutputGuard { gop })
}

fn format_flag(fmt: PixelFormat) -> Option<bool> {
    match fmt {
        PixelFormat::Rgb => Some(true),
        PixelFormat::Bgr => Some(false),
        _ => None,
    }
}

fn current_display(gop: &mut GraphicsOutput) -> Result<DisplayMode, &'static str> {
    let info = gop.current_mode_info();
    let (w, h) = info.resolution();
    let stride = info.stride();
    let is_rgb =
        format_flag(info.pixel_format()).ok_or("GOP pixel format is not 32-bit RGBX/BGRX")?;
    let mut fb = gop.frame_buffer();
    let base = fb.as_mut_ptr() as usize;
    if base == 0 || w == 0 || h == 0 || stride < w {
        return Err("UEFI GOP framebuffer is not usable");
    }
    Ok(DisplayMode {
        base,
        width: w,
        height: h,
        stride,
        is_rgb,
    })
}

/// Extract usable mode geometry (resolution and RGB/BGR flag) from a mode.
fn mode_geometry(mode: &Mode) -> Option<(u32, u32, bool)> {
    let info = mode.info();
    let is_rgb = format_flag(info.pixel_format())?;
    let (w, h) = info.resolution();
    if w < MIN_W as usize
        || h < MIN_H as usize
        || w > MAX_W as usize
        || h > MAX_H as usize
        || info.stride() < w
    {
        return None;
    }
    Some((w as u32, h as u32, is_rgb))
}

fn find_mode(
    gop: &GraphicsOutput,
    w: u32,
    h: u32,
    prefer_rgb: Option<bool>,
) -> Option<Mode> {
    let mut fallback = None;
    for m in gop.modes() {
        if let Some((mw, mh, mrgb)) = mode_geometry(&m) {
            if mw == w && mh == h {
                if prefer_rgb.is_none() || prefer_rgb == Some(mrgb) {
                    return Some(m);
                }
                if fallback.is_none() {
                    fallback = Some(m);
                }
            }
        }
    }
    fallback
}

/// Run `f` with the firmware's original GDTR/IDTR and segment selectors
/// loaded and interrupts disabled, then restore our own tables and selectors.
///
/// Swapping only GDTR/IDTR is not enough: our kernel GDT places its code and
/// data descriptors at different selector indices (0x08/0x10) than UEFI
/// firmware (0x38/0x30).  If the firmware (or its exception handler) reloads a
/// segment register, the cached selector must be valid in the firmware GDT.
/// We therefore switch all segment registers as well, and restore ours after.
fn with_firmware_tables<R>(f: impl FnOnce() -> R) -> R {
    let fw = *FW_TABLES.lock();
    let Some(fw) = fw else {
        return f();
    };
    let our_gdt = sgdt();
    let our_idt = sidt();
    let our_cs = CS::get_reg();
    let our_ss = SS::get_reg();
    let our_ds = DS::get_reg();
    let our_es = ES::get_reg();
    let our_fs = FS::get_reg();
    let our_gs = GS::get_reg();
    let ints = cpu_int::are_enabled();
    cpu_int::disable();
    unsafe {
        lgdt(&fw.gdt);
        lidt(&fw.idt);
        SS::set_reg(fw.ss);
        DS::set_reg(fw.ds);
        ES::set_reg(fw.es);
        FS::set_reg(fw.fs);
        GS::set_reg(fw.gs);
        CS::set_reg(fw.cs);
    }
    let result = f();
    unsafe {
        lgdt(&our_gdt);
        lidt(&our_idt);
        SS::set_reg(our_ss);
        DS::set_reg(our_ds);
        ES::set_reg(our_es);
        FS::set_reg(our_fs);
        GS::set_reg(our_gs);
        CS::set_reg(our_cs);
    }
    if ints {
        cpu_int::enable();
    }
    result
}

/// Read the current framebuffer geometry from the first UEFI GOP handle.
/// Used to discover the framebuffer base/format before choosing a backend.
pub fn current_display_probe() -> Result<DisplayMode, &'static str> {
    let handle = boot::get_handle_for_protocol::<GraphicsOutput>()
        .map_err(|_| "UEFI GOP not found")?;
    let mut gop = boot::open_protocol_exclusive::<GraphicsOutput>(handle)
        .map_err(|_| "cannot open UEFI GOP")?;
    current_display(&mut gop)
}

fn find_best_handle() -> Result<(Handle, DisplayMode), &'static str> {
    let handles = boot::locate_handle_buffer(boot::SearchType::ByProtocol(
        &<GraphicsOutput as Identify>::GUID,
    ))
    .map_err(|_| "UEFI GOP not found")?;

    for &handle in handles.iter() {
        let Ok(mut gop) = boot::open_protocol_exclusive::<GraphicsOutput>(handle) else {
            continue;
        };

        // First usable preferred mode.
        let mut chosen: Option<Mode> = None;
        for &(pw, ph) in INIT_PREF {
            if let Some(m) = find_mode(&gop, pw, ph, None) {
                chosen = Some(m);
                break;
            }
        }

        let cur_usable = {
            let info = gop.current_mode_info();
            let (w, h) = info.resolution();
            format_flag(info.pixel_format()).is_some()
                && w >= MIN_W as usize
                && h >= MIN_H as usize
                && w <= MAX_W as usize
                && h <= MAX_H as usize
                && info.stride() >= w
        };

        if chosen.is_none() && !cur_usable {
            // Last resort: any usable linear mode.
            chosen = gop.modes().find(|m| mode_geometry(m).is_some());
        }

        if let Some(m) = chosen {
            let Some((tw, th, _)) = mode_geometry(&m) else {
                continue;
            };
            let (cw, ch) = gop.current_mode_info().resolution();
            if cw != tw as usize || ch != th as usize {
                if gop.set_mode(&m).is_err() {
                    // If switching failed, keep this handle only when its
                    // current mode is still usable.
                    if !cur_usable {
                        continue;
                    }
                }
            }
        }

        if let Ok(display) = current_display(&mut gop) {
            return Ok((handle, display));
        }
    }
    Err("UEFI GOP has no usable 32bpp linear mode")
}

/// Locate the active GOP, choose a comfortable initial mode, keep Boot
/// Services alive for runtime switching, and return the framebuffer geometry.
/// Must be called before our own GDT/IDT takeover.
pub fn init() -> Result<DisplayMode, &'static str> {
    // Capture the firmware's tables before anything replaces them.
    let fw = FirmwareTables {
        gdt: sgdt(),
        idt: sidt(),
        cs: CS::get_reg(),
        ss: SS::get_reg(),
        ds: DS::get_reg(),
        es: ES::get_reg(),
        fs: FS::get_reg(),
        gs: GS::get_reg(),
    };

    let (handle, mode) = find_best_handle()?;
    GOP_HANDLE.store(handle.as_ptr() as usize, Ordering::Release);
    *FW_TABLES.lock() = Some(fw);
    Ok(mode)
}

/// Check whether the firmware advertises a usable mode of exactly `w` x `h`.
pub fn has_mode(w: u32, h: u32) -> Result<(), &'static str> {
    with_firmware_tables(|| {
        let gop = open_stored_gop()?;
        if find_mode(&gop, w, h, None).is_some() {
            Ok(())
        } else {
            Err("mode not supported by UEFI GOP (run 'res' to list modes)")
        }
    })
}

/// Switch to `w` x `h` if the firmware advertises that exact mode.
pub fn set_mode(w: u32, h: u32) -> Result<DisplayMode, &'static str> {
    let result = with_firmware_tables(|| {
        let mut gop = open_stored_gop()?;
        // Prefer a mode with the current pixel format to avoid re-encoding.
        let prefer_rgb = format_flag(gop.current_mode_info().pixel_format());
        let mode = find_mode(&gop, w, h, prefer_rgb)
            .ok_or("mode not supported by UEFI GOP (run 'res' to list modes)")?;
        gop.set_mode(&mode)
            .map_err(|_| "UEFI GOP rejected the requested mode")?;
        current_display(&mut gop)
    });
    // Firmware GOP SetMode can reprogram/disable the legacy PIC, PIT or
    // local APIC on real hardware; restore our timer and IRQ mask either way.
    crate::interrupts::rearm_irqs();
    result
}

/// List the distinct linear modes advertised by the firmware.
pub fn available_modes() -> Result<Vec<(u32, u32)>, &'static str> {
    with_firmware_tables(|| {
        let gop = open_stored_gop()?;
        let mut modes = Vec::new();
        for m in gop.modes() {
            if let Some((w, h, _)) = mode_geometry(&m) {
                modes.push((w, h));
            }
        }
        modes.sort_unstable();
        modes.dedup();
        Ok(modes)
    })
}
