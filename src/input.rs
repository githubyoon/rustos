//! USB HID keyboard/mouse input through firmware `EFI_USB_IO_PROTOCOL`.
//!
//! Firmware HID drivers normally submit asynchronous interrupt transfers and
//! complete them from their own UEFI timer events.  Once the kernel replaces
//! the firmware timer/APIC environment those callbacks no longer run, so
//! simply polling `SimpleTextInput`/`SimplePointer` is unreliable on real
//! hardware.
//!
//! When Boot Services remain available (the UEFI GOP path, UEFI Block I/O, or
//! because a USB HID interface is present), this module locates boot-protocol
//! HID interfaces, cancels the firmware's pending asynchronous interrupt
//! transfer and polls each interrupt-IN endpoint with the synchronous
//! `UsbSyncInterruptTransfer` service.  The synchronous path is implemented
//! by the firmware with a tight poll/`Stall` loop and does not depend on UEFI
//! timer events.  All firmware calls go through the firmware CPU-table
//! wrapper and IRQs are rearmed afterwards.
//!
//! Only HID boot-protocol keyboards (class 3/subclass 1/protocol 1) and mice
//! (class 3/subclass 1/protocol 2) are supported.  Every call is disabled at
//! the `ExitBootServices()` boundary.

use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use spin::Mutex;
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams, SearchType};
use uefi::proto::usb::io::{ControlTransfer, UsbIo};
use uefi::{Handle, Identify, Status};

const MAX_DEVICES: usize = 4;
const MAX_PACKET: usize = 16;
/// Upper bound on one synchronous interrupt poll. This keeps a firmware call
/// bounded while allowing a full-speed HID endpoint (typically bInterval
/// 8-10 ms) time to deliver a report. IRQs are disabled around the call, so a
/// timeout can still defer one PIT tick; `firmware_call` rearms the timer as
/// soon as the call returns.
const MAX_POLL_TIMEOUT_MS: usize = 10;

/// Successful keyboard report transfers (diagnostics).
pub static USB_KB_REPORTS: AtomicU64 = AtomicU64::new(0);
/// Distinct key presses reported by USB boot keyboards.
pub static USB_KB_KEYS: AtomicU64 = AtomicU64::new(0);
/// Successful mouse report transfers (diagnostics).
pub static USB_MOUSE_REPORTS: AtomicU64 = AtomicU64::new(0);
/// Reports that carried non-zero mouse motion.
pub static USB_MOUSE_MOVES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Keyboard,
    Mouse,
}

#[derive(Clone, Copy)]
struct Device {
    handle: usize,
    endpoint: u8,
    kind: Kind,
    max_packet: u8,
    timeout_ms: usize,
}

struct State {
    devices: [Option<Device>; MAX_DEVICES],
    keyboard_count: usize,
    mouse_count: usize,
}

static STATE: Mutex<State> = Mutex::new(State {
    devices: [None; MAX_DEVICES],
    keyboard_count: 0,
    mouse_count: 0,
});

/// Boot Services are still callable for USB I/O.
static BOOT_SERVICES_ALIVE: AtomicBool = AtomicBool::new(true);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Round-robin cursor: one endpoint is polled per call so a single GUI frame
/// never blocks on every device in sequence.
static NEXT_DEVICE: AtomicUsize = AtomicUsize::new(0);

/// Convert an endpoint bInterval into a conservative poll timeout.  Full-speed
/// HID values are milliseconds; high-speed/super-speed values encode
/// 2^(b-1) microframes, so cover both interpretations (capped at 10 ms).
fn timeout_for_interval(interval: u8) -> usize {
    let raw = interval.max(1) as usize;
    let hs_ms = if interval >= 4 {
        1usize << (interval.min(16) - 4)
    } else {
        0
    };
    raw.max(hs_ms).min(MAX_POLL_TIMEOUT_MS)
}

/// Run a firmware Boot Services call with the firmware CPU tables restored,
/// then rearm our PIC/PIT if the kernel interrupt environment is active.
fn firmware_call<R>(f: impl FnOnce() -> R) -> R {
    let result = crate::gop::with_firmware_tables(f);
    if crate::interrupts::initialized() {
        crate::interrupts::rearm_irqs();
    }
    result
}

