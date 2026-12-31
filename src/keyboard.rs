//! PS/2 keyboard (scancode set 1, US layout) → character queue.
//!
//! `handle_scancode` is called from the IRQ1 handler; the shell drains the
//! queue from the main loop.

use spin::Mutex;
use x86_64::instructions::interrupts;

const QUEUE_LEN: usize = 128;

/// Special key codes placed in the input queue for navigation and terminal
/// shortcuts. These values are outside ASCII and never come from serial.
pub const KEY_UP: u8 = 0x80;
pub const KEY_DOWN: u8 = 0x81;
pub const KEY_LEFT: u8 = 0x82;
pub const KEY_RIGHT: u8 = 0x83;
pub const KEY_PAGE_UP: u8 = 0x84;
pub const KEY_PAGE_DOWN: u8 = 0x85;
pub const KEY_COPY: u8 = 0x86;
pub const KEY_PASTE: u8 = 0x87;

struct Ring {
    buf: [u8; QUEUE_LEN],
    head: usize,
    tail: usize,
}

impl Ring {
    const fn new() -> Self {
        Ring { buf: [0; QUEUE_LEN], head: 0, tail: 0 }
    }

    fn push(&mut self, c: u8) {
        let next = (self.head + 1) % QUEUE_LEN;
        if next != self.tail {
            self.buf[self.head] = c;
            self.head = next;
        }
    }

    fn pop(&mut self) -> Option<u8> {
        if self.head == self.tail {
            None
        } else {
            let c = self.buf[self.tail];
            self.tail = (self.tail + 1) % QUEUE_LEN;
            Some(c)
        }
    }
}

static QUEUE: Mutex<Ring> = Mutex::new(Ring::new());

struct State {
    shift_left: bool,
    shift_right: bool,
    caps: bool,
    ctrl_left: bool,
    ctrl_right: bool,
    extended: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    shift_left: false,
    shift_right: false,
    caps: false,
    ctrl_left: false,
    ctrl_right: false,
    extended: false,
});

/// Scancode set 1, unshifted (index = scancode & 0x7F).
const MAP_NORMAL: [u8; 0x3A] = [
    0, 27, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', b'-', b'=', 8,
    b'\t', b'q', b'w', b'e', b'r', b't', b'y', b'u', b'i', b'o', b'p', b'[', b']', b'\n',
    0, b'a', b's', b'd', b'f', b'g', b'h', b'j', b'k', b'l', b';', b'\'', b'`',
    0, b'\\', b'z', b'x', b'c', b'v', b'b', b'n', b'm', b',', b'.', b'/',
    0, b'*', 0, b' ',
];

/// Scancode set 1, shifted.
const MAP_SHIFT: [u8; 0x3A] = [
    0, 27, b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')', b'_', b'+', 8,
    b'\t', b'Q', b'W', b'E', b'R', b'T', b'Y', b'U', b'I', b'O', b'P', b'{', b'}', b'\n',
    0, b'A', b'S', b'D', b'F', b'G', b'H', b'J', b'K', b'L', b':', b'"', b'~',
    0, b'|', b'Z', b'X', b'C', b'V', b'B', b'N', b'M', b'<', b'>', b'?',
    0, b'*', 0, b' ',
];

fn push(c: u8) {
    // USB reports are decoded in the main loop, so mask IRQ1 while touching
    // the ring to avoid deadlocking against the PS/2 IRQ handler.
    interrupts::without_interrupts(|| QUEUE.lock().push(c));
}

