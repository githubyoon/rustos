//! Minimal 16550 UART (COM1) driver written with inline assembly.
//!
//! This gives us a log channel that works headlessly in QEMU
//! (`-serial stdio`) and does not depend on any external crate.

use core::fmt;

const COM1: u16 = 0x3F8;

/// Write a byte to an I/O port (x86 `out` instruction).
#[inline(always)]
pub unsafe fn outb(port: u16, val: u8) {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack));
    }
}

/// Write a 16-bit word to an I/O port (x86 `out` instruction).
#[inline(always)]
pub unsafe fn outw(port: u16, val: u16) {
    unsafe {
        core::arch::asm!("out dx, ax", in("dx") port, in("ax") val, options(nomem, nostack));
    }
}

/// Read a 16-bit word from an I/O port (x86 `in` instruction).
#[inline(always)]
pub unsafe fn inw(port: u16) -> u16 {
    let val: u16;
    unsafe {
        core::arch::asm!("in ax, dx", out("ax") val, in("dx") port, options(nomem, nostack));
    }
    val
}

/// Read a byte from an I/O port (x86 `in` instruction).
#[inline(always)]
pub unsafe fn inb(port: u16) -> u8 {
    let val: u8;
    unsafe {
        core::arch::asm!("in al, dx", out("al") val, in("dx") port, options(nomem, nostack));
    }
    val
}

/// Write a 32-bit dword to an I/O port (x86 `out` instruction).
#[inline(always)]
pub unsafe fn outl(port: u16, val: u32) {
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") port, in("eax") val, options(nomem, nostack));
    }
}

/// Read a 32-bit dword from an I/O port (x86 `in` instruction).
#[inline(always)]
pub unsafe fn inl(port: u16) -> u32 {
    let val: u32;
    unsafe {
        core::arch::asm!("in eax, dx", out("eax") val, in("dx") port, options(nomem, nostack));
    }
    val
}

/// Initialize COM1: 38400 baud, 8 data bits, no parity, 1 stop bit, FIFO on.
pub fn init() {
    unsafe {
        outb(COM1 + 1, 0x00); // disable interrupts
        outb(COM1 + 3, 0x80); // enable DLAB (divisor latch)
        outb(COM1 + 0, 0x03); // divisor low byte  -> 38400 baud
        outb(COM1 + 1, 0x00); // divisor high byte
        outb(COM1 + 3, 0x03); // 8 bits, no parity, one stop bit
        outb(COM1 + 2, 0xC7); // enable FIFO, clear, 14-byte threshold
        outb(COM1 + 4, 0x0B); // DTR + RTS + OUT2
        // Discard any stale input left over from the firmware.
        while inb(COM1 + 5) & 0x01 != 0 {
            let _ = inb(COM1);
        }
    }
}

fn write_byte(byte: u8) {
    unsafe {
        // Wait until the transmit holding register is empty.
        while inb(COM1 + 5) & 0x20 == 0 {}
        outb(COM1, byte);
    }
}

/// Non-blocking serial input: `Some(byte)` if the UART has received one.
pub fn try_read() -> Option<u8> {
    unsafe {
        if inb(COM1 + 5) & 0x01 != 0 {
            Some(inb(COM1))
        } else {
            None
        }
    }
}

/// `core::fmt::Write` sink that sends bytes over COM1.
struct Serial;

fn write_str_raw(s: &str) {
    for &byte in s.as_bytes() {
        match byte {
            b'\n' => {
                write_byte(b'\r'); // CRLF for terminals
                write_byte(b'\n');
            }
            _ => write_byte(byte),
        }
    }
}

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_str_raw(s);
        Ok(())
    }
}

/// Write an already-formatted string to COM1.
pub fn print_str(s: &str) {
    write_str_raw(s);
}

#[doc(hidden)]
pub fn _print(args: core::fmt::Arguments) {
    use core::fmt::Write;
    let _ = Serial.write_fmt(args);
}

/// Print to the serial port, without a trailing newline.
#[macro_export]
macro_rules! serial_print {
    ($($arg:tt)*) => ($crate::serial::_print(core::format_args!($($arg)*)));
}

/// Print to the serial port, with a trailing newline.
#[macro_export]
macro_rules! serial_println {
    () => ($crate::serial_print!("\n"));
    ($($arg:tt)*) => ($crate::serial_print!("{}\n", core::format_args!($($arg)*)));
}
