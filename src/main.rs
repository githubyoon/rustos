//! RustOS v0.3 — a bare-metal x86_64 kernel booted via UEFI.
//!
//! Boot path:
//!   UEFI (OVMF) -> EFI/BOOT/BOOTX64.EFI (`#[entry] fn main`)
//!     -> init COM1 + static heap
//!     -> display init: Bochs VBE (QEMU stdvga), VMware SVGA (direct
//!        registers) or UEFI GOP (real hardware, Boot Services retained for
//!        runtime SetMode)
//!     -> exit boot services (VBE/SVGA) or snapshot the memory map and keep
//!        boot services alive (GOP)
//!     -> GDT/TSS/IDT, disable APIC, PIC/PIT/PS2/vmmouse IRQs
//!     -> own framebuffer GUI desktop (terminal window + dock) + shell.

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

mod allocator;
mod apps;
mod ata;
mod block;
mod canvas;
mod config;
mod cpu;
mod coreutils;
mod display;
mod fb;
mod gop;
mod gui;
mod input;
mod interrupts;
mod keyboard;
mod mouse;
mod nvme;
mod rsfs;
mod rtc;
mod serial;
mod shell;
mod svga;
mod vbe;
mod vmmouse;
mod users;

use core::sync::atomic::{AtomicUsize, Ordering};
use uefi::boot::{self, MemoryType};
use uefi::mem::memory_map::MemoryMap;
use uefi::prelude::*;
use x86_64::instructions::interrupts as cpu_int;

const MAX_MEM_ENTRIES: usize = 256;

#[derive(Clone, Copy)]
pub struct MemRegion {
    pub base: u64,
    pub pages: u64,
    pub ty: u32,
}

static mut MEM_MAP: [MemRegion; MAX_MEM_ENTRIES] = [MemRegion {
    base: 0,
    pages: 0,
    ty: 0,
}; MAX_MEM_ENTRIES];
static MEM_MAP_LEN: AtomicUsize = AtomicUsize::new(0);

/// Iterate over the UEFI memory map entries captured at boot.
pub fn memmap_for_each(mut f: impl FnMut(usize, MemRegion)) {
    let count = MEM_MAP_LEN.load(Ordering::Acquire).min(MAX_MEM_ENTRIES);
    for i in 0..count {
        let entry = unsafe { MEM_MAP[i] };
        f(i, entry);
    }
}

pub fn mem_type_name(ty: u32) -> &'static str {
    match MemoryType(ty) {
        MemoryType::RESERVED => "reserved",
        MemoryType::LOADER_CODE => "loader code",
        MemoryType::LOADER_DATA => "loader data",
        MemoryType::BOOT_SERVICES_CODE => "boot svcs code",
        MemoryType::BOOT_SERVICES_DATA => "boot svcs data",
        MemoryType::RUNTIME_SERVICES_CODE => "rt svcs code",
        MemoryType::RUNTIME_SERVICES_DATA => "rt svcs data",
        MemoryType::CONVENTIONAL => "conventional",
        MemoryType::UNUSABLE => "unusable",
        MemoryType::ACPI_RECLAIM => "ACPI reclaim",
        MemoryType::ACPI_NON_VOLATILE => "ACPI NVS",
        MemoryType::MMIO => "MMIO",
        MemoryType::MMIO_PORT_SPACE => "MMIO port",
        MemoryType::PAL_CODE => "PAL code",
        MemoryType::PERSISTENT_MEMORY => "persistent",
        MemoryType::UNACCEPTED => "unaccepted",
        _ => "other",
    }
}

static CONSOLE_CAPTURE: Mutex<Option<Vec<u8>>> = Mutex::new(None);

pub fn begin_console_capture() {
    *CONSOLE_CAPTURE.lock() = Some(Vec::new());
}

pub fn end_console_capture() -> Vec<u8> {
    CONSOLE_CAPTURE.lock().take().unwrap_or_default()
}

