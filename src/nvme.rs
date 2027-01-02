//! Minimal native PCIe NVMe driver fallback.
//!
//! This is a polling, single-queue driver used when firmware does not expose a
//! usable UEFI Block I/O handle for an NVMe controller.  It is also useful on
//! paths that exit Boot Services: queue and data memory comes from the kernel
//! heap, so no UEFI allocation or protocol calls are needed after probe.
//!
//! Scope and limits:
//!
//! * one active namespace per controller, NVM command set only
//! * one admin queue and one I/O queue with at most 64 entries each
//! * 4 KiB controller page size and transfers through an 8 KiB PRP buffer
//! * polling only (no MSI/MSI-X interrupts) and no hot-remove/reset recovery
//! * runtime-added controllers can be found by rescanning PCI when their BAR
//!   is unassigned and the upstream bridge has a free memory window
//! * no IOMMU mapping; firmware/architecture must allow the identity-mapped
//!   DMA addresses used by this kernel
//!
//! The block layer above this module adapts larger native logical blocks (for
//! example 4Kn media) to 512-byte RSFS sectors.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::alloc::Layout;
use core::ptr::NonNull;
use core::sync::atomic::{fence, Ordering};
use spin::Mutex;

use crate::serial::{inl, outl};

const PCI_CONFIG_ADDR: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;
const PCI_CLASS_STORAGE: u32 = 0x01;
const PCI_CLASS_BRIDGE: u32 = 0x06;
const PCI_SUBCLASS_PCI_BRIDGE: u32 = 0x04;
const PCI_SUBCLASS_NVME: u32 = 0x08;
const PCI_PROGIF_NVME: u32 = 0x02;

const PAGE_SIZE: usize = 4096;
const NVME_MAX_XFER: usize = 2 * PAGE_SIZE;
const QUEUE_DEPTH: u16 = 64;

// Register offsets in the NVMe controller BAR0.
const REG_CAP: u64 = 0x00;
const REG_CC: u64 = 0x14;
const REG_CSTS: u64 = 0x1C;
const REG_AQA: u64 = 0x24;
const REG_ASQ: u64 = 0x28;
const REG_ACQ: u64 = 0x30;
const REG_INTMS: u64 = 0x0C;
const DOORBELL_BASE: u64 = 0x1000;

// Admin command opcodes.
const ADMIN_CREATE_IO_SQ: u8 = 0x01;
const ADMIN_CREATE_IO_CQ: u8 = 0x05;
const ADMIN_IDENTIFY: u8 = 0x06;

// NVM I/O command opcodes.
const IO_FLUSH: u8 = 0x00;
const IO_WRITE: u8 = 0x01;
const IO_READ: u8 = 0x02;

// Identify CNS values.
const CNS_NAMESPACE: u8 = 0x00;
const CNS_CONTROLLER: u8 = 0x01;
const CNS_ACTIVE_NAMESPACES: u8 = 0x02;

const RESET_TIMEOUT_LOOPS: u32 = 100_000_000;
const COMMAND_TIMEOUT_LOOPS: u32 = 50_000_000;

// One 8-page DMA allocation holds both admin queues, both I/O queues, the
// identify buffer, and the 8KiB data transfer buffer.
const DMA_PAGES: usize = 8;
const ADMIN_SQ_OFF: usize = 0 * PAGE_SIZE;
const ADMIN_CQ_OFF: usize = 1 * PAGE_SIZE;
const IO_SQ_OFF: usize = 2 * PAGE_SIZE;
const IO_CQ_OFF: usize = 3 * PAGE_SIZE;
const IDENTIFY_OFF: usize = 4 * PAGE_SIZE;
const DATA_OFF: usize = 5 * PAGE_SIZE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NvmeError {
    NoController,
    InvalidRequest,
    OutOfBounds,
    InvalidBar,
    Unsupported,
    UnsupportedBlockSize,
    ResetFailed,
    QueueSetupFailed,
    IdentifyFailed,
    NoNamespace,
    Timeout,
    Io,
    DmaAllocationFailed,
}

impl NvmeError {
    pub fn message(self) -> &'static str {
        match self {
            NvmeError::NoController => "NVMe controller not found",
            NvmeError::InvalidRequest => "invalid NVMe request",
            NvmeError::OutOfBounds => "NVMe request outside namespace capacity",
            NvmeError::InvalidBar => "NVMe BAR is not a usable memory BAR",
            NvmeError::Unsupported => "NVMe controller requires an unsupported feature",
            NvmeError::UnsupportedBlockSize => "unsupported NVMe logical block size",
            NvmeError::ResetFailed => "NVMe controller reset failed",
            NvmeError::QueueSetupFailed => "NVMe I/O queue setup failed",
            NvmeError::IdentifyFailed => "NVMe identify command failed",
            NvmeError::NoNamespace => "NVMe controller has no active namespace",
            NvmeError::Timeout => "NVMe command timed out",
            NvmeError::Io => "NVMe I/O error",
            NvmeError::DmaAllocationFailed => "NVMe DMA allocation failed",
        }
    }
}

