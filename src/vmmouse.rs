//! VMware backdoor absolute pointer ("vmmouse") driver.
//!
//! QEMU's `pc` machine includes a `vmmouse` device (and `vmport` backdoor at
//! I/O port 0x5658) by default.  Unlike the relative PS/2 mouse stream, the
//! vmmouse reports the host pointer's absolute position (0..0xFFFF) whenever
//! it moves, which behaves far better under GUI pointer grabs and fast
//! motion: there is no delta accumulation, no clamping at screen edges and
//! no packet loss when the host sends a burst of events.
//!
//! Protocol (from QEMU hw/i386/vmmouse.c / Linux drivers/input/mouse):
//!   backdoor: EAX = 0x564D5868 ("VMXh"), ECX = command, EBX = argument,
//!             EDX = 0x5658, then `in eax, dx`; results in EAX, EBX, ECX,
//!             EDX, ESI, EDI.
//!   commands: 0x28 STATUS -> EAX = (status << 16) | queued_dwords
//!             0x29 COMMAND, EBX = READ_ID / REQUEST_ABSOLUTE / ...
//!             0x27 DATA, EBX = dword count -> EBX/ECX/EDX/ESI = data
//!   Each queued packet is 4 dwords: [buttons, x, y, z].
//!   The device raises IRQ12 (via a fake PS/2 event) to notify the guest.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const VMPORT_MAGIC: u32 = 0x564D_5868;
const CMD_GETVERSION: u32 = 0x0A;
const CMD_MOUSE_DATA: u32 = 0x27;
const CMD_MOUSE_STATUS: u32 = 0x28;
const CMD_MOUSE_COMMAND: u32 = 0x29;
const MOUSE_READ_ID: u32 = 0x4541_4552;
const MOUSE_REQUEST_ABSOLUTE: u32 = 0x5342_4152;
const MOUSE_VERSION: u32 = 0x3442_554A;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Absolute packets processed (diagnostics).
pub static VMMOUSE_PACKETS: AtomicU64 = AtomicU64::new(0);

// The VMware backdoor uses EBX as an argument register, but LLVM reserves
// RBX on x86-64, so the call itself is a tiny assembly helper.
core::arch::global_asm!(
    r#"
    .global vmmouse_backdoor
vmmouse_backdoor:
    pushq %rbx
    pushq %r12
    pushq %r13
    pushq %r14
    movl %edi, %r12d
    movl %esi, %r13d
    movq %rdx, %r14
    movl $0x564D5868, %eax
    movl %r12d, %ecx
    movl %r13d, %ebx
    movl $0x5658, %edx
    xorl %esi, %esi
    xorl %edi, %edi
    inl %dx, %eax
    movl %eax, 0(%r14)
    movl %ebx, 4(%r14)
    movl %ecx, 8(%r14)
    movl %edx, 12(%r14)
    movl %esi, 16(%r14)
    movl %edi, 20(%r14)
    popq %r14
    popq %r13
    popq %r12
    popq %rbx
    ret
    "#,
    options(att_syntax)
);

// `x86_64-unknown-uefi` defaults to the Microsoft x64 ABI (`rcx`, `rdx`, `r8`),
// so explicitly use `sysv64` to match the register usage (`edi`, `esi`, `rdx`).
extern "sysv64" {
    fn vmmouse_backdoor(command: u32, arg: u32, out: *mut u32);
}

#[inline]
fn backdoor(command: u32, arg: u32) -> [u32; 6] {
    let mut out = [0u32; 6];
    unsafe { vmmouse_backdoor(command, arg, out.as_mut_ptr()) };
    out
}

/// Probe for the vmmouse device and switch it to absolute mode.
/// Returns true if the absolute pointer is active.
pub fn init() -> bool {
    {
        // Presence check: GETVERSION returns the magic in EBX.
        let ver = backdoor(CMD_GETVERSION, 0);
        if ver[1] != VMPORT_MAGIC {
            return false;
        }

        // READ_ID queues the protocol version as one dword.
        backdoor(CMD_MOUSE_COMMAND, MOUSE_READ_ID);
        let status = backdoor(CMD_MOUSE_STATUS, 0);
        if status[0] & 0xFFFF == 0 {
            return false;
        }
        let id = backdoor(CMD_MOUSE_DATA, 1);
        if id[0] != MOUSE_VERSION {
            return false;
        }

        // Ask the device to deliver absolute coordinates from now on.
        backdoor(CMD_MOUSE_COMMAND, MOUSE_REQUEST_ABSOLUTE);
    }
    ENABLED.store(true, Ordering::Release);
    true
}

#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// Read any queued absolute packets (called from the IRQ12 handler after
/// the i8042 output buffer has been drained).  Only the newest position is
/// applied, so a burst of host motion costs one cursor redraw.
pub fn poll() {
    if !enabled() {
        return;
    }
    let mut last_btn = 0u32;
    let mut last_x = 0u32;
    let mut last_y = 0u32;
    let mut any = false;
    let mut wheel = 0i32;
    {
        for _ in 0..300 {
            let status = backdoor(CMD_MOUSE_STATUS, 0);
            let queued = status[0] & 0xFFFF;
            if queued < 4 {
                break;
            }
            let d = backdoor(CMD_MOUSE_DATA, 4);
            // EAX..EDX hold [buttons, x, y, z] (relative-flag bit 16 is set
            // only in relative mode, which is not used here).
            last_btn = d[0];
            last_x = d[1];
            last_y = d[2];
            wheel = wheel.saturating_add(d[3] as i32);
            any = true;
            VMMOUSE_PACKETS.fetch_add(1, Ordering::Relaxed);
        }
    }
    if !any {
        return;
    }
    // QEMU's vmmouse protocol stores wheel-up as negative z and wheel-down
    // as positive z. Normalize it to the PS/2 convention used by the GUI.
    crate::mouse::record_wheel(-wheel);

    // Button bits: left 0x20, right 0x10, middle 0x08 -> PS/2-style
    // bitmask (bit0 left, bit1 right, bit2 middle).
    let mut b = 0u64;
    if last_btn & 0x20 != 0 {
        b |= 1;
    }
    if last_btn & 0x10 != 0 {
        b |= 2;
    }
    if last_btn & 0x08 != 0 {
        b |= 4;
    }
    crate::mouse::BUTTONS.store(b, Ordering::Relaxed);

    let (w, h) = crate::fb::screen_size();
    if w == 0 || h == 0 {
        return;
    }
    // 0..0xFFFF maps onto the framebuffer; the arrow's tip is its hotspot.
    let px = ((last_x as u64 * w as u64) >> 16) as usize;
    let py = ((last_y as u64 * h as u64) >> 16) as usize;
    crate::fb::move_cursor_abs(px, py);
}
