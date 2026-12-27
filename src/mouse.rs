//! PS/2 mouse (IRQ12) packet decoder → software framebuffer cursor.
//!
//! The i8042 delivers three-byte packets (default 100 samples/s, 1:1 scale):
//!   byte 0: Y overflow | X overflow | Y sign | X sign | 1 | middle | right | left
//!   byte 1: X movement (8 low bits, two's complement)
//!   byte 2: Y movement (8 low bits, two's complement)
//!
//! `handle_byte` runs in the IRQ12 handler; movement is forwarded to the
//! non-blocking `fb::move_cursor`.

use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

/// IRQ12 interrupts received (diagnostics).
pub static MOUSE_IRQS: AtomicU64 = AtomicU64::new(0);
/// Valid 3-byte packets decoded.
pub static MOUSE_PACKETS: AtomicU64 = AtomicU64::new(0);
/// Last button state bitmask (bit 0 left, bit 1 right, bit 2 middle).
pub static BUTTONS: AtomicU64 = AtomicU64::new(0);

struct PacketState {
    buf: [u8; 3],
    idx: usize,
}

static STATE: Mutex<PacketState> = Mutex::new(PacketState { buf: [0; 3], idx: 0 });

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
    if st.idx < 3 {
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

    // PS/2 Y axis is positive upwards; screen Y grows downwards.
    if dx != 0 || dy != 0 {
        crate::fb::move_cursor(dx, -dy);
    }
}