/// True while output is being captured for a pipeline stage.
pub fn console_capturing() -> bool {
    CONSOLE_CAPTURE.lock().is_some()
}

/// Format once and write the same text to both the framebuffer and COM1.
#[doc(hidden)]
pub fn kprint_args(args: core::fmt::Arguments) {
    if CONSOLE_CAPTURE.lock().is_some() {
        let mut rendered = String::new();
        use core::fmt::Write;
        let _ = rendered.write_fmt(args);
        if let Some(output) = CONSOLE_CAPTURE.lock().as_mut() {
            output.extend_from_slice(rendered.as_bytes());
            return;
        }
        return;
    }

    struct DualWriter;

    impl core::fmt::Write for DualWriter {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            fb::print_str(s);
            serial::print_str(s);
            Ok(())
        }
    }

    use core::fmt::Write;
    let _ = DualWriter.write_fmt(args);
}

/// Print to both the framebuffer console and COM1.
#[macro_export]
macro_rules! kprint {
    ($($arg:tt)*) => {{
        $crate::kprint_args(core::format_args!($($arg)*));
    }};
}

/// Print to both the framebuffer console and COM1, with a newline.
#[macro_export]
macro_rules! kprintln {
    () => ($crate::kprint!("\n"));
    ($($arg:tt)*) => ($crate::kprint!("{}\n", core::format_args!($($arg)*)));
}

fn halt_forever() -> ! {
    cpu_int::disable();
    loop {
        x86_64::instructions::hlt();
    }
}

