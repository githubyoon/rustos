//! ATA PIO driver for the primary master disk.
//!
//! `probe_primary_master` issues IDENTIFY DEVICE (0xEC) for device metadata;
//! `read_sectors` / `write_sectors` do batched LBA28 PIO transfers
//! (REP INSW/OUTSW) used by the block layer when the UEFI Block I/O backend is
//! unavailable or Boot Services have been released.

use crate::serial::outb;

const IO_BASE: u16 = 0x1F0;
const CTRL: u16 = 0x3F6;

#[inline]
unsafe fn inw(port: u16) -> u16 {
    let v: u16;
    unsafe {
        core::arch::asm!("in ax, dx", out("ax") v, in("dx") port, options(nomem, nostack));
    }
    v
}

fn delay_400ns() {
    for _ in 0..4 {
        unsafe {
            let _ = inb_alt(CTRL);
        }
    }
}

unsafe fn inb_alt(port: u16) -> u8 {
    let v: u8;
    unsafe {
        core::arch::asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack));
    }
    v
}

fn status() -> u8 {
    unsafe { inb_alt(IO_BASE + 7) }
}

pub struct DiskInfo {
    pub present: bool,
    pub is_atapi: bool,
    pub model: [u8; 40],
    pub serial: [u8; 20],
    pub sectors28: u32,
    pub sectors48: u64,
    pub lba48: bool,
    pub lba: bool,
    pub dma: bool,
    pub max_lba: u32,
    pub max_multi: u16,
    pub major: u16,
    pub minor: u16,
}

impl DiskInfo {
    pub fn model_str(&self) -> &str {
        core::str::from_utf8(&self.model)
            .unwrap_or("")
            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
    }

    pub fn sectors(&self) -> u64 {
        if self.lba48 && self.sectors48 != 0 {
            self.sectors48
        } else {
            self.sectors28 as u64
        }
    }
}

fn extract_words(words: &[u16; 256], first: usize, count: usize, dst: &mut [u8]) -> usize {
    let mut n = 0;
    for w in first..first + count {
        let word = words[w];
        // ATA strings are stored big-endian inside each little-endian word:
        // the first character is in bits 15:8.
        if n < dst.len() {
            dst[n] = (word >> 8) as u8;
            n += 1;
        }
        if n < dst.len() {
            dst[n] = (word & 0xFF) as u8;
            n += 1;
        }
    }
    n
}

/// Issue IDENTIFY DEVICE to the primary master and decode the result.
pub fn probe_primary_master() -> DiskInfo {
    let mut info = DiskInfo {
        present: false,
        is_atapi: false,
        model: [0; 40],
        serial: [0; 20],
        sectors28: 0,
        sectors48: 0,
        lba48: false,
        lba: false,
        dma: false,
        max_lba: 0,
        max_multi: 0,
        major: 0,
        minor: 0,
    };

    unsafe {
        // Select master drive, LBA mode off (0xA0), and wait 400 ns.
        outb(IO_BASE + 6, 0xA0);
        delay_400ns();

        // Zero the sector-count / LBA registers as required by IDENTIFY.
        outb(IO_BASE + 2, 0);
        outb(IO_BASE + 3, 0);
        outb(IO_BASE + 4, 0);
        outb(IO_BASE + 5, 0);
        outb(IO_BASE + 7, 0xEC);

        let mut st = status();
        if st == 0 || st == 0xFF {
            return info; // no drive / floating bus
        }
        delay_400ns();

        // Wait for BSY to clear (bounded).
        let mut spins = 0u32;
        while st & 0x80 != 0 && spins < 2_000_000 {
            core::hint::spin_loop();
            st = status();
            spins += 1;
        }
        if st & 0x80 != 0 {
            return info;
        }
        // ATAPI devices set LBA mid/high and use PACKET, not IDENTIFY.
        let mid = inb_alt(IO_BASE + 4);
        let high = inb_alt(IO_BASE + 5);
        if mid != 0 || high != 0 {
            info.present = true;
            info.is_atapi = true;
            return info;
        }
        // Wait for DRQ or ERR.
        let mut spins2 = 0u32;
        while st & 0x08 == 0 && st & 0x01 == 0 {
            if spins2 >= 2_000_000 {
                return info;
            }
            core::hint::spin_loop();
            st = status();
            spins2 += 1;
        }
        if st & 0x01 != 0 {
            return info;
        }

        let mut words = [0u16; 256];
        for w in words.iter_mut() {
            *w = inw(IO_BASE + 0);
        }

        info.present = true;
        extract_words(&words, 27, 20, &mut info.model);
        extract_words(&words, 10, 10, &mut info.serial);
        info.sectors28 = (words[60] as u32) | ((words[61] as u32) << 16);
        info.lba = words[49] & (1 << 9) != 0;
        info.dma = words[49] & (1 << 8) != 0;
        info.lba48 = words[83] & (1 << 10) != 0;
        if info.lba48 {
            let lo = (words[100] as u64) | ((words[101] as u64) << 16);
            let hi = (words[102] as u64) | ((words[103] as u64) << 16);
            info.sectors48 = lo | (hi << 32);
        }
        info.max_lba = (words[60] as u32) | ((words[61] as u32) << 16);
        info.max_multi = words[47];
        info.major = words[80];
        info.minor = words[81];
    }

    info
}

// ===========================================================================
// Single-sector LBA28 PIO read / write (polling, no IRQ)
// ===========================================================================

