//! Kernel block-device layer.
//!
//! Storage is exposed to RSFS and the shell as 512-byte sectors regardless of
//! the underlying device's logical block size.  Devices with larger logical
//! blocks (for example 4Kn / 4096-byte NVMe media) are accessed through a
//! read-modify-write adapter here, so the RSFS v1 on-disk layout stays
//! unchanged.
//!
//! Three backends are supported:
//!
//! * **UEFI Block I/O** — firmware-managed NVMe, SATA/AHCI, USB mass storage
//!   and similar devices.  Boot Services must stay alive for this backend.
//! * **ATA PIO** — the legacy QEMU/IDE primary-master driver in `ata.rs`, kept
//!   as a fallback that works after `ExitBootServices()`.
//! * **Native NVMe** — a polling PCIe NVMe fallback in `nvme.rs` for
//!   controllers the firmware does not expose as usable Block I/O; it also
//!   works after `ExitBootServices()`.
//!
//! This module also keeps a read-only diagnostic record for every detected
//! device, including skipped ones and the reason they were skipped.

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;

use uefi::boot::{
    self, AllocateType, MemoryType, OpenProtocolAttributes, OpenProtocolParams, SearchType,
};
use uefi::proto::device_path::{
    DevicePath, DeviceSubType, DeviceType, LoadedImageDevicePath,
};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::block::BlockIO;
use uefi::{Handle, Identify, Status};

use crate::ata;
use crate::nvme;

pub const SECTOR_SIZE: usize = 512;

/// Run a UEFI Boot Services call with the firmware CPU tables active, then
/// restore our kernel environment.  Some firmware storage paths disturb the
/// legacy PIC/PIT just like GOP SetMode, so once our interrupt controller is
/// initialized it is rearmed before returning to kernel code.
fn firmware_call<R>(f: impl FnOnce() -> R) -> R {
    let result = crate::gop::with_firmware_tables(f);
    if crate::interrupts::initialized() {
        crate::interrupts::rearm_irqs();
    }
    result
}
const UEFI_XFER_BYTES: usize = 64 * 1024;
const MAX_UEFI_IO_ALIGN: u32 = 1024 * 1024;

/// Boot Services are active until the boot path explicitly shuts down UEFI
/// Block I/O before `ExitBootServices()`.
static BOOT_SERVICES_ALIVE: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    AtaPio,
    UefiBlockIo,
    NativeNvme,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::AtaPio => "ATA PIO",
            Backend::UefiBlockIo => "UEFI BlockIo",
            Backend::NativeNvme => "Native NVMe",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BlockError {
    NoDevice,
    NoMedia,
    MediaChanged,
    Io,
    OutOfBounds,
    ReadOnly,
    UnsupportedBlockSize,
    InvalidRequest,
    Unsupported,
    BootServicesExited,
}

impl BlockError {
    pub fn message(self) -> &'static str {
        match self {
            BlockError::NoDevice => "no usable block device",
            BlockError::NoMedia => "no media present",
            BlockError::MediaChanged => "removable media changed; run 'storage rescan'",
            BlockError::Io => "block device I/O error",
            BlockError::OutOfBounds => "block read/write outside device capacity",
            BlockError::ReadOnly => "block device is read-only",
            BlockError::UnsupportedBlockSize => "unsupported logical block size",
            BlockError::InvalidRequest => "invalid block request",
            BlockError::Unsupported => "operation not supported by block device",
            BlockError::BootServicesExited => {
                "UEFI Block I/O unavailable after ExitBootServices"
            }
        }
    }
}

#[derive(Clone)]
pub struct Device {
    pub index: usize,
    pub backend: Backend,
    /// Human-readable bus/controller class (NVMe, SATA/AHCI, USB, ...).
    pub bus: String,
    pub model: String,
    /// Native logical block size in bytes.
    pub block_size: u32,
    /// Device capacity in native logical blocks.
    pub capacity_blocks: u64,
    pub read_only: bool,
    pub removable: bool,
    pub write_caching: bool,
    pub boot_device: bool,
    pub usable: bool,
    /// Why this device cannot be used (None when usable).
    pub skip_reason: Option<String>,
    /// Filesystem discovery note (RSFS partition/superblock state).
    pub note: String,
    handle: Option<usize>,
    media_id: u32,
    io_align: u32,
    /// Sticky flag set when firmware reports a media change or removal.  A
    /// rescan clears it by rebuilding the device snapshot.
    media_invalid: bool,
    /// True for a firmware Block I/O handle describing the legacy primary
    /// master ATA channel (the same disk `ata.rs` drives through 0x1F0).
    ata_primary_master: bool,
    /// Native NVMe controller index and namespace id when this is a native
    /// NVMe device.
    nvme_controller: Option<usize>,
    nvme_namespace: u32,
    /// PCI (device, function) for a firmware NVMe Block I/O handle, used to
    /// avoid resetting a controller the firmware is already managing.
    firmware_nvme_pci: Option<(u8, u8)>,
}

impl Device {
    pub fn capacity_bytes(&self) -> u64 {
        self.capacity_blocks.saturating_mul(self.block_size as u64)
    }

    /// Capacity in 512-byte kernel sectors.
    pub fn sectors512(&self) -> u64 {
        let ratio = (self.block_size / SECTOR_SIZE as u32) as u64;
        self.capacity_blocks.saturating_mul(ratio)
    }