/// Feed one PS/2 scancode. Called from the IRQ1 handler.
pub fn handle_scancode(sc: u8) {
    let mut st = STATE.lock();

    // 0xE0 prefixes extended keys (arrows, keypad, right ctrl/alt...).
    if sc == 0xE0 {
        st.extended = true;
        return;
    }
    if st.extended {
        st.extended = false;
        let pressed = sc & 0x80 == 0;
        let code = sc & 0x7F;
        match code {
            0x1D => st.ctrl_right = pressed, // right Ctrl
            _ if pressed => match code {
                0x1C => push(b'\n'), // keypad enter
                0x35 => push(b'/'),  // keypad slash
                0x48 => push(KEY_UP),    // arrow up
                0x50 => push(KEY_DOWN),  // arrow down
                0x4B => push(KEY_LEFT),  // arrow left
                0x4D => push(KEY_RIGHT), // arrow right
                0x49 => push(KEY_PAGE_UP), // Page Up
                0x51 => push(KEY_PAGE_DOWN), // Page Down
                _ => {}
            },
            _ => {}
        }
        return;
    }

    let pressed = sc & 0x80 == 0;
    let code = sc & 0x7F;

    match code {
        0x2A => {
            st.shift_left = pressed;
            return;
        }
        0x36 => {
            st.shift_right = pressed;
            return;
        }
        0x3A => {
            if pressed {
                st.caps = !st.caps;
            }
            return;
        }
        0x1D => {
            st.ctrl_left = pressed;
            return;
        }
        0x38 => return, // left Alt: ignored for now
        _ => {}
    }

    if !pressed || code as usize >= MAP_NORMAL.len() {
        return;
    }

    let ctrl = st.ctrl_left || st.ctrl_right;
    let shift = st.shift_left || st.shift_right;
    if ctrl && shift {
        match code {
            0x2E => {
                push(KEY_COPY); // Ctrl+Shift+C
                return;
            }
            0x2F => {
                push(KEY_PASTE); // Ctrl+Shift+V
                return;
            }
            _ => {}
        }
    }

    let mut c = if shift {
        MAP_SHIFT[code as usize]
    } else {
        MAP_NORMAL[code as usize]
    };

    // Caps Lock toggles letter case regardless of Shift (Shift+Caps = lower).
    if st.caps && c.is_ascii_alphabetic() {
        c = if c.is_ascii_lowercase() {
            c.to_ascii_uppercase()
        } else {
            c.to_ascii_lowercase()
        };
    }

    // Ctrl+letter -> ASCII control code (Ctrl+C = 0x03, etc.).
    if (st.ctrl_left || st.ctrl_right) && c.is_ascii_alphabetic() {
        c = c.to_ascii_lowercase() - b'a' + 1;
    }

    if c != 0 {
        push(c);
    }
}

/// Pop the next typed character (safe to call with interrupts enabled).
pub fn pop() -> Option<u8> {
    interrupts::without_interrupts(|| QUEUE.lock().pop())
}

// ---- USB HID boot keyboard ------------------------------------------------

struct UsbState {
    keys: [u8; 6],
    caps: bool,
    repeat_usage: u8,
    repeat_char: u8,
    repeat_start: u64,
    repeat_next: u64,
}

static USB_STATE: Mutex<UsbState> = Mutex::new(UsbState {
    keys: [0; 6],
    caps: false,
    repeat_usage: 0,
    repeat_char: 0,
    repeat_start: 0,
    repeat_next: 0,
});

