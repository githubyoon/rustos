//! Native VMware SVGA II mode switching and framebuffer presentation.
//!
//! VMware's virtual GPU exposes a register interface that can be programmed
//! directly over the PCI I/O BAR (SVGA II, 15ad:0405).  Programming
//! `SVGA_REG_WIDTH`/`HEIGHT` (and the pitch lock) changes the host-visible
//! resolution immediately, for any mode that fits in the adapter's VRAM and
//! configured maximum dimensions.
//!
//! This is the same legacy-display path used by Linux `vmwgfx` and the VMware
//! Xorg driver.  Using it instead of UEFI GOP `SetMode` removes VMware's
//! firmware mode-list restriction (so every RustOS preset and custom `WxH`
//! works) and lets the kernel exit Boot Services normally.
//!
//! The host does not scan guest VRAM continuously in this mode: after drawing
//! to the framebuffer the guest has to queue an `SVGA_CMD_UPDATE` command in
//! the FIFO (BAR2).  `update_rect()` initializes a minimal FIFO once and sends
//! those presentation commands.

use core::sync::atomic::{fence, Ordering};

use spin::Mutex;

use crate::serial::{inl, outl};

const PCI_CONFIG_ADDR: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;
const PCI_VENDOR_VMWARE: u16 = 0x15AD;
const PCI_DEVICE_SVGA2: u16 = 0x0405;
const PCI_DEVICE_SVGA3: u16 = 0x0406;

const SVGA_REG_ID: u32 = 0;
const SVGA_REG_ENABLE: u32 = 1;
const SVGA_REG_WIDTH: u32 = 2;
const SVGA_REG_HEIGHT: u32 = 3;
const SVGA_REG_MAX_WIDTH: u32 = 4;
const SVGA_REG_MAX_HEIGHT: u32 = 5;
const SVGA_REG_DEPTH: u32 = 6;
const SVGA_REG_BITS_PER_PIXEL: u32 = 7;
const SVGA_REG_BYTES_PER_LINE: u32 = 12;
const SVGA_REG_FB_START: u32 = 13;
const SVGA_REG_FB_OFFSET: u32 = 14;
const SVGA_REG_VRAM_SIZE: u32 = 15;
const SVGA_REG_MEM_SIZE: u32 = 19;
const SVGA_REG_CONFIG_DONE: u32 = 20;
const SVGA_REG_SYNC: u32 = 21;
const SVGA_REG_MEM_REGS: u32 = 30;
const SVGA_REG_CAPABILITIES: u32 = 17;
const SVGA_REG_PITCHLOCK: u32 = 32;

const SVGA_ID_2: u32 = 0x9000_0002;
const SVGA_ENABLE_ENABLE: u32 = 1;
const SVGA_ENABLE_HIDE: u32 = 2;
const SVGA_CAP_EXTENDED_FIFO: u32 = 0x0000_8000;
const SVGA_CAP_PITCHLOCK: u32 = 0x0002_0000;
const SVGA_FIFO_CAP_RESERVE: u32 = 1 << 6;

const SVGA_SYNC_GENERIC: u32 = 1;
const SVGA_CMD_UPDATE: u32 = 1;

// FIFO header dword offsets (byte offsets are these * 4).
const SVGA_FIFO_MIN: u32 = 0;
const SVGA_FIFO_MAX: u32 = 1;
const SVGA_FIFO_NEXT_CMD: u32 = 2;
const SVGA_FIFO_STOP: u32 = 3;
const SVGA_FIFO_CAPABILITIES: u32 = 4;
const SVGA_FIFO_RESERVED: u32 = 14;
const SVGA_FIFO_BUSY: u32 = 290;

#[derive(Clone, Copy)]
struct SvgaInfo {
    io_base: u16,
    fifo_base: u64,
    max_width: u32,
    max_height: u32,
    vram_size: u32,
    capabilities: u32,
    fifo_caps: u32,
}

static INFO: Mutex<Option<SvgaInfo>> = Mutex::new(None);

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

fn pci_write32(bus: u8, dev: u8, func: u8, offset: u8, value: u32) {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    unsafe {
        outl(PCI_CONFIG_ADDR, addr);
        outl(PCI_CONFIG_DATA, value);
    }
}