    pub fn sectors512_per_block(&self) -> u64 {
        (self.block_size / SECTOR_SIZE as u32) as u64
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }
}

/// Remember that a removable device's media is no longer the media this
/// snapshot (and any mounted filesystem) was built from.  Firmware may only
/// report EFI_MEDIA_CHANGED once and may keep the same MediaId across some
/// tray changes, so the flag stays set until the next rescan.
fn mark_media_changed(dev: &Device) {
    let mut st = STATE.lock();
    if let Some(d) = st.devices.get_mut(dev.index) {
        if d.handle == dev.handle {
            d.media_invalid = true;
        }
    }
}

struct BlockState {
    devices: Vec<Device>,
    selected: Option<usize>,
}

static STATE: Mutex<BlockState> = Mutex::new(BlockState {
    devices: Vec::new(),
    selected: None,
});

fn map_status(status: Status) -> BlockError {
    if status == Status::NO_MEDIA {
        BlockError::NoMedia
    } else if status == Status::MEDIA_CHANGED {
        BlockError::MediaChanged
    } else if status == Status::WRITE_PROTECTED {
        BlockError::ReadOnly
    } else if status == Status::BAD_BUFFER_SIZE || status == Status::INVALID_PARAMETER {
        BlockError::InvalidRequest
    } else if status == Status::UNSUPPORTED {
        BlockError::Unsupported
    } else {
        BlockError::Io
    }
}

fn path_prefix_key(dp: &DevicePath) -> Vec<u8> {
    let mut out = Vec::new();
    for node in dp.node_iter() {
        if node.device_type() == DeviceType::MEDIA || node.device_type() == DeviceType::END {
            break;
        }
        out.push(node.device_type().0);
        out.push(node.sub_type().0);
        out.extend_from_slice(&node.length().to_le_bytes());
        out.extend_from_slice(node.data());
    }
    out
}

fn keys_match(a: &[u8], b: &[u8]) -> bool {
    let n = a.len().min(b.len());
    n > 0 && a[..n] == b[..n]
}

fn is_ata_primary_master(dp: &DevicePath) -> bool {
    for node in dp.node_iter() {
        if node.device_type() == DeviceType::MESSAGING
            && node.sub_type() == DeviceSubType::MESSAGING_ATAPI
        {
            // ATAPI device path payload: PrimarySecondary (0=primary),
            // MasterSlave (0=master), then u16 LUN.
            let data = node.data();
            return data.len() >= 2 && data[0] == 0 && data[1] == 0;
        }
    }
    false
}

/// Locate the PCI controller behind an NVMe namespace device path.  The UEFI
/// device path PCI node payload is `[function, device]`; device paths do not
/// carry the PCI bus number, so callers match on `(device, function)` and
/// conservatively skip a firmware-managed controller.
fn path_nvme_pci(dp: &DevicePath) -> Option<(u8, u8)> {
    let mut is_nvme = false;
    let mut pci = None;
    for node in dp.node_iter() {
        if node.device_type() == DeviceType::MESSAGING
            && (node.sub_type() == DeviceSubType::MESSAGING_NVME_NAMESPACE
                || node.sub_type() == DeviceSubType::MESSAGING_NVME_OF_NAMESPACE)
        {
            is_nvme = true;
        }
        if node.device_type() == DeviceType::HARDWARE
            && node.sub_type() == DeviceSubType::HARDWARE_PCI
        {
            let data = node.data();
            if data.len() >= 2 {
                pci = Some((data[1], data[0]));
            }
        }
    }
    if is_nvme { pci } else { None }
}

fn describe_bus(dp: Option<&DevicePath>) -> String {
    let Some(dp) = dp else {
        return String::from("UEFI BlockIo");
    };
    let mut bus: Option<&'static str> = None;
    for node in dp.node_iter() {
        if node.device_type() != DeviceType::MESSAGING {
            continue;
        }
        let st = node.sub_type();
        let candidate = if st == DeviceSubType::MESSAGING_NVME_NAMESPACE
            || st == DeviceSubType::MESSAGING_NVME_OF_NAMESPACE
        {
            Some("NVMe")
        } else if st == DeviceSubType::MESSAGING_SATA {
            Some("SATA/AHCI")
        } else if st == DeviceSubType::MESSAGING_USB
            || st == DeviceSubType::MESSAGING_USB_CLASS
            || st == DeviceSubType::MESSAGING_USB_WWID
        {
            Some("USB")
        } else if st == DeviceSubType::MESSAGING_ATAPI {
            Some("ATA/ATAPI")
        } else if st == DeviceSubType::MESSAGING_SCSI || st == DeviceSubType::MESSAGING_SCSI_SAS_EX {
            Some("SCSI")
        } else if st == DeviceSubType::MESSAGING_SD {
            Some("SD")
        } else if st == DeviceSubType::MESSAGING_UFS {
            Some("UFS")
        } else if st == DeviceSubType::MESSAGING_EMMC {
            Some("eMMC")
        } else {
            None
        };
        if let Some(bus_name) = candidate {
            // Keep the most specific transport (NVMe/SATA/USB) encountered.
            bus = Some(bus_name);
        }
    }
    if let Some(bus) = bus {
        return bus.to_string();
    }
    for node in dp.node_iter() {
        if node.device_type() == DeviceType::HARDWARE
            && node.sub_type() == DeviceSubType::HARDWARE_PCI
        {
            return String::from("PCI/BlockIo");
        }
    }
    String::from("UEFI BlockIo")
}