#[derive(Clone)]
pub struct NvmeDeviceInfo {
    /// Index into the native controller table, present only for usable devices.
    pub controller: Option<usize>,
    pub pci: (u8, u8, u8),
    pub namespace_id: u32,
    pub model: String,
    pub block_size: u32,
    pub capacity_blocks: u64,
    pub usable: bool,
    pub skip_reason: Option<String>,
}

/// Page-aligned, physically contiguous DMA memory carved from the kernel heap.
/// The kernel heap lives in the identity-mapped image/BSS, so its address is a
/// valid DMA address after ExitBootServices as well.
struct DmaAlloc {
    ptr: NonNull<u8>,
    layout: Layout,
}

unsafe impl Send for DmaAlloc {}

impl DmaAlloc {
    fn allocate(pages: usize) -> Result<Self, NvmeError> {
        let size = pages
            .checked_mul(PAGE_SIZE)
            .ok_or(NvmeError::DmaAllocationFailed)?;
        let layout =
            Layout::from_size_align(size, PAGE_SIZE).map_err(|_| NvmeError::DmaAllocationFailed)?;
        let raw = unsafe { alloc::alloc::alloc_zeroed(layout) };
        let ptr = NonNull::new(raw).ok_or(NvmeError::DmaAllocationFailed)?;
        Ok(Self { ptr, layout })
    }

    fn addr(&self) -> u64 {
        self.ptr.as_ptr() as u64
    }
}

impl Drop for DmaAlloc {
    fn drop(&mut self) {
        // Safety: allocation came from the global allocator with `self.layout`
        // and is not referenced anywhere else once this owner is dropped.
        unsafe { alloc::alloc::dealloc(self.ptr.as_ptr(), self.layout) };
    }
}

struct Controller {
    model: String,
    mmio: u64,
    stride: u32,
    queue_depth: u16,
    pci: (u8, u8, u8),
    namespace_id: u32,
    block_size: u32,
    capacity_blocks: u64,
    admin_sq: u64,
    admin_cq: u64,
    io_sq: u64,
    io_cq: u64,
    identify_buf: u64,
    data_buf: u64,
    admin_tail: u16,
    admin_head: u16,
    admin_phase: bool,
    io_tail: u16,
    io_head: u16,
    io_phase: bool,
    next_cid: u16,
    _dma: DmaAlloc,
}

struct NvmeState {
    controllers: Vec<Controller>,
    devices: Vec<NvmeDeviceInfo>,
    /// PCI (device, function) pairs owned by firmware and left untouched.
    excluded_pci: Vec<(u8, u8)>,
}

static STATE: Mutex<NvmeState> = Mutex::new(NvmeState {
    controllers: Vec::new(),
    devices: Vec::new(),
    excluded_pci: Vec::new(),
});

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

#[derive(Clone, Copy)]
struct PciWindow {
    base: u64,
    limit: u64,
}

fn pci_nvme_bar_size(bus: u8, dev: u8, func: u8, is_64: bool) -> Result<u64, NvmeError> {
    let cmd = pci_read32(bus, dev, func, 0x04);
    pci_write32(bus, dev, func, 0x04, cmd & !0x2);
    let orig_lo = pci_read32(bus, dev, func, 0x10);
    let orig_hi = if is_64 {
        pci_read32(bus, dev, func, 0x14)
    } else {
        0
    };
    pci_write32(bus, dev, func, 0x10, 0xFFFF_FFFF);
    if is_64 {
        pci_write32(bus, dev, func, 0x14, 0xFFFF_FFFF);
    }
    let lo = pci_read32(bus, dev, func, 0x10);
    let hi = if is_64 {
        pci_read32(bus, dev, func, 0x14)
    } else {
        0
    };
    pci_write32(bus, dev, func, 0x10, orig_lo);
    if is_64 {
        pci_write32(bus, dev, func, 0x14, orig_hi);
    }
    pci_write32(bus, dev, func, 0x04, cmd);
    let mut mask = ((!lo) | 0xF) as u64;
    if is_64 {
        mask |= (!hi as u64) << 32;
    }
    let size = mask.wrapping_add(1);
    if size < PAGE_SIZE as u64 || !size.is_power_of_two() {
        return Err(NvmeError::InvalidBar);
    }
    Ok(size)
}