fn find_svga() -> Option<(u8, u8, u8, u16)> {
    for bus in 0..=255u16 {
        let bus = bus as u8;
        for dev in 0..32u8 {
            let id = pci_read32(bus, dev, 0, 0);
            if id == 0xFFFF_FFFF || (id & 0xFFFF) as u16 != PCI_VENDOR_VMWARE {
                continue;
            }
            let header = pci_read32(bus, dev, 0, 0x0C);
            let multifunction = (header >> 16) & 0x80 != 0;
            let functions = if multifunction { 8 } else { 1 };
            for func in 0..functions {
                let id = pci_read32(bus, dev, func, 0);
                if (id & 0xFFFF) as u16 != PCI_VENDOR_VMWARE {
                    continue;
                }
                let device = (id >> 16) as u16;
                if device == PCI_DEVICE_SVGA2 || device == PCI_DEVICE_SVGA3 {
                    return Some((bus, dev, func, device));
                }
            }
        }
    }
    None
}

fn reg_read(info: &SvgaInfo, reg: u32) -> u32 {
    unsafe {
        outl(info.io_base, reg);
        inl(info.io_base + 1)
    }
}

fn reg_write(info: &SvgaInfo, reg: u32, value: u32) {
    unsafe {
        outl(info.io_base, reg);
        outl(info.io_base + 1, value);
    }
}

#[inline]
fn fifo_ptr(info: &SvgaInfo, dword_index: u32) -> *mut u32 {
    (info.fifo_base + (dword_index as u64) * 4) as *mut u32
}

#[inline]
unsafe fn fifo_read(info: &SvgaInfo, dword_index: u32) -> u32 {
    unsafe { core::ptr::read_volatile(fifo_ptr(info, dword_index)) }
}

#[inline]
unsafe fn fifo_write(info: &SvgaInfo, dword_index: u32, value: u32) {
    unsafe { core::ptr::write_volatile(fifo_ptr(info, dword_index), value) }
}

fn info() -> Option<SvgaInfo> {
    *INFO.lock()
}

/// Initialize a minimal command FIFO in BAR2, modeled on Linux vmwgfx's
/// `vmw_fifo_create()`.  Only the 20-byte `SVGA_CMD_UPDATE` command is used.
fn setup_fifo(info: &mut SvgaInfo) -> Result<(), &'static str> {
    let mem_size = reg_read(info, SVGA_REG_MEM_SIZE);
    if info.fifo_base == 0 || mem_size < 64 * 1024 {
        return Err("VMware SVGA FIFO memory unavailable");
    }

    // Hide the display while programming the FIFO, like the Linux driver.
    reg_write(info, SVGA_REG_ENABLE, SVGA_ENABLE_ENABLE | SVGA_ENABLE_HIDE);

    let mut min = 4u32;
    if info.capabilities & SVGA_CAP_EXTENDED_FIFO != 0 {
        min = reg_read(info, SVGA_REG_MEM_REGS) << 2;
    }
    if min < 4096 {
        min = 4096;
    }
    if min.saturating_add(64) >= mem_size {
        return Err("VMware SVGA FIFO memory is too small");
    }
    let max = mem_size;

    unsafe {
        fifo_write(info, SVGA_FIFO_MIN, min);
        fifo_write(info, SVGA_FIFO_MAX, max);
    }
    fence(Ordering::SeqCst);
    unsafe {
        fifo_write(info, SVGA_FIFO_NEXT_CMD, min);
        fifo_write(info, SVGA_FIFO_STOP, min);
        fifo_write(info, SVGA_FIFO_BUSY, 0);
    }
    fence(Ordering::SeqCst);
    reg_write(info, SVGA_REG_CONFIG_DONE, 1);
    fence(Ordering::SeqCst);

    let actual_min = unsafe { fifo_read(info, SVGA_FIFO_MIN) };
    let actual_max = unsafe { fifo_read(info, SVGA_FIFO_MAX) };
    let caps = unsafe { fifo_read(info, SVGA_FIFO_CAPABILITIES) };
    if actual_min >= actual_max || actual_max > mem_size {
        return Err("VMware SVGA FIFO could not be initialized");
    }
    info.fifo_caps = caps;
    Ok(())
}