fn probe_boot_identity() -> (Option<Handle>, Vec<u8>) {
    firmware_call(|| {
        let image = boot::image_handle();
        let image_handle = unsafe {
            boot::open_protocol::<LoadedImage>(
                OpenProtocolParams {
                    handle: image,
                    agent: image,
                    controller: None,
                },
                OpenProtocolAttributes::GetProtocol,
            )
        }
        .ok()
        .and_then(|loaded| loaded.device());
        let path_key = unsafe {
            boot::open_protocol::<LoadedImageDevicePath>(
                OpenProtocolParams {
                    handle: image,
                    agent: image,
                    controller: None,
                },
                OpenProtocolAttributes::GetProtocol,
            )
        }
        .ok()
        .map(|dp| path_prefix_key(&dp))
        .unwrap_or_default();
        (image_handle, path_key)
    })
}

struct UefiCandidate {
    handle: Handle,
    media_id: u32,
    firmware_nvme_pci: Option<(u8, u8)>,
    block_size: u32,
    capacity_blocks: u64,
    read_only: bool,
    removable: bool,
    write_caching: bool,
    io_align: u32,
    logical_partition: bool,
    media_present: bool,
    bus: String,
    boot: bool,
    ata_primary_master: bool,
}

fn enumerate_uefi() -> Vec<Device> {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return Vec::new();
    }
    let (loaded_handle, loaded_key) = probe_boot_identity();
    let candidates = firmware_call(|| {
        let handles = match boot::locate_handle_buffer(SearchType::ByProtocol(
            &<BlockIO as Identify>::GUID,
        )) {
            Ok(h) => h,
            Err(_) => return Vec::new(),
        };
        let mut out = Vec::new();
        let agent = boot::image_handle();
        for &handle in handles.iter() {
            let params = OpenProtocolParams {
                handle,
                agent,
                controller: None,
            };
            let block = match unsafe {
                boot::open_protocol::<BlockIO>(params, OpenProtocolAttributes::GetProtocol)
            } {
                Ok(p) => p,
                Err(_) => continue,
            };
            let media = block.media();
            let media_id = media.media_id();
            let block_size = media.block_size();
            let capacity_blocks = media.last_block().checked_add(1).unwrap_or(0);
            let read_only = media.is_read_only();
            let removable = media.is_removable_media();
            let write_caching = media.is_write_caching();
            let logical_partition = media.is_logical_partition();
            let media_present = media.is_media_present();
            let io_align = media.io_align();
            let dp = unsafe {
                boot::open_protocol::<DevicePath>(
                    OpenProtocolParams {
                        handle,
                        agent,
                        controller: None,
                    },
                    OpenProtocolAttributes::GetProtocol,
                )
            }
            .ok();
            let dp_ref = dp.as_deref();
            let bus = describe_bus(dp_ref);
            let firmware_nvme_pci = dp_ref.and_then(path_nvme_pci);
            let path_match = dp_ref
                .map(|p| keys_match(&loaded_key, &path_prefix_key(p)))
                .unwrap_or(false);
            let boot = !logical_partition && (loaded_handle == Some(handle) || path_match);
            let ata_primary_master = dp_ref
                .map(is_ata_primary_master)
                .unwrap_or(false);
            out.push(UefiCandidate {
                handle,
                media_id,
                firmware_nvme_pci,
                block_size,
                capacity_blocks,
                read_only,
                removable,
                write_caching,
                io_align,
                logical_partition,
                media_present,
                bus,
                boot,
                ata_primary_master,
            });
        }
        out
    });

    let mut devices = Vec::new();
    for (i, c) in candidates.into_iter().enumerate() {
        let mut skip_reason: Option<String> = None;
        if c.logical_partition {
            skip_reason = Some(String::from(
                "logical partition handle (whole-disk GPT scan is used)",
            ));
        } else if !c.media_present {
            skip_reason = Some(String::from("no media present"));
        } else if c.block_size < SECTOR_SIZE as u32
            || !c.block_size.is_power_of_two()
            || c.block_size as usize % SECTOR_SIZE != 0
        {
            skip_reason = Some(alloc::format!(
                "unsupported logical block size {} bytes",
                c.block_size
            ));
        } else if c.capacity_blocks == 0 {
            skip_reason = Some(String::from("zero capacity"));
        } else if c.io_align > MAX_UEFI_IO_ALIGN
            || (c.io_align != 0 && !c.io_align.is_power_of_two())
        {
            skip_reason = Some(alloc::format!(
                "unsupported I/O alignment {} bytes",
                c.io_align
            ));
        }
        let usable = skip_reason.is_none();
        devices.push(Device {
            index: i,
            backend: Backend::UefiBlockIo,
            bus: c.bus,
            model: String::from("firmware Block I/O"),
            block_size: c.block_size,
            capacity_blocks: c.capacity_blocks,
            read_only: c.read_only,
            removable: c.removable,
            write_caching: c.write_caching,
            boot_device: c.boot,
            usable,
            skip_reason,
            note: String::new(),
            handle: Some(c.handle.as_ptr() as usize),
            media_id: c.media_id,
            io_align: c.io_align,
            media_invalid: false,
            ata_primary_master: c.ata_primary_master,
            nvme_controller: None,
            nvme_namespace: 0,
            firmware_nvme_pci: c.firmware_nvme_pci,
        });
    }
    devices
}