fn usb_usage_ascii(usage: u8, shift: bool, caps: bool) -> Option<u8> {
    const DIGITS: [u8; 10] = [b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0'];
    const SHIFTED_DIGITS: [u8; 10] = [b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')'];

    if (0x04..=0x1D).contains(&usage) {
        let base = b'a' + (usage - 0x04);
        let upper = shift ^ caps;
        return Some(if upper { base.to_ascii_uppercase() } else { base });
    }
    if (0x1E..=0x27).contains(&usage) {
        let i = (usage - 0x1E) as usize;
        return Some(if shift { SHIFTED_DIGITS[i] } else { DIGITS[i] });
    }
    let pair = |plain: u8, shifted: u8| Some(if shift { shifted } else { plain });
    match usage {
        0x28 | 0x58 => Some(b'\n'), // Enter / keypad Enter
        0x29 => Some(0x1B),         // Escape
        0x2A => Some(8),            // Backspace
        0x2B => Some(b'\t'),        // Tab
        0x2C => Some(b' '),         // Space
        0x2D => pair(b'-', b'_'),
        0x2E => pair(b'=', b'+'),
        0x2F => pair(b'[', b'{'),
        0x30 => pair(b']', b'}'),
        0x31 => pair(b'\\', b'|'),
        0x33 => pair(b';', b':'),
        0x34 => pair(b'\'', b'"'),
        0x35 => pair(b'`', b'~'),
        0x36 => pair(b',', b'<'),
        0x37 => pair(b'.', b'>'),
        0x38 => pair(b'/', b'?'),
        0x54 => Some(b'/'),         // keypad slash
        0x4F => Some(KEY_RIGHT),    // Right Arrow
        0x50 => Some(KEY_LEFT),     // Left Arrow
        0x51 => Some(KEY_DOWN),     // Down Arrow
        0x52 => Some(KEY_UP),       // Up Arrow
        0x4B => Some(KEY_PAGE_UP),
        0x4E => Some(KEY_PAGE_DOWN),
        _ => None,
    }
}

fn usb_map_key(usage: u8, modifiers: u8, caps: bool) -> Option<u8> {
    let ctrl = modifiers & 0x11 != 0; // left/right Ctrl
    let shift = modifiers & 0x22 != 0; // left/right Shift
    if ctrl && shift {
        match usage {
            0x06 => return Some(KEY_COPY),  // Ctrl+Shift+C
            0x19 => return Some(KEY_PASTE), // Ctrl+Shift+V
            _ => {}
        }
    }
    let c = usb_usage_ascii(usage, shift, caps)?;
    if ctrl && c.is_ascii_alphabetic() {
        return Some(c.to_ascii_lowercase() - b'a' + 1);
    }
    Some(c)
}

/// Decode one USB HID boot-protocol keyboard report (8 bytes: modifier byte,
/// reserved byte, six HID usage codes).  Returns the number of input events
/// placed in the keyboard queue.
pub fn feed_usb_keyboard(report: &[u8]) -> usize {
    if report.len() < 3 {
        return 0;
    }
    // 0x01 in the first key slot is the HID rollover-error code.
    if report[2] == 0x01 {
        return 0;
    }
    let modifiers = report[0];
    let mut keys = [0u8; 6];
    let count = (report.len() - 2).min(6);
    keys[..count].copy_from_slice(&report[2..2 + count]);
    let now = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed);

    let mut st = USB_STATE.lock();
    // Drop repeat if the repeating key was released.
    if st.repeat_usage != 0 && !keys.contains(&st.repeat_usage) {
        st.repeat_usage = 0;
    }
    let mut emitted = 0usize;
    for &usage in keys.iter() {
        if usage == 0 || usage == 0x01 || usage >= 0xE0 {
            continue;
        }
        if st.keys.contains(&usage) {
            continue;
        }
        if usage == 0x39 {
            // Caps Lock is a toggled key on press.
            st.caps = !st.caps;
            continue;
        }
        if let Some(c) = usb_map_key(usage, modifiers, st.caps) {
            push(c);
            emitted += 1;
            // USB HID has no device-side typematic repeat; the kernel provides
            // the usual 500 ms delay / 20 Hz repeat for the most recent key.
            if c != KEY_COPY && c != KEY_PASTE {
                st.repeat_usage = usage;
                st.repeat_char = c;
                st.repeat_start = now;
                st.repeat_next = now.saturating_add(50);
            }
        }
    }
    st.keys = keys;
    emitted
}

/// Generate kernel-side key repeat for a held USB HID key.  Called from the
/// input poll loop while the PIT tick counter is running.
pub fn usb_repeat_tick() {
    let now = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed);
    let mut st = USB_STATE.lock();
    if st.repeat_usage == 0 {
        return;
    }
    if !st.keys.contains(&st.repeat_usage) {
        st.repeat_usage = 0;
        return;
    }
    if now < st.repeat_next || now.saturating_sub(st.repeat_start) < 50 {
        return;
    }
    push(st.repeat_char);
    st.repeat_next = now.saturating_add(5);
}