/// Probe for a VMware SVGA II adapter, initialize its register interface and
/// command FIFO.  The result is cached; calling this more than once is safe.
pub fn probe() -> bool {
    let mut guard = INFO.lock();
    if guard.is_some() {
        return true;
    }
    let Some((bus, dev, func, device)) = find_svga() else {
        return false;
    };
    if device != PCI_DEVICE_SVGA2 {
        // SVGA3 uses GMR-backed FIFO memory (BAR2 is VRAM); keep the UEFI GOP
        // path for that variant instead of driving a half-initialized device.
        crate::serial_println!("[svga] VMware SVGA3 detected: using UEFI GOP path");
        return false;
    }

    // Enable I/O, memory and bus master in the PCI command register.
    let cmd = pci_read32(bus, dev, func, 0x04);
    pci_write32(bus, dev, func, 0x04, cmd | 0x7);

    let bar0 = pci_read32(bus, dev, func, 0x10);
    if bar0 & 1 == 0 {
        return false;
    }
    let io_base = (bar0 & 0xFFFC) as u16;
    if io_base == 0 {
        return false;
    }

    let bar2 = pci_read32(bus, dev, func, 0x18);
    if bar2 & 1 != 0 || bar2 & !0xF == 0 {
        return false;
    }
    let mut fifo_base = (bar2 & !0xF) as u64;
    if (bar2 >> 1) & 0x3 == 0x2 {
        let hi = pci_read32(bus, dev, func, 0x1C);
        fifo_base |= (hi as u64) << 32;
    }

    let mut dev_info = SvgaInfo {
        io_base,
        fifo_base,
        max_width: 0,
        max_height: 0,
        vram_size: 0,
        capabilities: 0,
        fifo_caps: 0,
    };

    reg_write(&dev_info, SVGA_REG_ID, SVGA_ID_2);
    if reg_read(&dev_info, SVGA_REG_ID) != SVGA_ID_2 {
        return false;
    }

    dev_info.max_width = reg_read(&dev_info, SVGA_REG_MAX_WIDTH);
    dev_info.max_height = reg_read(&dev_info, SVGA_REG_MAX_HEIGHT);
    dev_info.vram_size = reg_read(&dev_info, SVGA_REG_VRAM_SIZE);
    dev_info.capabilities = reg_read(&dev_info, SVGA_REG_CAPABILITIES);
    let depth = reg_read(&dev_info, SVGA_REG_DEPTH);
    let bpp = reg_read(&dev_info, SVGA_REG_BITS_PER_PIXEL);
    let width = reg_read(&dev_info, SVGA_REG_WIDTH);
    let height = reg_read(&dev_info, SVGA_REG_HEIGHT);
    let fb_start = reg_read(&dev_info, SVGA_REG_FB_START);
    let fb_offset = reg_read(&dev_info, SVGA_REG_FB_OFFSET);
    let mem_size = reg_read(&dev_info, SVGA_REG_MEM_SIZE);

    if dev_info.max_width < crate::display::MIN_W
        || dev_info.max_height < crate::display::MIN_H
        || dev_info.vram_size < 4 * 1024 * 1024
        || depth != 24
        || (bpp != 0 && bpp != 32)
    {
        return false;
    }

    if setup_fifo(&mut dev_info).is_err() {
        return false;
    }

    crate::serial_println!(
        "[svga] VMware SVGAII {}x{} depth {} bpp {} vram {} KiB max {}x{} fb {:#x}+{:#x} fifo {:#x}/{} KiB caps {:#x} pitchlock={}",
        width,
        height,
        depth,
        bpp,
        dev_info.vram_size / 1024,
        dev_info.max_width,
        dev_info.max_height,
        fb_start,
        fb_offset,
        dev_info.fifo_base,
        mem_size / 1024,
        dev_info.fifo_caps,
        if dev_info.capabilities & SVGA_CAP_PITCHLOCK != 0 {
            "yes"
        } else {
            "no"
        }
    );

    *guard = Some(dev_info);
    true
}

pub fn max_mode() -> Option<(u32, u32)> {
    info().map(|i| (i.max_width, i.max_height))
}

/// Check whether `w` x `h` fits both the adapter maximum and VRAM.
pub fn fits(w: u32, h: u32) -> Result<(), &'static str> {
    crate::display::validate_basic(w, h)?;
    let info = info().ok_or("VMware SVGA not available")?;
    if w > info.max_width || h > info.max_height {
        return Err("resolution exceeds VMware SVGA device maximum");
    }
    let bytes = (w as u64)
        .checked_mul(h as u64)
        .and_then(|p| p.checked_mul(4))
        .ok_or("resolution is too large")?;
    if bytes > info.vram_size as u64 {
        return Err("resolution exceeds video memory");
    }
    Ok(())
}