fn enumerate_ata(start_index: usize) -> Device {
    let d = ata::probe_primary_master();
    let mut skip_reason = None;
    let mut usable = false;
    let capacity = d.sectors();
    if !d.present {
        skip_reason = Some(String::from("no drive detected"));
    } else if d.is_atapi {
        skip_reason = Some(String::from("ATAPI device (not an ATA disk)"));
    } else if !d.lba {
        skip_reason = Some(String::from("LBA mode not supported"));
    } else if capacity == 0 {
        skip_reason = Some(String::from("zero capacity"));
    } else if capacity > 0x1000_0000 {
        skip_reason = Some(String::from("capacity exceeds LBA28 ATA PIO range"));
    } else {
        usable = true;
    }
    let model = d.model_str();
    let model = if model.is_empty() {
        String::from("unknown")
    } else {
        model.to_string()
    };
    Device {
        index: start_index,
        backend: Backend::AtaPio,
        bus: String::from("legacy IDE (primary master)"),
        model,
        block_size: SECTOR_SIZE as u32,
        capacity_blocks: capacity,
        read_only: false,
        removable: false,
        write_caching: true,
        boot_device: false,
        usable,
        skip_reason,
        note: String::new(),
        handle: None,
        media_id: 0,
        io_align: 1,
        media_invalid: false,
        ata_primary_master: false,
        nvme_controller: None,
        nvme_namespace: 0,
        firmware_nvme_pci: None,
    }
}

/// Enumerate firmware Block I/O devices, legacy ATA PIO, and native NVMe
/// controllers.  Firmware Block I/O is only queried while Boot Services are
/// active; ATA PIO and native NVMe also work after `ExitBootServices()`.
pub fn init() {
    let mut devices = enumerate_uefi();

    // Do not reset NVMe controllers the firmware already exposes as usable
    // Block I/O devices.  `force-native-nvme` is a test aid that disables the
    // firmware NVMe handles so the native fallback can be verified in QEMU.
    let force_native_nvme = cfg!(feature = "force-native-nvme");
    if force_native_nvme {
        for d in devices.iter_mut() {
            if d.backend == Backend::UefiBlockIo && d.usable && d.bus == "NVMe" {
                d.usable = false;
                d.skip_reason = Some(String::from(
                    "firmware NVMe skipped by force-native-nvme test feature",
                ));
            }
        }
    }
    let mut firmware_nvme_pci = Vec::new();
    let mut skip_native_nvme = false;
    if !force_native_nvme {
        for d in devices.iter() {
            if d.backend == Backend::UefiBlockIo && d.usable && d.bus == "NVMe" {
                if let Some(pci) = d.firmware_nvme_pci {
                    firmware_nvme_pci.push(pci);
                } else {
                    // Device path did not describe the PCI function; avoid
                    // touching any controller that firmware might own.
                    skip_native_nvme = true;
                }
            }
        }
    }

    let mut ata = enumerate_ata(devices.len());
    if ata.usable {
        // On QEMU and legacy IDE systems the firmware also exposes the
        // primary-master ATA disk as UEFI Block I/O.  Keep the native ATA PIO
        // backend for that disk so the legacy QEMU path can still release Boot
        // Services under Bochs VBE, and avoid listing the same disk twice as
        // two independent usable devices.
        if let Some(dup) = devices.iter_mut().find(|d| {
            d.backend == Backend::UefiBlockIo
                && d.usable
                && d.ata_primary_master
                && !d.removable
                && d.block_size == SECTOR_SIZE as u32
                && d.capacity_blocks == ata.capacity_blocks
        }) {
            if dup.boot_device {
                ata.boot_device = true;
            }
            dup.usable = false;
            dup.skip_reason = Some(String::from(
                "duplicate of legacy ATA PIO primary master (using ATA backend)",
            ));
        }
    }
    devices.push(ata);

    // Probe native NVMe last.  It needs no UEFI Block I/O protocol after this
    // point, so usable native devices do not force Boot Services to stay alive.
    if !skip_native_nvme {
        for info in nvme::probe(&firmware_nvme_pci) {
            let index = devices.len();
            let (bus, dev, func) = info.pci;
            let model = if info.usable {
                alloc::format!("{} (ns {})", info.model, info.namespace_id)
            } else {
                info.model.clone()
            };
            devices.push(Device {
                index,
                backend: Backend::NativeNvme,
                bus: alloc::format!("PCI NVMe {:02x}:{:02x}.{}", bus, dev, func),
                model,
                block_size: info.block_size,
                capacity_blocks: info.capacity_blocks,
                read_only: false,
                removable: false,
                write_caching: true,
                boot_device: false,
                usable: info.usable,
                skip_reason: info.skip_reason,
                note: String::new(),
                handle: None,
                media_id: 0,
                io_align: 1,
                media_invalid: false,
                ata_primary_master: false,
                nvme_controller: info.controller,
                nvme_namespace: info.namespace_id,
                firmware_nvme_pci: None,
            });
        }
    }

    let mut st = STATE.lock();
    st.devices = devices;
    st.selected = None;
}