fn pci_read_bridge_window(
    bus: u8,
    dev: u8,
    func: u8,
    prefetch: bool,
) -> Option<PciWindow> {
    let (base, limit) = if prefetch {
        let low = pci_read32(bus, dev, func, 0x24);
        let base_hi = pci_read32(bus, dev, func, 0x28) as u64;
        let limit_hi = pci_read32(bus, dev, func, 0x2C) as u64;
        let base = (((low & 0xFFF0) as u64) << 16) | (base_hi << 32);
        let limit = ((((low >> 16) & 0xFFF0) as u64) << 16)
            | 0xFFFFF
            | (limit_hi << 32);
        (base, limit)
    } else {
        let low = pci_read32(bus, dev, func, 0x20);
        let base = ((low & 0xFFF0) as u64) << 16;
        let limit = ((((low >> 16) & 0xFFF0) as u64) << 16) | 0xFFFFF;
        (base, limit)
    };
    if base == 0 || base > limit {
        None
    } else {
        Some(PciWindow { base, limit })
    }
}

fn pci_bridge_window(bus: u8, dev: u8, func: u8, prefetch: bool) -> Option<PciWindow> {
    if prefetch {
        pci_read_bridge_window(bus, dev, func, true)
            .or_else(|| pci_read_bridge_window(bus, dev, func, false))
    } else {
        pci_read_bridge_window(bus, dev, func, false)
            .or_else(|| pci_read_bridge_window(bus, dev, func, true))
    }
}

/// Find the narrowest upstream PCI bridge window covering `target_bus`.
fn pci_parent_window(target_bus: u8, prefetch: bool) -> Option<PciWindow> {
    if target_bus == 0 {
        return None;
    }
    let mut best: Option<(u16, PciWindow)> = None;
    for bus in 0..=255u16 {
        let bus = bus as u8;
        for dev in 0..32u8 {
            let id = pci_read32(bus, dev, 0, 0);
            if id == 0xFFFF_FFFF {
                continue;
            }
            let header = pci_read32(bus, dev, 0, 0x0C);
            let functions = if (header >> 16) & 0x80 != 0 { 8u8 } else { 1u8 };
            for func in 0..functions {
                if pci_read32(bus, dev, func, 0) == 0xFFFF_FFFF {
                    continue;
                }
                let class = pci_read32(bus, dev, func, 0x08);
                if (class >> 24) != PCI_CLASS_BRIDGE
                    || ((class >> 16) & 0xFF) != PCI_SUBCLASS_PCI_BRIDGE
                {
                    continue;
                }
                let header_type = (pci_read32(bus, dev, func, 0x0C) >> 16) & 0x7F;
                if header_type != 1 {
                    continue;
                }
                let buses = pci_read32(bus, dev, func, 0x18);
                let secondary = ((buses >> 8) & 0xFF) as u8;
                let subordinate = ((buses >> 16) & 0xFF) as u8;
                if secondary == 0
                    || target_bus < secondary
                    || target_bus > subordinate
                {
                    continue;
                }
                let Some(window) = pci_bridge_window(bus, dev, func, prefetch) else {
                    continue;
                };
                let span = (subordinate as u16).saturating_sub(secondary as u16);
                if best.as_ref().map_or(true, |(best_span, _)| span < *best_span) {
                    best = Some((span, window));
                }
            }
        }
    }
    best.map(|(_, window)| window)
}

/// Check whether any PCI memory BAR base currently lies inside a candidate
/// range.  This is enough for a free upstream bridge window; devices already
/// assigned there by firmware keep their own BARs.
fn pci_range_has_mapped_bar(base: u64, size: u64) -> bool {
    let Some(end) = base.checked_add(size) else {
        return true;
    };
    for bus in 0..=255u16 {
        let bus = bus as u8;
        for dev in 0..32u8 {
            let id = pci_read32(bus, dev, 0, 0);
            if id == 0xFFFF_FFFF {
                continue;
            }
            let header = pci_read32(bus, dev, 0, 0x0C);
            let functions = if (header >> 16) & 0x80 != 0 { 8u8 } else { 1u8 };
            for func in 0..functions {
                if pci_read32(bus, dev, func, 0) == 0xFFFF_FFFF {
                    continue;
                }
                let header_type = (pci_read32(bus, dev, func, 0x0C) >> 16) & 0x7F;
                let bar_count = if header_type == 1 { 2u8 } else { 6u8 };
                let mut bar = 0u8;
                while bar < bar_count {
                    let offset = 0x10 + bar * 4;
                    let value = pci_read32(bus, dev, func, offset);
                    if value & 1 == 0 {
                        let kind = (value >> 1) & 0x3;
                        if kind == 0 {
                            let addr = (value & !0xF) as u64;
                            if addr != 0 && addr >= base && addr < end {
                                return true;
                            }
                        } else if kind == 2 && bar + 1 < bar_count {
                            let high =
                                pci_read32(bus, dev, func, offset + 4) as u64;
                            let addr = ((value & !0xF) as u64) | (high << 32);
                            if addr != 0 && addr >= base && addr < end {
                                return true;
                            }
                            bar += 1;
                        }
                    }
                    bar += 1;
                }
            }
        }
    }
    false
}