fn wait_not_busy() -> bool {
    for _ in 0..4_000_000 {
        let st = status();
        if st == 0xFF || st == 0x00 {
            return false; // floating bus / no drive
        }
        if st & 0x80 == 0 {
            return st & 0x01 == 0; // BSY clear and no ERR
        }
        core::hint::spin_loop();
    }
    false
}

/// Wait until a new command can be issued.  A latched ERR/DF bit from an
/// earlier failed command is cleared when the next command is written, so
/// recovery must wait only for BSY to clear (and still reject a floating bus).
fn wait_ready() -> bool {
    for _ in 0..4_000_000 {
        let st = status();
        if st == 0xFF || st == 0x00 {
            return false;
        }
        if st & 0x80 == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_data_ready() -> bool {
    for _ in 0..4_000_000 {
        let st = status();
        if st & 0x80 == 0 {
            if st & 0x01 != 0 || st & 0x20 != 0 {
                return false; // ERR / DF
            }
            if st & 0x08 != 0 {
                return true; // DRQ
            }
        }
        core::hint::spin_loop();
    }
    false
}

fn select_lba(lba: u32, count: u8) {
    unsafe {
        outb(IO_BASE + 6, 0xE0 | ((lba >> 24) & 0x0F) as u8);
        delay_400ns();
        outb(IO_BASE + 1, 0); // features
        outb(IO_BASE + 2, count); // sector count (1..=255)
        outb(IO_BASE + 3, lba as u8);
        outb(IO_BASE + 4, (lba >> 8) as u8);
        outb(IO_BASE + 5, (lba >> 16) as u8);
    }
}

/// Maximum number of sectors transferred per ATA command/PIO batch.
/// Kept modest so interrupts are not masked for long periods (PIT tick 10 ms).
const MAX_XFER_SECTORS: usize = 16;

fn read_chunk(lba: u32, count: u8, buf: &mut [u8]) -> bool {
    x86_64::instructions::interrupts::without_interrupts(|| {
        if !wait_ready() {
            return false;
        }
        select_lba(lba, count);
        unsafe {
            outb(IO_BASE + 7, 0x20); // READ SECTORS
        }
        delay_400ns();
        let n = count as usize;
        for s in 0..n {
            if !wait_data_ready() {
                return false;
            }
            let base = s * 512;
            let dst = buf[base..base + 512].as_mut_ptr() as *mut u16;
            unsafe {
                // REP INSW moves one 256-word sector with a single instruction;
                // much faster than a per-word I/O loop (especially unoptimized).
                core::arch::asm!(
                    "cld",
                    "rep insw",
                    in("dx") IO_BASE,
                    inout("rdi") dst => _,
                    inout("rcx") 256usize => _,
                    options(nostack),
                );
            }
        }
        delay_400ns();
        let _ = wait_not_busy();
        true
    })
}

fn write_chunk(lba: u32, count: u8, data: &[u8]) -> bool {
    x86_64::instructions::interrupts::without_interrupts(|| {
        if !wait_ready() {
            return false;
        }
        select_lba(lba, count);
        unsafe {
            outb(IO_BASE + 7, 0x30); // WRITE SECTORS
        }
        delay_400ns();
        let n = count as usize;
        for s in 0..n {
            if !wait_data_ready() {
                return false;
            }
            let base = s * 512;
            let src = data[base..base + 512].as_ptr() as *const u16;
            unsafe {
                // REP OUTSW writes one 256-word sector from memory in one go.
                core::arch::asm!(
                    "cld",
                    "rep outsw",
                    in("dx") IO_BASE,
                    inout("rsi") src => _,
                    inout("rcx") 256usize => _,
                    options(nostack),
                );
            }
        }
        delay_400ns();
        wait_not_busy()
    })
}

/// Read `buf.len()/512` sectors starting at `lba` using LBA28 multi-sector
/// PIO.  The caller must ensure `buf.len()` is a non-zero multiple of 512.
pub fn read_sectors(lba: u32, buf: &mut [u8]) -> bool {
    if buf.is_empty() || buf.len() % 512 != 0 {
        return false;
    }
    let mut sectors = buf.len() / 512;
    let mut off = 0usize;
    let mut cur = lba;
    while sectors > 0 {
        let n = sectors.min(MAX_XFER_SECTORS);
        if !read_chunk(cur, n as u8, &mut buf[off..off + n * 512]) {
            return false;
        }
        sectors -= n;
        off += n * 512;
        cur = match cur.checked_add(n as u32) {
            Some(v) => v,
            None => return false,
        };
    }
    true
}

/// Write `data.len()/512` sectors starting at `lba` using LBA28 multi-sector
/// PIO.  The drive cache is not flushed here; call `flush_cache()` once after
/// a complete batch.
pub fn write_sectors(lba: u32, data: &[u8]) -> bool {
    if data.is_empty() || data.len() % 512 != 0 {
        return false;
    }
    let mut sectors = data.len() / 512;
    let mut off = 0usize;
    let mut cur = lba;
    while sectors > 0 {
        let n = sectors.min(MAX_XFER_SECTORS);
        if !write_chunk(cur, n as u8, &data[off..off + n * 512]) {
            return false;
        }
        sectors -= n;
        off += n * 512;
        cur = match cur.checked_add(n as u32) {
            Some(v) => v,
            None => return false,
        };
    }
    true
}

/// Flush the ATA drive write cache (CACHE FLUSH, 0xE7).
pub fn flush_cache() -> bool {
    x86_64::instructions::interrupts::without_interrupts(|| {
        if !wait_ready() {
            return false;
        }
        unsafe {
            outb(IO_BASE + 7, 0xE7); // CACHE FLUSH
        }
        delay_400ns();
        wait_not_busy()
    })
}