/// Give firmware removable-media drivers a chance to notice a tray change
/// and update their `MediaId` before metadata is snapshotted again.
fn poke_uefi_media() {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return;
    }
    let devs = devices();
    firmware_call(|| {
        for dev in devs.iter() {
            if dev.backend != Backend::UefiBlockIo || !dev.usable {
                continue;
            }
            let Ok(mut proto) = uefi_open(dev) else { continue; };
            let (present, media_id, bs, capacity) = {
                let media = proto.media();
                (
                    media.is_media_present(),
                    media.media_id(),
                    media.block_size(),
                    media.last_block().checked_add(1).unwrap_or(0),
                )
            };
            if !present
                || capacity == 0
                || bs < SECTOR_SIZE as u32
                || !bs.is_power_of_two()
                || bs as usize % SECTOR_SIZE != 0
            {
                continue;
            }
            let Ok(mut dma) = DmaBuffer::allocate(bs as usize, dev.io_align) else {
                continue;
            };
            let _ = proto.read_blocks(media_id, 0, dma.as_mut_slice());
            unsafe { dma.free() };
        }
    });
}

/// Re-run discovery.  Callers must unmount any filesystem first.
pub fn rescan() {
    init();
    poke_uefi_media();
    init();
}

/// Note that the boot path is about to call `ExitBootServices()`.  UEFI Block
/// I/O operations will then fail cleanly instead of touching firmware code.
pub fn on_boot_services_exit() {
    BOOT_SERVICES_ALIVE.store(false, Ordering::Release);
}

pub fn boot_services_alive() -> bool {
    BOOT_SERVICES_ALIVE.load(Ordering::Acquire)
}

/// True when any usable firmware Block I/O device exists, so the boot path
/// must retain Boot Services.
pub fn requires_boot_services() -> bool {
    let st = STATE.lock();
    st.devices
        .iter()
        .any(|d| d.usable && d.backend == Backend::UefiBlockIo)
}

pub fn devices() -> Vec<Device> {
    STATE.lock().devices.clone()
}

pub fn device(index: usize) -> Option<Device> {
    STATE.lock().devices.get(index).cloned()
}

pub fn selected_index() -> Option<usize> {
    STATE.lock().selected
}

pub fn selected_device() -> Option<Device> {
    let st = STATE.lock();
    st.selected
        .and_then(|i| st.devices.get(i))
        .filter(|d| d.usable)
        .cloned()
}

pub fn select_index(index: usize) -> Result<(), BlockError> {
    let mut st = STATE.lock();
    match st.devices.get(index) {
        Some(d) if d.usable => {
            st.selected = Some(index);
            Ok(())
        }
        Some(_) => Err(BlockError::NoDevice),
        None => Err(BlockError::NoDevice),
    }
}

pub fn clear_selection() {
    STATE.lock().selected = None;
}

pub fn set_device_note(index: usize, note: String) {
    let mut st = STATE.lock();
    if let Some(d) = st.devices.get_mut(index) {
        d.note = note;
    }
}

fn check_dev_bounds(dev: &Device, lba: u64, len: usize) -> Result<(), BlockError> {
    if dev.block_size < SECTOR_SIZE as u32
        || !dev.block_size.is_power_of_two()
        || dev.block_size as usize % SECTOR_SIZE != 0
    {
        return Err(BlockError::UnsupportedBlockSize);
    }
    if len % SECTOR_SIZE != 0 {
        return Err(BlockError::InvalidRequest);
    }
    let count = (len / SECTOR_SIZE) as u64;
    let end = lba.checked_add(count).ok_or(BlockError::OutOfBounds)?;
    if end > dev.sectors512() {
        return Err(BlockError::OutOfBounds);
    }
    Ok(())
}

fn read_on(dev: &Device, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
    if dev.media_invalid {
        return Err(BlockError::MediaChanged);
    }
    check_dev_bounds(dev, lba, buf.len())?;
    if buf.is_empty() {
        return Ok(());
    }
    match dev.backend {
        Backend::AtaPio => {
            if lba > u32::MAX as u64 {
                return Err(BlockError::OutOfBounds);
            }
            if ata::read_sectors(lba as u32, buf) {
                Ok(())
            } else {
                Err(BlockError::Io)
            }
        }
        Backend::UefiBlockIo => uefi_read_512(dev, lba, buf),
        Backend::NativeNvme => native_read_512(dev, lba, buf),
    }
}

fn write_on(dev: &Device, lba: u64, buf: &[u8]) -> Result<(), BlockError> {
    if dev.media_invalid {
        return Err(BlockError::MediaChanged);
    }
    check_dev_bounds(dev, lba, buf.len())?;
    if dev.read_only {
        return Err(BlockError::ReadOnly);
    }
    if buf.is_empty() {
        return Ok(());
    }
    match dev.backend {
        Backend::AtaPio => {
            if lba > u32::MAX as u64 {
                return Err(BlockError::OutOfBounds);
            }
            if ata::write_sectors(lba as u32, buf) {
                Ok(())
            } else {
                Err(BlockError::Io)
            }
        }
        Backend::UefiBlockIo => uefi_write_512(dev, lba, buf),
        Backend::NativeNvme => native_write_512(dev, lba, buf),
    }
}

/// Read an exact multiple of 512 bytes from the selected device.
pub fn read_sectors(lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
    let dev = selected_device().ok_or(BlockError::NoDevice)?;
    read_on(&dev, lba, buf)
}

/// Write an exact multiple of 512 bytes to the selected device.
pub fn write_sectors(lba: u64, buf: &[u8]) -> Result<(), BlockError> {
    let dev = selected_device().ok_or(BlockError::NoDevice)?;
    write_on(&dev, lba, buf)
}