fn assign_nvme_bar(bus: u8, dev: u8, func: u8, is_64: bool, prefetch: bool) -> Option<u64> {
    let size = pci_nvme_bar_size(bus, dev, func, is_64).ok()?;
    let window = pci_parent_window(bus, prefetch)?;
    let end = window.limit.checked_add(1)?;
    let mask = size - 1;
    let base = end.checked_sub(size)? & !mask;
    if base < window.base || base.checked_add(size)? > end {
        return None;
    }
    if pci_range_has_mapped_bar(base, size) {
        return None;
    }
    let cmd = pci_read32(bus, dev, func, 0x04);
    pci_write32(bus, dev, func, 0x04, cmd & !0x2);
    pci_write32(bus, dev, func, 0x10, (base as u32) & !0xF);
    if is_64 {
        pci_write32(bus, dev, func, 0x14, (base >> 32) as u32);
    }
    pci_write32(bus, dev, func, 0x04, cmd);
    let low = pci_read32(bus, dev, func, 0x10);
    let mut readback = (low & !0xF) as u64;
    if is_64 {
        readback |= (pci_read32(bus, dev, func, 0x14) as u64) << 32;
    }
    if readback == base && base != 0 {
        Some(base)
    } else {
        None
    }
}

fn pci_nvme_mmio(bus: u8, dev: u8, func: u8) -> Result<u64, NvmeError> {
    let bar0 = pci_read32(bus, dev, func, 0x10);
    if bar0 & 1 != 0 {
        return Err(NvmeError::InvalidBar);
    }
    let is_64 = (bar0 & 0x6) == 0x4;
    let prefetch = bar0 & 0x8 != 0;
    let mut base = (bar0 & !0xF) as u64;
    if is_64 {
        let bar1 = pci_read32(bus, dev, func, 0x14);
        base |= (bar1 as u64) << 32;
    }
    if base == 0 {
        base = assign_nvme_bar(bus, dev, func, is_64, prefetch)
            .ok_or(NvmeError::InvalidBar)?;
    }
    let all_ones = if is_64 {
        0xFFFF_FFFF_FFFF_FFF0
    } else {
        0xFFFF_FFF0
    };
    if base == 0 || base == all_ones {
        return Err(NvmeError::InvalidBar);
    }
    // Enable memory space decoding and bus mastering for DMA, and mask legacy
    // PCI interrupts since this driver polls completion queues.
    let cmd = pci_read32(bus, dev, func, 0x04);
    pci_write32(bus, dev, func, 0x04, cmd | 0x6 | (1 << 10));
    Ok(base)
}

#[inline]
unsafe fn mmio_read32(mmio: u64, offset: u64) -> u32 {
    unsafe { core::ptr::read_volatile((mmio + offset) as *const u32) }
}

#[inline]
unsafe fn mmio_write32(mmio: u64, offset: u64, value: u32) {
    unsafe { core::ptr::write_volatile((mmio + offset) as *mut u32, value) }
}

#[inline]
unsafe fn mmio_read64(mmio: u64, offset: u64) -> u64 {
    let lo = unsafe { mmio_read32(mmio, offset) } as u64;
    let hi = unsafe { mmio_read32(mmio, offset + 4) } as u64;
    lo | (hi << 32)
}

