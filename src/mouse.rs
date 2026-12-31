//! PS/2 mouse (IRQ12) packet decoder → software framebuffer cursor.
//!
//! The i8042 delivers three-byte packets (default 100 samples/s, 1:1 scale):
//!   byte 0: Y overflow | X overflow | Y sign | X sign | 1 | middle | right | left
//!   byte 1: X movement (8 low bits, two's complement)
//!   byte 2: Y movement (8 low bits, two's complement)
//!
//! `handle_byte` runs in the IRQ12 handler; movement is forwarded to the
//! non-blocking `fb::move_cursor`.

use core::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use spin::Mutex;

/// IRQ12 interrupts received (diagnostics).
pub static MOUSE_IRQS: AtomicU64 = AtomicU64::new(0);
/// Valid 3-byte packets decoded.
pub static MOUSE_PACKETS: AtomicU64 = AtomicU64::new(0);
/// Last button state bitmask (bit 0 left, bit 1 right, bit 2 middle).
pub static BUTTONS: AtomicU64 = AtomicU64::new(0);
/// Accumulated PS/2 or vmmouse wheel steps waiting for the GUI loop.
static WHEEL_DELTA: AtomicI32 = AtomicI32::new(0);

struct PacketState {
    buf: [u8; 4],
    idx: usize,
    wheel: bool,
}

static STATE: Mutex<PacketState> = Mutex::new(PacketState { buf: [0; 4], idx: 0, wheel: false });

/// Set after the IntelliMouse wheel negotiation during PS/2 initialization.
pub fn set_wheel_mode(enabled: bool) {
    let mut st = STATE.lock();
    st.idx = 0;
    st.wheel = enabled;
}

pub fn record_wheel(delta: i32) {
    if delta != 0 { WHEEL_DELTA.fetch_add(delta, Ordering::Relaxed); }
}

pub fn take_wheel_delta() -> i32 { WHEEL_DELTA.swap(0, Ordering::Relaxed) }

/// Feed one byte read from the PS/2 auxiliary (mouse) port.
pub fn handle_byte(byte: u8) {
    let mut st = STATE.lock();

    // Byte 0 always has bit 3 set. Resynchronise if we are out of sync.
    if st.idx == 0 && byte & 0x08 == 0 {
        return;
    }
    let idx = st.idx;
    st.buf[idx] = byte;
    st.idx = idx + 1;
    let packet_len = if st.wheel { 4 } else { 3 };
    if st.idx < packet_len {
        return;
    }
    st.idx = 0;
    let p = st.buf;
    drop(st);

    MOUSE_PACKETS.fetch_add(1, Ordering::Relaxed);
    let flags = p[0];
    // Drop packets with X/Y overflow; the next packet will resync.
    if flags & 0xC0 != 0 {
        return;
    }
    BUTTONS.store((flags & 0x07) as u64, Ordering::Relaxed);

    // 9-bit signed motion: bit 8 is the sign bit (0x100 = 256).
    // flags bit 4 (0x10) carries X bit 8, bit 5 (0x20) carries Y bit 8.
    let dx = (p[1] as i32) - (((flags & 0x10) as i32) << 4);
    let dy = (p[2] as i32) - (((flags & 0x20) as i32) << 3);
    if packet_len == 4 {
        let nibble = p[3] & 0x0f;
        let wheel = if nibble & 0x08 != 0 { (nibble as i32) - 16 } else { nibble as i32 };
        record_wheel(wheel);
    }

    // PS/2 Y axis is positive upwards; screen Y grows downwards.
    if dx != 0 || dy != 0 {
        crate::fb::move_cursor(dx, -dy);
    }
}

/// Feed one USB HID boot-protocol mouse report:
///   byte 0: buttons (bit 0 left, bit 1 right, bit 2 middle)
///   byte 1: signed 8-bit X displacement
///   byte 2: signed 8-bit Y displacement (positive is downward)
///   byte 3 (optional): signed wheel displacement
/// Returns true when the report carried non-zero motion.
pub fn feed_usb_mouse(report: &[u8]) -> bool {
    if report.len() < 3 {
        return false;
    }
    BUTTONS.store((report[0] & 0x07) as u64, Ordering::Relaxed);
    let dx = report[1] as i8 as i32;
    let dy = report[2] as i8 as i32;
    if report.len() >= 4 {
        let wheel = report[3] as i8 as i32;
        if wheel != 0 {
            record_wheel(wheel);
        }
    }
    if dx != 0 || dy != 0 {
        // USB HID mouse Y is positive downward, matching the framebuffer.
        crate::fb::move_cursor(dx, dy);
        return true;
    }
    false
}