pub fn read_sector(lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), BlockError> {
    read_sectors(lba, &mut buf[..])
}

pub fn write_sector(lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), BlockError> {
    write_sectors(lba, &buf[..])
}

/// Read from a specific enumerated device (used for read-only GPT probing
/// before selecting the volume to mount).
pub fn read_sectors_at(index: usize, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
    let dev = device(index).ok_or(BlockError::NoDevice)?;
    if !dev.usable {
        return Err(BlockError::NoDevice);
    }
    read_on(&dev, lba, buf)
}

pub fn flush() -> Result<(), BlockError> {
    let dev = selected_device().ok_or(BlockError::NoDevice)?;
    if dev.media_invalid {
        return Err(BlockError::MediaChanged);
    }
    match dev.backend {
        Backend::AtaPio => {
            if ata::flush_cache() {
                Ok(())
            } else {
                Err(BlockError::Io)
            }
        }
        Backend::UefiBlockIo => uefi_flush(&dev),
        Backend::NativeNvme => native_flush(&dev),
    }
}

fn map_nvme_error(err: nvme::NvmeError) -> BlockError {
    match err {
        nvme::NvmeError::OutOfBounds => BlockError::OutOfBounds,
        nvme::NvmeError::InvalidRequest => BlockError::InvalidRequest,
        nvme::NvmeError::UnsupportedBlockSize => BlockError::UnsupportedBlockSize,
        nvme::NvmeError::Unsupported => BlockError::Unsupported,
        nvme::NvmeError::NoController => BlockError::NoDevice,
        nvme::NvmeError::InvalidBar => BlockError::Unsupported,
        _ => BlockError::Io,
    }
}

const NATIVE_XFER_BYTES: usize = 64 * 1024;

fn native_nvme_id(dev: &Device) -> Result<(usize, u32), BlockError> {
    let controller = dev.nvme_controller.ok_or(BlockError::NoDevice)?;
    Ok((controller, dev.nvme_namespace))
}

fn native_read_512(dev: &Device, lba512: u64, buf: &mut [u8]) -> Result<(), BlockError> {
    let (controller, namespace) = native_nvme_id(dev)?;
    if buf.is_empty() {
        return Ok(());
    }
    let bs = dev.block_size as usize;
    let byte_start = lba512
        .checked_mul(SECTOR_SIZE as u64)
        .ok_or(BlockError::OutOfBounds)?;
    let mut native = byte_start / bs as u64;
    let mut offset = (byte_start % bs as u64) as usize;
    let mut remaining = buf.len();
    let mut buf_off = 0usize;
    let max_blocks = (NATIVE_XFER_BYTES / bs).max(1);
    while remaining > 0 {
        let need_blocks = ((offset + remaining) + bs - 1) / bs;
        let blocks = need_blocks.min(max_blocks).max(1);
        let chunk_len = blocks * bs;
        let available = chunk_len - offset;
        let take = remaining.min(available);
        if take == 0 {
            return Err(BlockError::InvalidRequest);
        }
        if offset == 0 && take == chunk_len {
            nvme::read(
                controller,
                namespace,
                native,
                &mut buf[buf_off..buf_off + take],
            )
            .map_err(map_nvme_error)?;
        } else {
            let mut chunk = vec![0u8; chunk_len];
            nvme::read(controller, namespace, native, &mut chunk).map_err(map_nvme_error)?;
            buf[buf_off..buf_off + take].copy_from_slice(&chunk[offset..offset + take]);
        }
        remaining -= take;
        buf_off += take;
        native += blocks as u64;
        offset = 0;
    }
    Ok(())
}

fn native_write_512(dev: &Device, lba512: u64, buf: &[u8]) -> Result<(), BlockError> {
    let (controller, namespace) = native_nvme_id(dev)?;
    if buf.is_empty() {
        return Ok(());
    }
    let bs = dev.block_size as usize;
    let byte_start = lba512
        .checked_mul(SECTOR_SIZE as u64)
        .ok_or(BlockError::OutOfBounds)?;
    let mut native = byte_start / bs as u64;
    let mut offset = (byte_start % bs as u64) as usize;
    let mut remaining = buf.len();
    let mut buf_off = 0usize;
    let max_blocks = (NATIVE_XFER_BYTES / bs).max(1);
    while remaining > 0 {
        let need_blocks = ((offset + remaining) + bs - 1) / bs;
        let blocks = need_blocks.min(max_blocks).max(1);
        let chunk_len = blocks * bs;
        let available = chunk_len - offset;
        let take = remaining.min(available);
        if take == 0 {
            return Err(BlockError::InvalidRequest);
        }
        if offset == 0 && take == chunk_len {
            nvme::write(
                controller,
                namespace,
                native,
                &buf[buf_off..buf_off + take],
            )
            .map_err(map_nvme_error)?;
        } else {
            let mut chunk = vec![0u8; chunk_len];
            nvme::read(controller, namespace, native, &mut chunk).map_err(map_nvme_error)?;
            chunk[offset..offset + take].copy_from_slice(&buf[buf_off..buf_off + take]);
            nvme::write(controller, namespace, native, &chunk).map_err(map_nvme_error)?;
        }
        remaining -= take;
        buf_off += take;
        native += blocks as u64;
        offset = 0;
    }
    Ok(())
}