#[inline]
unsafe fn mmio_write64(mmio: u64, offset: u64, value: u64) {
    unsafe {
        mmio_write32(mmio, offset, value as u32);
        mmio_write32(mmio, offset + 4, (value >> 32) as u32);
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvmeSqe {
    cdw0: u32,
    nsid: u32,
    rsvd2: u64,
    mptr: u64,
    prp1: u64,
    prp2: u64,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
    cdw14: u32,
    cdw15: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvmeCqe {
    result: u32,
    rsvd: u32,
    sq_head: u16,
    sq_id: u16,
    cid: u16,
    status: u16,
}

fn wait_ready(mmio: u64, ready: bool) -> bool {
    for _ in 0..RESET_TIMEOUT_LOOPS {
        let csts = unsafe { mmio_read32(mmio, REG_CSTS) };
        if csts == 0xFFFF_FFFF {
            return false;
        }
        if csts & 0x2 != 0 {
            return false;
        }
        if (csts & 0x1 != 0) == ready {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn doorbell(mmio: u64, stride: u32, qid: u16, completion: bool, value: u16) {
    let index = (qid as u64) * 2 + if completion { 1 } else { 0 };
    let offset = DOORBELL_BASE + index * stride as u64;
    unsafe {
        mmio_write32(mmio, offset, value as u32);
    }
    fence(Ordering::SeqCst);
}

#[allow(clippy::too_many_arguments)]
fn submit_on(
    mmio: u64,
    stride: u32,
    depth: u16,
    qid: u16,
    sq_addr: u64,
    cq_addr: u64,
    tail: &mut u16,
    head: &mut u16,
    phase: &mut bool,
    next_cid: &mut u16,
    mut sqe: NvmeSqe,
) -> Result<(), NvmeError> {
    let cid = *next_cid;
    *next_cid = next_cid.wrapping_add(1);
    sqe.cdw0 = (sqe.cdw0 & 0xFFFF) | ((cid as u32) << 16);

    let sq_ptr = (sq_addr + (*tail as u64) * 64) as *mut NvmeSqe;
    unsafe {
        core::ptr::write_volatile(sq_ptr, sqe);
    }
    fence(Ordering::SeqCst);
    let mut new_tail = *tail + 1;
    if new_tail >= depth {
        new_tail = 0;
    }
    *tail = new_tail;
    doorbell(mmio, stride, qid, false, new_tail);

    for _ in 0..COMMAND_TIMEOUT_LOOPS {
        let cq_ptr = (cq_addr + (*head as u64) * 16) as *const NvmeCqe;
        let status = unsafe { core::ptr::read_volatile(&(*cq_ptr).status) };
        if (status & 1 != 0) == *phase {
            let cqe = unsafe { core::ptr::read_volatile(cq_ptr) };
            fence(Ordering::SeqCst);
            let mut new_head = *head + 1;
            if new_head >= depth {
                new_head = 0;
                *phase = !*phase;
            }
            *head = new_head;
            doorbell(mmio, stride, qid, true, new_head);
            if cqe.cid != cid {
                return Err(NvmeError::Io);
            }
            if cqe.status & 0xFFFE != 0 {
                return Err(NvmeError::Io);
            }
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(NvmeError::Timeout)
}

impl Controller {
    fn submit_admin(&mut self, sqe: NvmeSqe) -> Result<(), NvmeError> {
        submit_on(
            self.mmio,
            self.stride,
            self.queue_depth,
            0,
            self.admin_sq,
            self.admin_cq,
            &mut self.admin_tail,
            &mut self.admin_head,
            &mut self.admin_phase,
            &mut self.next_cid,
            sqe,
        )
    }

    fn submit_io(&mut self, sqe: NvmeSqe) -> Result<(), NvmeError> {
        submit_on(
            self.mmio,
            self.stride,
            self.queue_depth,
            1,
            self.io_sq,
            self.io_cq,
            &mut self.io_tail,
            &mut self.io_head,
            &mut self.io_phase,
            &mut self.next_cid,
            sqe,
        )
    }

    fn identify(&mut self, nsid: u32, cns: u8) -> Result<(), NvmeError> {
        let sqe = NvmeSqe {
            cdw0: ADMIN_IDENTIFY as u32,
            nsid,
            prp1: self.identify_buf,
            cdw10: cns as u32,
            ..Default::default()
        };
        self.submit_admin(sqe).map_err(|e| {
            if e == NvmeError::Timeout {
                e
            } else {
                NvmeError::IdentifyFailed
            }
        })
    }

    fn read_ident_u8(&self, offset: usize) -> u8 {
        unsafe { core::ptr::read_volatile((self.identify_buf + offset as u64) as *const u8) }
    }

    fn read_ident_u32(&self, offset: usize) -> u32 {
        unsafe { core::ptr::read_volatile((self.identify_buf + offset as u64) as *const u32) }
    }

    fn read_ident_u64(&self, offset: usize) -> u64 {
        unsafe { core::ptr::read_volatile((self.identify_buf + offset as u64) as *const u64) }
    }

    fn identify_namespace_info(&mut self) -> Result<(), NvmeError> {
        self.identify(0, CNS_CONTROLLER)?;
        let mut model = String::new();
        for i in 0..40usize {
            let b = self.read_ident_u8(24 + i);
            if b == 0 {
                break;
            }
            if (0x20..0x7F).contains(&b) {
                model.push(b as char);
            }
        }
        let model = model.trim().to_string();
        self.model = if model.is_empty() {
            String::from("NVMe Controller")
        } else {
            model
        };

        self.identify(0, CNS_ACTIVE_NAMESPACES)?;
        let mut nsid = 0u32;
        for i in 0..1024usize {
            let id = self.read_ident_u32(i * 4);
            if id != 0 {
                nsid = id;
                break;
            }
        }
        if nsid == 0 {
            return Err(NvmeError::NoNamespace);
        }

        self.identify(nsid, CNS_NAMESPACE)?;
        let nsze = self.read_ident_u64(0);
        if nsze == 0 {
            return Err(NvmeError::NoNamespace);
        }
        let nlbaf = self.read_ident_u8(25) as usize;
        let flbas = self.read_ident_u8(26);
        let format_index = (flbas & 0x0F) as usize;
        if format_index > nlbaf {
            return Err(NvmeError::UnsupportedBlockSize);
        }
        let lbaf = self.read_ident_u32(128 + format_index * 4);
        // Metadata is not supported by this simple transport; reject formats
        // that require an extended data buffer or separate metadata pointer.
        if lbaf & 0xFFFF != 0 {
            return Err(NvmeError::Unsupported);
        }
        let lbads = (lbaf >> 16) & 0xFF;
        if !(9..=13).contains(&lbads) {
            return Err(NvmeError::UnsupportedBlockSize);
        }
        let block_size = 1u32 << lbads;
        self.namespace_id = nsid;
        self.block_size = block_size;
        self.capacity_blocks = nsze;
        Ok(())
    }

    fn create_io_queues(&mut self) -> Result<(), NvmeError> {
        let qm1 = (self.queue_depth - 1) as u32;
        let cq = NvmeSqe {
            cdw0: ADMIN_CREATE_IO_CQ as u32,
            prp1: self.io_cq,
            cdw10: 1 | (qm1 << 16),
            cdw11: 1, // physically contiguous completion queue
            ..Default::default()
        };
        self.submit_admin(cq)
            .map_err(|_| NvmeError::QueueSetupFailed)?;
        let sq = NvmeSqe {
            cdw0: ADMIN_CREATE_IO_SQ as u32,
            prp1: self.io_sq,
            cdw10: 1 | (qm1 << 16),
            cdw11: 1 | (1 << 16), // physically contiguous, CQID 1
            ..Default::default()
        };
        self.submit_admin(sq)
            .map_err(|_| NvmeError::QueueSetupFailed)?;
        Ok(())
    }

    fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), NvmeError> {
        let block_size = self.block_size as usize;
        if block_size == 0 || buf.len() % block_size != 0 {
            return Err(NvmeError::InvalidRequest);
        }
        if buf.is_empty() {
            return Ok(());
        }
        let blocks = (buf.len() / block_size) as u64;
        if lba
            .checked_add(blocks)
            .map_or(true, |end| end > self.capacity_blocks)
        {
            return Err(NvmeError::OutOfBounds);
        }
        let max_blocks = (NVME_MAX_XFER / block_size).max(1) as u64;
        let mut done = 0u64;
        let mut offset = 0usize;
        while done < blocks {
            let count = (blocks - done).min(max_blocks);
            let bytes = count as usize * block_size;
            let cmd_lba = lba + done;
            let sqe = NvmeSqe {
                cdw0: IO_READ as u32,
                nsid: self.namespace_id,
                prp1: self.data_buf,
                prp2: if bytes > PAGE_SIZE {
                    self.data_buf + PAGE_SIZE as u64
                } else {
                    0
                },
                cdw10: cmd_lba as u32,
                cdw11: (cmd_lba >> 32) as u32,
                cdw12: ((count as u32) - 1) & 0xFFFF,
                ..Default::default()
            };
            self.submit_io(sqe)?;
            fence(Ordering::SeqCst);
            unsafe {
                let src = self.data_buf as *const u8;
                let dst = buf.as_mut_ptr().add(offset);
                core::ptr::copy_nonoverlapping(src, dst, bytes);
            }
            done += count;
            offset += bytes;
        }
        Ok(())
    }

    fn write_blocks(&mut self, lba: u64, buf: &[u8]) -> Result<(), NvmeError> {
        let block_size = self.block_size as usize;
        if block_size == 0 || buf.len() % block_size != 0 {
            return Err(NvmeError::InvalidRequest);
        }
        if buf.is_empty() {
            return Ok(());
        }
        let blocks = (buf.len() / block_size) as u64;
        if lba
            .checked_add(blocks)
            .map_or(true, |end| end > self.capacity_blocks)
        {
            return Err(NvmeError::OutOfBounds);
        }
        let max_blocks = (NVME_MAX_XFER / block_size).max(1) as u64;
        let mut done = 0u64;
        let mut offset = 0usize;
        while done < blocks {
            let count = (blocks - done).min(max_blocks);
            let bytes = count as usize * block_size;
            let cmd_lba = lba + done;
            unsafe {
                let src = buf.as_ptr().add(offset);
                let dst = self.data_buf as *mut u8;
                core::ptr::copy_nonoverlapping(src, dst, bytes);
            }
            fence(Ordering::SeqCst);
            let sqe = NvmeSqe {
                cdw0: IO_WRITE as u32,
                nsid: self.namespace_id,
                prp1: self.data_buf,
                prp2: if bytes > PAGE_SIZE {
                    self.data_buf + PAGE_SIZE as u64
                } else {
                    0
                },
                cdw10: cmd_lba as u32,
                cdw11: (cmd_lba >> 32) as u32,
                cdw12: ((count as u32) - 1) & 0xFFFF,
                ..Default::default()
            };
            self.submit_io(sqe)?;
            done += count;
            offset += bytes;
        }
        Ok(())
    }

    fn flush_namespace(&mut self) -> Result<(), NvmeError> {
        let sqe = NvmeSqe {
            cdw0: IO_FLUSH as u32,
            nsid: self.namespace_id,
            ..Default::default()
        };
        self.submit_io(sqe)
    }
}

fn init_controller_mmio(
    mmio: u64,
    dma: DmaAlloc,
    pci: (u8, u8, u8),
) -> Result<Controller, NvmeError> {
    let cap = unsafe { mmio_read64(mmio, REG_CAP) };
    if cap == 0 || cap == u64::MAX {
        return Err(NvmeError::InvalidBar);
    }
    let max_queue_entries = (cap & 0xFFFF) as u32 + 1;
    let dstrd = ((cap >> 32) & 0xF) as u32;
    let mpsmin = ((cap >> 48) & 0xF) as u32;
    let css = (cap >> 37) & 0xFF;
    if mpsmin != 0 || css & 0x1 == 0 {
        return Err(NvmeError::Unsupported);
    }
    let stride = 4u32 << dstrd;
    let queue_depth = (QUEUE_DEPTH as u32).min(max_queue_entries) as u16;
    if queue_depth < 2 {
        return Err(NvmeError::QueueSetupFailed);
    }

    // Stop any firmware driver and wait for the controller to become ready
    // for a fresh admin queue.
    let cc = unsafe { mmio_read32(mmio, REG_CC) };
    unsafe { mmio_write32(mmio, REG_CC, cc & !1) };
    if !wait_ready(mmio, false) {
        return Err(NvmeError::ResetFailed);
    }

    let dma_addr = dma.addr();
    let admin_sq = dma_addr + ADMIN_SQ_OFF as u64;
    let admin_cq = dma_addr + ADMIN_CQ_OFF as u64;
    let io_sq = dma_addr + IO_SQ_OFF as u64;
    let io_cq = dma_addr + IO_CQ_OFF as u64;
    let identify_buf = dma_addr + IDENTIFY_OFF as u64;
    let data_buf = dma_addr + DATA_OFF as u64;

    let qm1 = (queue_depth - 1) as u32;
    unsafe {
        mmio_write64(mmio, REG_ASQ, admin_sq);
        mmio_write64(mmio, REG_ACQ, admin_cq);
        mmio_write32(mmio, REG_AQA, qm1 | (qm1 << 16));
        // Enable with 4KiB page size, NVM command set, 64-byte SQEs and
        // 16-byte CQEs.
        mmio_write32(mmio, REG_CC, 1 | (6 << 16) | (4 << 20));
    }
    if !wait_ready(mmio, true) {
        return Err(NvmeError::ResetFailed);
    }
    // Mask all interrupt vectors; completion queues are polled.
    unsafe {
        mmio_write32(mmio, REG_INTMS, 0xFFFF_FFFF);
    }

    let mut controller = Controller {
        model: String::new(),
        mmio,
        stride,
        queue_depth,
        pci,
        namespace_id: 0,
        block_size: 0,
        capacity_blocks: 0,
        admin_sq,
        admin_cq,
        io_sq,
        io_cq,
        identify_buf,
        data_buf,
        admin_tail: 0,
        admin_head: 0,
        admin_phase: true,
        io_tail: 0,
        io_head: 0,
        io_phase: true,
        next_cid: 1,
        _dma: dma,
    };
    if let Err(err) = controller
        .identify_namespace_info()
        .and_then(|_| controller.create_io_queues())
    {
        // Leave the controller disabled before its DMA buffers are released.
        let cc = unsafe { mmio_read32(mmio, REG_CC) };
        unsafe {
            mmio_write32(mmio, REG_CC, cc & !1);
        }
        let _ = wait_ready(mmio, false);
        return Err(err);
    }
    Ok(controller)
}

fn controller_info(index: usize, controller: &Controller) -> NvmeDeviceInfo {
    NvmeDeviceInfo {
        controller: Some(index),
        pci: controller.pci,
        namespace_id: controller.namespace_id,
        model: controller.model.clone(),
        block_size: controller.block_size,
        capacity_blocks: controller.capacity_blocks,
        usable: true,
        skip_reason: None,
    }
}

fn failed_info(bus: u8, dev: u8, func: u8, reason: NvmeError) -> NvmeDeviceInfo {
    NvmeDeviceInfo {
        controller: None,
        pci: (bus, dev, func),
        namespace_id: 0,
        model: alloc::format!("NVMe {:02x}:{:02x}.{}", bus, dev, func),
        block_size: 512,
        capacity_blocks: 0,
        usable: false,
        skip_reason: Some(reason.message().to_string()),
    }
}

/// Probe PCI for NVMe controllers and initialize one active namespace per
/// controller.  Controllers whose `(device, function)` matches `skip_pci`
/// (normally firmware-exposed NVMe devices) are left untouched.  Probe results
/// are incremental: controllers discovered by an earlier call are preserved
/// by index, while controllers added later (hotplug) are picked up by a
/// subsequent rescan.  No UEFI calls are made by this module, so probing also
/// works after `ExitBootServices()`.
pub fn probe(skip_pci: &[(u8, u8)]) -> Vec<NvmeDeviceInfo> {
    let mut st = STATE.lock();
    for &pci in skip_pci {
        if !st.excluded_pci.contains(&pci) {
            st.excluded_pci.push(pci);
        }
    }

    for bus in 0..=255u16 {
        let bus = bus as u8;
        for dev in 0..32u8 {
            let id = pci_read32(bus, dev, 0, 0);
            if id == 0xFFFF_FFFF {
                continue;
            }
            let header = pci_read32(bus, dev, 0, 0x0C);
            let functions = if (header >> 16) & 0x80 != 0 { 8u8 } else { 1u8 };
            for func in 0..functions {
                let id = pci_read32(bus, dev, func, 0);
                if id == 0xFFFF_FFFF {
                    continue;
                }
                let class = pci_read32(bus, dev, func, 0x08);
                let base_class = (class >> 24) & 0xFF;
                let subclass = (class >> 16) & 0xFF;
                let prog_if = (class >> 8) & 0xFF;
                if base_class != PCI_CLASS_STORAGE
                    || subclass != PCI_SUBCLASS_NVME
                    || prog_if != PCI_PROGIF_NVME
                {
                    continue;
                }
                if st
                    .excluded_pci
                    .iter()
                    .any(|&(d, f)| d == dev && f == func)
                {
                    continue;
                }
                if st.devices.iter().any(|d| d.pci == (bus, dev, func)) {
                    continue;
                }
                let mmio = match pci_nvme_mmio(bus, dev, func) {
                    Ok(mmio) => mmio,
                    Err(e) => {
                        crate::serial_println!(
                            "[nvme] native {:02x}:{:02x}.{} unavailable: {}",
                            bus,
                            dev,
                            func,
                            e.message()
                        );
                        st.devices.push(failed_info(bus, dev, func, e));
                        continue;
                    }
                };
                let dma = match DmaAlloc::allocate(DMA_PAGES) {
                    Ok(dma) => dma,
                    Err(e) => {
                        st.devices.push(failed_info(bus, dev, func, e));
                        continue;
                    }
                };
                match init_controller_mmio(mmio, dma, (bus, dev, func)) {
                    Ok(controller) => {
                        let index = st.controllers.len();
                        crate::serial_println!(
                            "[nvme] native {} ({:02x}:{:02x}.{}): nsid {} / {} B blocks / {} blocks",
                            controller.model,
                            bus,
                            dev,
                            func,
                            controller.namespace_id,
                            controller.block_size,
                            controller.capacity_blocks
                        );
                        st.devices.push(controller_info(index, &controller));
                        st.controllers.push(controller);
                    }
                    Err(e) => {
                        crate::serial_println!(
                            "[nvme] native {:02x}:{:02x}.{} init failed: {}",
                            bus,
                            dev,
                            func,
                            e.message()
                        );
                        st.devices.push(failed_info(bus, dev, func, e));
                    }
                }
            }
        }
    }

    st.devices.clone()
}

/// Read native blocks from an initialized controller namespace.
pub fn read(
    controller: usize,
    namespace_id: u32,
    lba: u64,
    buf: &mut [u8],
) -> Result<(), NvmeError> {
    let mut st = STATE.lock();
    let ctrl = st
        .controllers
        .get_mut(controller)
        .ok_or(NvmeError::NoController)?;
    if ctrl.namespace_id != namespace_id {
        return Err(NvmeError::NoController);
    }
    ctrl.read_blocks(lba, buf)
}

/// Write native blocks to an initialized controller namespace.
pub fn write(
    controller: usize,
    namespace_id: u32,
    lba: u64,
    buf: &[u8],
) -> Result<(), NvmeError> {
    let mut st = STATE.lock();
    let ctrl = st
        .controllers
        .get_mut(controller)
        .ok_or(NvmeError::NoController)?;
    if ctrl.namespace_id != namespace_id {
        return Err(NvmeError::NoController);
    }
    ctrl.write_blocks(lba, buf)
}

/// Flush the controller namespace write cache.
pub fn flush(controller: usize, namespace_id: u32) -> Result<(), NvmeError> {
    let mut st = STATE.lock();
    let ctrl = st
        .controllers
        .get_mut(controller)
        .ok_or(NvmeError::NoController)?;
    if ctrl.namespace_id != namespace_id {
        return Err(NvmeError::NoController);
    }
    ctrl.flush_namespace()
}