/// Program a new 32bpp linear mode and return its stride in pixels.
pub fn set_mode(w: u32, h: u32) -> Result<u32, &'static str> {
    fits(w, h)?;
    let info = info().ok_or("VMware SVGA not available")?;
    let pitch = w.checked_mul(4).ok_or("resolution is too large")?;
    let has_pitchlock = info.capabilities & SVGA_CAP_PITCHLOCK != 0;

    let old_w = reg_read(&info, SVGA_REG_WIDTH);
    let old_h = reg_read(&info, SVGA_REG_HEIGHT);
    let old_enable = reg_read(&info, SVGA_REG_ENABLE);
    let old_config = reg_read(&info, SVGA_REG_CONFIG_DONE);
    let old_pitch = if has_pitchlock {
        reg_read(&info, SVGA_REG_PITCHLOCK)
    } else {
        0
    };

    let restore = || {
        if has_pitchlock {
            reg_write(&info, SVGA_REG_PITCHLOCK, old_pitch);
        }
        reg_write(&info, SVGA_REG_WIDTH, old_w);
        reg_write(&info, SVGA_REG_HEIGHT, old_h);
        reg_write(&info, SVGA_REG_ENABLE, old_enable);
        if old_config == 0 {
            reg_write(&info, SVGA_REG_CONFIG_DONE, old_config);
        }
    };

    if old_config == 0 {
        reg_write(&info, SVGA_REG_CONFIG_DONE, 1);
    }
    if has_pitchlock {
        reg_write(&info, SVGA_REG_PITCHLOCK, pitch);
    }
    reg_write(&info, SVGA_REG_WIDTH, w);
    reg_write(&info, SVGA_REG_HEIGHT, h);
    // Unhide the display after the mode has been programmed.
    reg_write(&info, SVGA_REG_ENABLE, SVGA_ENABLE_ENABLE);

    let actual_w = reg_read(&info, SVGA_REG_WIDTH);
    let actual_h = reg_read(&info, SVGA_REG_HEIGHT);
    let stride = reg_read(&info, SVGA_REG_BYTES_PER_LINE);
    if actual_w != w || actual_h != h || stride < pitch {
        restore();
        return Err("VMware SVGA rejected the requested mode");
    }
    Ok(stride / 4)
}

/// Queue an `SVGA_CMD_UPDATE` for a rectangle, asking the VMware host to copy
/// the updated VRAM region to the VM display / VNC surface.  Returns false if
/// the FIFO is not ready or temporarily full (the next frame will retry).
pub fn update_rect(x: u32, y: u32, w: u32, h: u32) -> bool {
    if w == 0 || h == 0 {
        return true;
    }
    let Some(info) = info() else {
        return false;
    };
    if info.fifo_base == 0 {
        return false;
    }

    const CMD_BYTES: u32 = 20;
    let cmd = [SVGA_CMD_UPDATE, x, y, w, h];

    unsafe {
        let min = fifo_read(&info, SVGA_FIFO_MIN);
        let max = fifo_read(&info, SVGA_FIFO_MAX);
        let mut next = fifo_read(&info, SVGA_FIFO_NEXT_CMD);
        let stop = fifo_read(&info, SVGA_FIFO_STOP);
        if min >= max || max - min < CMD_BYTES + 8 {
            return false;
        }
        if next < min || next >= max || stop < min || stop >= max {
            return false;
        }
        // Ring free space between the producer (next) and consumer (stop).
        let free = if next >= stop {
            (max - next) + (stop - min)
        } else {
            stop - next
        };
        if free <= CMD_BYTES + 4 {
            return false;
        }

        if info.fifo_caps & SVGA_FIFO_CAP_RESERVE != 0 {
            fifo_write(&info, SVGA_FIFO_RESERVED, CMD_BYTES);
            fence(Ordering::SeqCst);
            let mut off = next;
            for dword in cmd {
                fifo_write(&info, off >> 2, dword);
                off += 4;
                if off >= max {
                    off = min;
                }
            }
            next = off;
            fence(Ordering::SeqCst);
            fifo_write(&info, SVGA_FIFO_NEXT_CMD, next);
            fifo_write(&info, SVGA_FIFO_RESERVED, 0);
        } else {
            // Legacy non-reservable FIFO: publish one dword at a time.
            let mut off = next;
            for dword in cmd {
                fifo_write(&info, off >> 2, dword);
                off += 4;
                if off >= max {
                    off = min;
                }
                fifo_write(&info, SVGA_FIFO_NEXT_CMD, off);
                fence(Ordering::SeqCst);
            }
        }
        fence(Ordering::SeqCst);

        // Ping the host (same BUSY/SYNC handshake as Linux vmwgfx).
        if fifo_read(&info, SVGA_FIFO_BUSY) == 0 {
            fifo_write(&info, SVGA_FIFO_BUSY, 1);
            fence(Ordering::SeqCst);
            reg_write(&info, SVGA_REG_SYNC, SVGA_SYNC_GENERIC);
        }
    }
    true
}

/// Kept for diagnostics/tests.
#[allow(dead_code)]
pub fn fifo_busy() -> u32 {
    match info() {
        Some(info) if info.fifo_base != 0 => unsafe { fifo_read(&info, SVGA_FIFO_BUSY) },
        _ => 0,
    }
}