fn native_flush(dev: &Device) -> Result<(), BlockError> {
    let (controller, namespace) = native_nvme_id(dev)?;
    nvme::flush(controller, namespace).map_err(map_nvme_error)
}

fn uefi_open(dev: &Device) -> Result<boot::ScopedProtocol<BlockIO>, BlockError> {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return Err(BlockError::BootServicesExited);
    }
    let raw = dev.handle.ok_or(BlockError::NoDevice)?;
    let handle = unsafe {
        Handle::from_ptr(raw as *mut core::ffi::c_void)
    }
    .ok_or(BlockError::NoDevice)?;
    let params = OpenProtocolParams {
        handle,
        agent: boot::image_handle(),
        controller: None,
    };
    unsafe { boot::open_protocol::<BlockIO>(params, OpenProtocolAttributes::GetProtocol) }
        .map_err(|e| map_status(e.status()))
}

fn uefi_read_512(
    dev: &Device,
    lba512: u64,
    buf: &mut [u8],
) -> Result<(), BlockError> {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return Err(BlockError::BootServicesExited);
    }
    if buf.is_empty() {
        return Ok(());
    }
    let bs = dev.block_size as usize;
    let byte_start = lba512
        .checked_mul(SECTOR_SIZE as u64)
        .ok_or(BlockError::OutOfBounds)?;
    let mut native = byte_start / bs as u64;
    let mut offset = (byte_start % bs as u64) as usize;
    let mut remaining = buf.len();
    let mut buf_off = 0usize;
    let max_blocks = (UEFI_XFER_BYTES / bs).max(1) as u64;
    while remaining > 0 {
        let need_blocks = ((offset + remaining) + bs - 1) / bs;
        let blocks = (need_blocks as u64).min(max_blocks).max(1) as usize;
        let chunk_len = blocks * bs;
        let available = chunk_len - offset;
        let take = remaining.min(available);
        if take == 0 {
            return Err(BlockError::InvalidRequest);
        }
        let mut chunk = vec![0u8; chunk_len];
        uefi_raw_read(dev, native, &mut chunk)?;
        buf[buf_off..buf_off + take].copy_from_slice(&chunk[offset..offset + take]);
        remaining -= take;
        buf_off += take;
        native += blocks as u64;
        offset = 0;
    }
    Ok(())
}

fn uefi_write_512(
    dev: &Device,
    lba512: u64,
    buf: &[u8],
) -> Result<(), BlockError> {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return Err(BlockError::BootServicesExited);
    }
    if buf.is_empty() {
        return Ok(());
    }
    let bs = dev.block_size as usize;
    let byte_start = lba512
        .checked_mul(SECTOR_SIZE as u64)
        .ok_or(BlockError::OutOfBounds)?;
    let mut native = byte_start / bs as u64;
    let mut offset = (byte_start % bs as u64) as usize;
    let mut remaining = buf.len();
    let mut buf_off = 0usize;
    let max_blocks = (UEFI_XFER_BYTES / bs).max(1) as u64;
    while remaining > 0 {
        let need_blocks = ((offset + remaining) + bs - 1) / bs;
        let blocks = (need_blocks as u64).min(max_blocks).max(1) as usize;
        let chunk_len = blocks * bs;
        let available = chunk_len - offset;
        let take = remaining.min(available);
        if take == 0 {
            return Err(BlockError::InvalidRequest);
        }
        let mut chunk = vec![0u8; chunk_len];
        let full_aligned = offset == 0 && take == chunk_len;
        if !full_aligned {
            uefi_raw_read(dev, native, &mut chunk)?;
        }
        chunk[offset..offset + take].copy_from_slice(&buf[buf_off..buf_off + take]);
        uefi_raw_write(dev, native, &chunk)?;
        remaining -= take;
        buf_off += take;
        native += blocks as u64;
        offset = 0;
    }
    Ok(())
}

struct DmaBuffer {
    base: NonNull<u8>,
    pages: usize,
    ptr: *mut u8,
    len: usize,
}

impl DmaBuffer {
    fn allocate(len: usize, io_align: u32) -> Result<Self, BlockError> {
        let requested = io_align.max(4096) as usize;
        let align = requested.next_power_of_two();
        if align > MAX_UEFI_IO_ALIGN as usize {
            return Err(BlockError::InvalidRequest);
        }
        let total = len
            .checked_add(align - 1)
            .ok_or(BlockError::OutOfBounds)?;
        let pages = (total + 4095) / 4096;
        let base = boot::allocate_pages(AllocateType::AnyPages, MemoryType::LOADER_DATA, pages)
            .map_err(|e| map_status(e.status()))?;
        let addr = base.as_ptr() as usize;
        let aligned = (addr + align - 1) & !(align - 1);
        Ok(DmaBuffer {
            base,
            pages,
            ptr: aligned as *mut u8,
            len,
        })
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }

    unsafe fn free(self) {
        let _ = boot::free_pages(self.base, self.pages);
    }
}