/// Layout-compatible prefix of `EFI_USB_IO_PROTOCOL` (uefi's `UsbIo` is a
/// transparent wrapper around this exact struct).  We only need the async
/// interrupt cancellation entry point to stop the firmware HID driver from
/// keeping a request queued on the same endpoint we poll synchronously.
#[repr(C)]
struct UsbIoPrefix {
    control_transfer: usize,
    bulk_transfer: usize,
    async_interrupt_transfer: unsafe extern "efiapi" fn(
        this: *mut UsbIoPrefix,
        device_endpoint: u8,
        is_new_transfer: u8,
        polling_interval: usize,
        data_length: usize,
        interrupt_callback: *const c_void,
        context: *const c_void,
    ) -> Status,
}

fn cancel_firmware_async(usb: &mut UsbIo, endpoint: u8) {
    // SAFETY: `UsbIo` is #[repr(transparent)] over the firmware protocol
    // table and the prefix above matches its first three members.
    let raw = (usb as *mut UsbIo).cast::<UsbIoPrefix>();
    let status = unsafe {
        ((*raw).async_interrupt_transfer)(
            raw,
            endpoint,
            0,
            0,
            0,
            core::ptr::null(),
            core::ptr::null(),
        )
    };
    // EFI_NOT_FOUND simply means no firmware async transfer was queued.
    if status != Status::SUCCESS {
        crate::serial_println!("[input] USB async cancel status: {}", status);
    }
}

/// Enumerate USB HID boot keyboards/mice while Boot Services are active.
/// Returns the number of usable interfaces found.
pub fn init() -> usize {
    if !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return 0;
    }

    let found = firmware_call(|| {
        let mut found: Vec<Device> = Vec::new();
        let handles = match boot::locate_handle_buffer(SearchType::ByProtocol(
            &<UsbIo as Identify>::GUID,
        )) {
            Ok(h) => h,
            Err(_) => return found,
        };
        let agent = boot::image_handle();
        for &handle in handles.iter() {
            if found.len() >= MAX_DEVICES {
                break;
            }
            let params = OpenProtocolParams {
                handle,
                agent,
                controller: None,
            };
            let mut usb = match unsafe {
                boot::open_protocol::<UsbIo>(params, OpenProtocolAttributes::GetProtocol)
            } {
                Ok(p) => p,
                Err(_) => continue,
            };
            let ifd = match usb.interface_descriptor() {
                Ok(d) => d,
                Err(_) => continue,
            };
            let class = ifd.interface_class;
            let subclass = ifd.interface_subclass;
            let protocol = ifd.interface_protocol;
            let interface_number = ifd.interface_number;
            let num_endpoints = ifd.num_endpoints;
            if class != 3 || subclass != 1 {
                continue;
            }
            let kind = match protocol {
                1 => Kind::Keyboard,
                2 => Kind::Mouse,
                _ => continue,
            };

            let mut endpoint = 0u8;
            let mut max_packet = 0u8;
            let mut timeout_ms = MAX_POLL_TIMEOUT_MS;
            let mut have_endpoint = false;
            for idx in 0..num_endpoints {
                let epd = match usb.endpoint_descriptor(idx) {
                    Ok(d) => d,
                    Err(_) => continue,
                };
                let attrs = epd.attributes;
                let addr = epd.endpoint_address;
                if attrs & 0x03 == 0x03 && addr & 0x80 != 0 {
                    endpoint = addr;
                    // USB 2.0 reserves the upper bits for high-bandwidth
                    // transaction count; only the low 11 bits are payload.
                    let packet = (epd.max_packet_size & 0x07ff) as usize;
                    let minimum = match kind {
                        Kind::Keyboard => 8,
                        Kind::Mouse => 3,
                    };
                    if packet < minimum {
                        continue;
                    }
                    max_packet = packet.min(MAX_PACKET) as u8;
                    timeout_ms = timeout_for_interval(epd.interval);
                    have_endpoint = true;
                    break;
                }
            }
            if !have_endpoint {
                continue;
            }

            let (vendor, product) = match usb.device_descriptor() {
                Ok(d) => (d.id_vendor, d.id_product),
                Err(_) => (0, 0),
            };

            // Stop the firmware HID driver's pending async interrupt request
            // on this endpoint before issuing our own synchronous transfers.
            cancel_firmware_async(&mut usb, endpoint);

            // Select the HID boot protocol and infinite idle period.  Some
            // firmware HID drivers already do this; repeating it is harmless
            // and also covers devices that the firmware left in report mode.
            let _ = usb.control_transfer(
                0x21,
                0x0B, // HID SET_PROTOCOL
                0,    // boot protocol
                interface_number as u16,
                ControlTransfer::None,
                100,
            );
            let _ = usb.control_transfer(
                0x21,
                0x0A, // HID SET_IDLE
                0,    // infinite
                interface_number as u16,
                ControlTransfer::None,
                100,
            );

            crate::serial_println!(
                "[input] USB HID {} {:04x}:{:04x} if#{} ep={:#04x} maxpkt={} poll={}ms",
                match kind {
                    Kind::Keyboard => "keyboard",
                    Kind::Mouse => "mouse",
                },
                vendor,
                product,
                interface_number,
                endpoint,
                max_packet,
                timeout_ms
            );
            found.push(Device {
                handle: handle.as_ptr() as usize,
                endpoint,
                kind,
                max_packet,
                timeout_ms,
            });
        }
        found
    });

    let mut keyboards = 0usize;
    let mut mice = 0usize;
    let mut state = STATE.lock();
    state.devices = [None; MAX_DEVICES];
    state.keyboard_count = 0;
    state.mouse_count = 0;
    for (i, dev) in found.into_iter().enumerate().take(MAX_DEVICES) {
        state.devices[i] = Some(dev);
        match dev.kind {
            Kind::Keyboard => {
                state.keyboard_count += 1;
                keyboards += 1;
            }
            Kind::Mouse => {
                state.mouse_count += 1;
                mice += 1;
            }
        }
    }
    NEXT_DEVICE.store(0, Ordering::Release);
    ACTIVE.store(keyboards + mice > 0, Ordering::Release);
    crate::serial_println!(
        "[input] USB HID probe: {} keyboard(s), {} mouse(s)",
        keyboards,
        mice
    );
    keyboards + mice
}

