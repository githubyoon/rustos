//! Runtime display-resolution switching for QEMU's Bochs VGA (stdvga).
//!
//! After `ExitBootServices` the UEFI GOP can no longer be called, but the
//! Bochs VBE DISPI I/O interface (ports 0x1CE/0x1CF) remains available on
//! QEMU's standard VGA adapter.  It lets us reprogram the linear framebuffer
//! timings and any resolution that fits in video memory at runtime.  On
//! machines without the Bochs interface the display module uses the firmware
//! UEFI GOP instead (see `gop.rs`).

use crate::serial::{inw, outw};

const VBE_INDEX: u16 = 0x1CE;
const VBE_DATA: u16 = 0x1CF;

const REG_ID: u16 = 0;
const REG_XRES: u16 = 1;
const REG_YRES: u16 = 2;
const REG_BPP: u16 = 3;
const REG_ENABLE: u16 = 4;
const REG_VIRT_WIDTH: u16 = 6;
const REG_VIRT_HEIGHT: u16 = 7;
const REG_X_OFFSET: u16 = 8;
const REG_Y_OFFSET: u16 = 9;
const REG_VIDEO_MEMORY_64K: u16 = 0x0A;

const ENABLE_LFB: u16 = 0x41; // ENABLED | LFB

pub const MAX_DIMENSION: u32 = 8192;

fn reg_read(idx: u16) -> u16 {
    unsafe {
        outw(VBE_INDEX, idx);
        inw(VBE_DATA)
    }
}

fn reg_write(idx: u16, value: u16) {
    unsafe {
        outw(VBE_INDEX, idx);
        outw(VBE_DATA, value);
    }
}

/// True if the Bochs VBE DISPI device responds with a known version ID.
pub fn available() -> bool {
    let id = reg_read(REG_ID);
    (0xB0C0..=0xB0C5).contains(&id)
}

/// Video memory size reported by Bochs VBE DISPI (in bytes), if available.
pub fn video_memory_bytes() -> Option<u32> {
    if !available() {
        return None;
    }
    let blocks = reg_read(REG_VIDEO_MEMORY_64K) as u32;
    if blocks == 0 {
        None
    } else {
        blocks.checked_mul(65536)
    }
}

/// Current mode programmed into the Bochs VBE device.
#[allow(dead_code)]
pub fn current_mode() -> Option<(u32, u32)> {
    if !available() {
        return None;
    }
    let w = reg_read(REG_XRES) as u32;
    let h = reg_read(REG_YRES) as u32;
    if w != 0 && h != 0 {
        Some((w, h))
    } else {
        None
    }
}

/// Check whether a 32bpp linear mode of `w` x `h` is within Bochs VBE limits
/// and fits in the adapter's video memory.
pub fn fits(w: u32, h: u32) -> Result<(), &'static str> {
    crate::display::validate_basic(w, h)?;
    if !available() {
        return Err("Bochs VBE not available on this display adapter");
    }
    if w > MAX_DIMENSION || h > MAX_DIMENSION || w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err("resolution out of range");
    }
    // QEMU/Bochs VBE truncates horizontal resolution to a multiple of 8.
    if w % 8 != 0 {
        return Err("width must be a multiple of 8 on Bochs VBE (e.g. 1360 instead of 1366)");
    }
    let bytes = (w as u64)
        .checked_mul(h as u64)
        .and_then(|p| p.checked_mul(4))
        .ok_or("resolution is too large")?;
    if bytes > u32::MAX as u64 {
        return Err("resolution is too large");
    }
    if let Some(vram) = video_memory_bytes() {
        if bytes > vram as u64 {
            return Err("resolution exceeds video memory");
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct VbeRegs {
    xres: u16,
    yres: u16,
    bpp: u16,
    enable: u16,
    virt_w: u16,
    virt_h: u16,
    xoff: u16,
    yoff: u16,
}

fn save_regs() -> VbeRegs {
    VbeRegs {
        xres: reg_read(REG_XRES),
        yres: reg_read(REG_YRES),
        bpp: reg_read(REG_BPP),
        enable: reg_read(REG_ENABLE),
        virt_w: reg_read(REG_VIRT_WIDTH),
        virt_h: reg_read(REG_VIRT_HEIGHT),
        xoff: reg_read(REG_X_OFFSET),
        yoff: reg_read(REG_Y_OFFSET),
    }
}

fn write_geometry(xres: u16, yres: u16, bpp: u16, virt_w: u16, virt_h: u16, xoff: u16, yoff: u16) {
    reg_write(REG_XRES, xres);
    reg_write(REG_YRES, yres);
    reg_write(REG_BPP, bpp);
    reg_write(REG_VIRT_WIDTH, virt_w);
    reg_write(REG_VIRT_HEIGHT, virt_h);
    reg_write(REG_X_OFFSET, xoff);
    reg_write(REG_Y_OFFSET, yoff);
}

fn restore_regs(old: VbeRegs) {
    reg_write(REG_ENABLE, 0);
    write_geometry(
        old.xres, old.yres, old.bpp, old.virt_w, old.virt_h, old.xoff, old.yoff,
    );
    reg_write(REG_ENABLE, old.enable);
}

/// Switch the Bochs VBE linear framebuffer to `w` x `h` x 32bpp.
/// The framebuffer base address does not change.  Any size that fits in the
/// device's video memory is accepted (not just a fixed preset table).  On
/// failure the previous mode is restored so the desktop stays usable.
pub fn set_mode(w: u32, h: u32) -> Result<u32, &'static str> {
    fits(w, h)?;

    let old = save_regs();
    // Disable first, program all geometry registers, then enable with LFB.
    reg_write(REG_ENABLE, 0);
    write_geometry(w as u16, h as u16, 32, w as u16, h as u16, 0, 0);
    reg_write(REG_ENABLE, ENABLE_LFB);

    // Bochs VBE may round the virtual width (scanline stride) up for
    // alignment, and QEMU returns a synthetic value for VIRT_HEIGHT in linear
    // mode (it only controls panning), so verify the real geometry and use
    // the stride actually reported by the device.
    let stride = reg_read(REG_VIRT_WIDTH) as u32;
    let ok = reg_read(REG_XRES) as u32 == w
        && reg_read(REG_YRES) as u32 == h
        && reg_read(REG_BPP) == 32
        && stride >= w
        && reg_read(REG_X_OFFSET) == 0
        && reg_read(REG_Y_OFFSET) == 0
        && reg_read(REG_ENABLE) & ENABLE_LFB == ENABLE_LFB;
    if ok {
        Ok(stride)
    } else {
        restore_regs(old);
        Err("display rejected the requested mode")
    }
}