fn uefi_raw_read(dev: &Device, lba: u64, data: &mut [u8]) -> Result<(), BlockError> {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return Err(BlockError::BootServicesExited);
    }
    if data.is_empty() || data.len() % dev.block_size as usize != 0 {
        return Err(BlockError::InvalidRequest);
    }
    if lba
        .checked_add((data.len() / dev.block_size as usize) as u64)
        .map(|end| end > dev.capacity_blocks)
        .unwrap_or(true)
    {
        return Err(BlockError::OutOfBounds);
    }
    firmware_call(|| {
        let mut dma = DmaBuffer::allocate(data.len(), dev.io_align)?;
        let result = (|| {
            let mut proto = uefi_open(dev)?;
            let media = proto.media();
            if !media.is_media_present() {
                if dev.removable {
                    mark_media_changed(dev);
                }
                return Err(BlockError::NoMedia);
            }
            let (now_id, now_bs) = (media.media_id(), media.block_size());
            if now_id != dev.media_id || now_bs != dev.block_size {
                mark_media_changed(dev);
                return Err(BlockError::MediaChanged);
            }
            if let Err(e) = proto.read_blocks(dev.media_id, lba, dma.as_mut_slice()) {
                let mapped = map_status(e.status());
                if mapped == BlockError::MediaChanged {
                    mark_media_changed(dev);
                }
                return Err(mapped);
            }
            data.copy_from_slice(dma.as_slice());
            Ok(())
        })();
        unsafe { dma.free() };
        result
    })
}

fn uefi_raw_write(dev: &Device, lba: u64, data: &[u8]) -> Result<(), BlockError> {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return Err(BlockError::BootServicesExited);
    }
    if data.is_empty() || data.len() % dev.block_size as usize != 0 {
        return Err(BlockError::InvalidRequest);
    }
    if dev.read_only {
        return Err(BlockError::ReadOnly);
    }
    if lba
        .checked_add((data.len() / dev.block_size as usize) as u64)
        .map(|end| end > dev.capacity_blocks)
        .unwrap_or(true)
    {
        return Err(BlockError::OutOfBounds);
    }
    firmware_call(|| {
        let mut dma = DmaBuffer::allocate(data.len(), dev.io_align)?;
        dma.as_mut_slice().copy_from_slice(data);
        let result = (|| {
            let mut proto = uefi_open(dev)?;
            let media = proto.media();
            if !media.is_media_present() {
                if dev.removable {
                    mark_media_changed(dev);
                }
                return Err(BlockError::NoMedia);
            }
            let (now_id, now_bs, ro) = (media.media_id(), media.block_size(), media.is_read_only());
            if now_id != dev.media_id || now_bs != dev.block_size {
                mark_media_changed(dev);
                return Err(BlockError::MediaChanged);
            }
            if ro || dev.read_only {
                return Err(BlockError::ReadOnly);
            }
            if let Err(e) = proto.write_blocks(dev.media_id, lba, dma.as_slice()) {
                let mapped = map_status(e.status());
                if mapped == BlockError::MediaChanged {
                    mark_media_changed(dev);
                }
                return Err(mapped);
            }
            Ok(())
        })();
        unsafe { dma.free() };
        result
    })
}

fn uefi_flush(dev: &Device) -> Result<(), BlockError> {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return Err(BlockError::BootServicesExited);
    }
    if dev.read_only {
        return Ok(());
    }
    firmware_call(|| {
        let mut proto = uefi_open(dev)?;
        let media = proto.media();
        if !media.is_media_present() {
            if dev.removable {
                mark_media_changed(dev);
            }
            return Err(BlockError::NoMedia);
        }
        let (now_id, now_bs, write_caching) =
            (media.media_id(), media.block_size(), media.is_write_caching());
        if now_id != dev.media_id || now_bs != dev.block_size {
            mark_media_changed(dev);
            return Err(BlockError::MediaChanged);
        }
        match proto.flush_blocks() {
            Ok(()) => Ok(()),
            Err(e) if e.status() == Status::UNSUPPORTED && !write_caching => Ok(()),
            Err(e) => {
                let mapped = map_status(e.status());
                if mapped == BlockError::MediaChanged {
                    mark_media_changed(dev);
                }
                Err(mapped)
            }
        }
    })
}

/// Print the diagnostic report used by the `disk` and `storage` commands.
pub fn print_report() {
    use crate::{kprintln, kprint};
    let st = STATE.lock();
    let selected = st.selected;
    kprintln!(
        "Storage devices ({} listed, boot services: {}):",
        st.devices.len(),
        if boot_services_alive() {
            "active"
        } else {
            "exited"
        }
    );
    if st.devices.is_empty() {
        kprintln!("  (no block devices discovered)");
        return;
    }
    for d in st.devices.iter() {
        let model = if d.model.is_empty() { "unknown" } else { d.model.as_str() };
        kprintln!(
            "  [{}] {} / {} / {} - {} MiB ({} x {} B blocks), {}{}{}",
            d.index,
            d.backend.name(),
            d.bus,
            model,
            d.capacity_bytes() / (1024 * 1024),
            d.capacity_blocks,
            d.block_size,
            if d.read_only { "read-only" } else { "read-write" },
            if d.removable { ", removable" } else { "" },
            if d.write_caching { ", write cache" } else { ", no write cache" }
        );
        kprint!(
            "      role: {}",
            if d.boot_device { "boot device" } else { "data/other device" }
        );
        if selected == Some(d.index) {
            kprint!(", selected");
        }
        if !d.usable {
            kprintln!(
                ", skipped: {}",
                d.skip_reason.as_deref().unwrap_or("unusable")
            );
        } else {
            kprintln!(", usable");
        }
        if !d.note.is_empty() {
            kprintln!("      RSFS: {}", d.note);
        }
    }
}