#[entry]
fn main() -> Status {
    // 0. Early serial channel and our own heap before touching firmware.
    serial::init();
    allocator::init();
    serial_println!("[boot] RustOS v0.3 UEFI image starting...");

    // Capture the firmware's GDTR/IDTR/selectors before our kernel replaces
    // them, so Boot Services calls (UEFI GOP mode changes and UEFI Block I/O)
    // can temporarily restore the firmware CPU environment later.
    gop::capture_firmware_tables();

    // 1. Initialize the display backend and pick the initial mode.
    //    - Bochs VBE (QEMU stdvga): arbitrary WxH runtime modes; we can exit
    //      boot services normally unless UEFI Block I/O is in use.
    //    - UEFI GOP (real hardware): keep Boot Services alive so firmware
    //      SetMode remains callable after boot.
    let fb_params = match display::init() {
        Ok(m) => m,
        Err(e) => {
            serial_println!("[uefi] fatal: display init failed: {}", e);
            halt_forever();
        }
    };
    serial_println!(
        "[uefi] display {} {}x{} stride {} ({}) @ {:#010x}",
        display::backend_name(),
        fb_params.width,
        fb_params.height,
        fb_params.stride,
        if fb_params.is_rgb { "RGBX" } else { "BGRX" },
        fb_params.base
    );

    // 2. Discover storage read-only while Boot Services are still available,
    //    then pick the RSFS volume.  Firmware Block I/O (NVMe/AHCI/USB) needs
    //    Boot Services alive; legacy ATA PIO can run after exiting them.
    block::init();
    rsfs::probe_storage();
    let storage_needs_bs = block::requires_boot_services();
    // Probe USB HID boot keyboards/mice while Boot Services are available.
    // If any are present we keep Boot Services alive to poll them through
    // EFI_USB_IO_PROTOCOL synchronously after our own interrupts take over.
    let usb_input_devices = input::init();
    let input_needs_bs = usb_input_devices > 0;
    let keep_boot_services =
        display::keeps_boot_services() || storage_needs_bs || input_needs_bs;
    let mem_map = if keep_boot_services {
        // The firmware watchdog must not reset a long-running desktop.
        let _ = boot::set_watchdog_timer(0, 0, None);
        if display::keeps_boot_services() {
            serial_println!("[uefi] Boot Services kept alive for runtime UEFI GOP SetMode");
        }
        if storage_needs_bs {
            serial_println!(
                "[uefi] Boot Services kept alive for UEFI Block I/O storage"
            );
        }
        if input_needs_bs {
            serial_println!(
                "[uefi] Boot Services kept alive for USB HID input polling"
            );
        }
        match boot::memory_map(MemoryType::LOADER_DATA) {
            Ok(map) => map,
            Err(err) => {
                serial_println!("[uefi] fatal: memory map failed: {:?}", err);
                halt_forever();
            }
        }
    } else {
        serial_println!(
            "[uefi] {} backend: exiting boot services",
            display::backend_name()
        );
        // Do not retain or call UEFI Block I/O or USB input after this boundary.
        block::on_boot_services_exit();
        input::on_boot_services_exit();
        unsafe { boot::exit_boot_services(None) }
    };
    cpu_int::disable();

    // Snapshot the UEFI memory map into our static buffer.
    let mut stored = 0usize;
    let mut total_entries = 0u64;
    let mut usable: u64 = 0;
    let mut ram_total: u64 = 0;
    for desc in mem_map.entries() {
        total_entries += 1;
        if stored < MAX_MEM_ENTRIES {
            unsafe {
                MEM_MAP[stored] = MemRegion {
                    base: desc.phys_start,
                    pages: desc.page_count,
                    ty: desc.ty.0,
                };
            }
            stored += 1;
        }
        let bytes = desc.page_count.saturating_mul(4096);
        match desc.ty {
            MemoryType::CONVENTIONAL => {
                usable = usable.saturating_add(bytes);
                ram_total = ram_total.saturating_add(bytes);
            }
            MemoryType::BOOT_SERVICES_CODE
            | MemoryType::BOOT_SERVICES_DATA
            | MemoryType::LOADER_CODE
            | MemoryType::LOADER_DATA
            | MemoryType::RUNTIME_SERVICES_CODE
            | MemoryType::RUNTIME_SERVICES_DATA
            | MemoryType::ACPI_RECLAIM
            | MemoryType::ACPI_NON_VOLATILE => {
                ram_total = ram_total.saturating_add(bytes);
            }
            _ => {}
        }
    }
    drop(mem_map);
    MEM_MAP_LEN.store(stored, Ordering::Release);
    shell::TOTAL_RAM.store(ram_total, Ordering::Relaxed);
    shell::USABLE_RAM.store(usable, Ordering::Relaxed);
    shell::MAP_ENTRIES.store(total_entries, Ordering::Relaxed);

    // 3. Our console takes over the UEFI GOP linear framebuffer and the
    //    GUI reserves the terminal windows text viewport before any boot
    //    messages are printed.
    fb::init(
        fb_params.base,
        fb_params.width,
        fb_params.height,
        fb_params.stride,
        fb_params.is_rgb,
    );
    gui::init();
    kprintln!("  RustOS v0.3  -  bare-metal kernel in Rust (UEFI)");
    kprintln!("  ------------------------------------------------");
    kprintln!(
        "  framebuffer : {}x{} stride {} ({}) @ {:#010x} ({} KiB)",
        fb_params.width,
        fb_params.height,
        fb_params.stride,
        if fb_params.is_rgb { "RGBX" } else { "BGRX" },
        fb_params.base,
        (fb_params.stride * fb_params.height * 4) / 1024
    );
    let diag = display::diagnostics();
    if let Some((aw, ah, src)) = display::auto_mode() {
        kprintln!(
            "  display     : {} (auto: {}x{}, {})",
            display::backend_name(),
            aw,
            ah,
            src
        );
    } else {
        kprintln!(
            "  display     : {} runtime mode switching",
            display::backend_name()
        );
    }
    if let Some(gpu) = diag.gpu {
        kprintln!(
            "  gpu         : {} {:04x}:{:04x} (PCI {:02x}:{:02x}.{}, {} GOP handle{})",
            gpu.vendor_name(),
            gpu.vendor_id,
            gpu.device_id,
            gpu.bus,
            gpu.dev,
            gpu.func,
            diag.gop_handles,
            if diag.gop_handles == 1 { "" } else { "s" }
        );
    }
    kprintln!("  heap        : {} KiB", allocator::HEAP_SIZE / 1024);
    kprintln!();

    // 4. Own CPU state: GDT/TSS/IDT, PIC, PIT timer, PS/2 keyboard + mouse.
    interrupts::init();

    if keep_boot_services {
        let storage_label = if storage_needs_bs { "UEFI Block I/O" } else { "native storage" };
        if input_needs_bs {
            kprintln!(
                "  [ok] UEFI boot: {} + {} + USB HID input, Boot Services retained",
                display::backend_name(),
                storage_label
            );
        } else {
            kprintln!(
                "  [ok] UEFI boot: {} + {}, Boot Services retained",
                display::backend_name(),
                storage_label
            );
        }
    } else {
        kprintln!(
            "  [ok] UEFI boot: {} initialized, ExitBootServices complete",
            display::backend_name()
        );
    }
    kprintln!("  [ok] GDT/TSS/IDT loaded, PIC remapped to 0x20");
    kprintln!("  [ok] PIT timer running at {} Hz", interrupts::TIMER_HZ);
    if crate::vmmouse::enabled() {
        kprintln!("  [ok] PS/2 keyboard IRQ1 + vmmouse absolute pointer IRQ12 enabled");
    } else {
        kprintln!("  [ok] PS/2 keyboard IRQ1 + mouse IRQ12 enabled");
    }
    if input::active() {
        kprintln!(
            "  [ok] USB HID input: {} keyboard(s), {} mouse(s) via UEFI UsbIo polling",
            input::keyboard_count(),
            input::mouse_count()
        );
    }
    kprintln!(
        "  [ok] UEFI memory map: {} entries, {} MiB conventional",
        total_entries,
        usable / (1024 * 1024)
    );
    // 5. Mount the selected RustOS filesystem (existing RSFS partition only;
    //    blank partitions require an explicit root format command).
    rsfs::init();
    let fs_mounted = rsfs::is_mounted();
    let fs_writable = fs_mounted
        && block::selected_device()
            .map(|d| !d.read_only)
            .unwrap_or(false);
    if fs_mounted && fs_writable && !users::initialized() {
        gui::first_boot_setup();
        // The setup screen covers the desktop. Restore the normal desktop and
        // console viewport before the boot summary and shell prompt appear.
        gui::init();
    }
    users::activate_default();
    match rsfs::stats() {
        Ok(s) => kprintln!(
            "  [ok] RSFS mounted: {} KiB, {} file(s), {} KiB free",
            s.data_blocks / 2,
            s.files,
            s.free_blocks / 2
        ),
        Err(e) => kprintln!("  [warn] RSFS: {}", e.message()),
    }
    if !fs_mounted {
        kprintln!(
            "  [warn] RSFS is not mounted; run 'storage' to inspect devices and 'format' as root for a blank RSFS partition"
        );
    }
    if fs_mounted && !fs_writable && !users::initialized() {
        kprintln!(
            "  [warn] RSFS is read-only; first-boot account setup needs a writable volume"
        );
    }
    kprintln!();
    kprintln!("  type 'help' for commands");
    kprintln!();

    // 5. Interactive shell (never returns).
    shell::run();
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    x86_64::instructions::interrupts::disable();

    serial_println!();
    serial_println!("!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!");
    serial_println!("!!! KERNEL PANIC");
    serial_println!("!!! {}", info);
    serial_println!("!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!");
    serial_println!("System halted.");

    // try_print: avoid deadlocking if the panic happened while the
    // framebuffer console was locked.
    let _ = fb::try_print(format_args!("\n\n!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!\n"));
    let _ = fb::try_print(format_args!("!!! KERNEL PANIC\n!!! {}\n", info));
    let _ = fb::try_print(format_args!("!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!\nSystem halted.\n"));

    loop {
        x86_64::instructions::hlt();
    }
}