/// Disable all USB input before `ExitBootServices()`.
pub fn on_boot_services_exit() {
    BOOT_SERVICES_ALIVE.store(false, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    let mut state = STATE.lock();
    state.devices = [None; MAX_DEVICES];
    state.keyboard_count = 0;
    state.mouse_count = 0;
}

pub fn keyboard_count() -> usize {
    STATE.lock().keyboard_count
}

pub fn mouse_count() -> usize {
    STATE.lock().mouse_count
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

#[derive(Clone, Copy)]
struct Sample {
    kind: Kind,
    len: usize,
    buf: [u8; MAX_PACKET],
}

/// Poll one discovered USB HID endpoint (round-robin).  Safe to call from
/// normal kernel code and from interactive wait loops; it is a no-op when USB
/// input is not active or Boot Services have been exited.
pub fn poll() {
    if !ACTIVE.load(Ordering::Acquire) || !BOOT_SERVICES_ALIVE.load(Ordering::Acquire) {
        return;
    }

    let devices = { STATE.lock().devices };
    let count = devices.iter().filter(|d| d.is_some()).count();
    if count == 0 {
        return;
    }
    let start = NEXT_DEVICE.fetch_add(1, Ordering::Relaxed) % MAX_DEVICES;
    let mut chosen = None;
    for step in 0..MAX_DEVICES {
        let idx = (start + step) % MAX_DEVICES;
        if let Some(dev) = devices[idx] {
            chosen = Some(dev);
            break;
        }
    }
    let Some(dev) = chosen else { return };

    let mut sample: Option<Sample> = None;
    firmware_call(|| {
        let agent = boot::image_handle();
        let Some(handle) = (unsafe { Handle::from_ptr(dev.handle as *mut c_void) }) else {
            return;
        };
        let params = OpenProtocolParams {
            handle,
            agent,
            controller: None,
        };
        let mut usb = match unsafe {
            boot::open_protocol::<UsbIo>(params, OpenProtocolAttributes::GetProtocol)
        } {
            Ok(p) => p,
            Err(_) => return,
        };
        let mut buf = [0u8; MAX_PACKET];
        let want = (dev.max_packet as usize).min(MAX_PACKET);
        if let Ok(n) = usb.sync_interrupt_receive(dev.endpoint, &mut buf[..want], dev.timeout_ms) {
            if n > 0 {
                sample = Some(Sample {
                    kind: dev.kind,
                    len: n.min(MAX_PACKET),
                    buf,
                });
            }
        }
    });

    if let Some(sample) = sample {
        let data = &sample.buf[..sample.len];
        match sample.kind {
            Kind::Keyboard => {
                USB_KB_REPORTS.fetch_add(1, Ordering::Relaxed);
                let keys = crate::keyboard::feed_usb_keyboard(data);
                if keys > 0 {
                    USB_KB_KEYS.fetch_add(keys as u64, Ordering::Relaxed);
                }
            }
            Kind::Mouse => {
                USB_MOUSE_REPORTS.fetch_add(1, Ordering::Relaxed);
                let moved = crate::mouse::feed_usb_mouse(data);
                if moved {
                    USB_MOUSE_MOVES.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    crate::keyboard::usb_repeat_tick();
}
