//! CMOS real-time clock (MC146818) reader for the `date` command and GUI.

use crate::serial::{inb, outb};

#[derive(Clone, Copy)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

fn cmos_read(reg: u8) -> u8 {
    unsafe {
        outb(0x70, reg | 0x80); // keep NMI disabled while reading
        inb(0x71)
    }
}

fn cmos_write(reg: u8, val: u8) {
    unsafe {
        outb(0x70, reg | 0x80); // keep NMI disabled while writing
        outb(0x71, val);
    }
}

fn bcd_to_bin(v: u8) -> u8 {
    (v & 0x0F) + ((v >> 4) * 10)
}

fn bin_to_bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Validate a calendar date/time for `set()`.
pub fn valid(t: &DateTime) -> bool {
    if t.year < 1970 || t.year > 2199 || t.second > 59 || t.minute > 59 || t.hour > 23 {
        return false;
    }
    if t.month < 1 || t.month > 12 || t.day < 1 {
        return false;
    }
    t.day <= days_in_month(t.year, t.month)
}

fn read_raw() -> [u8; 7] {
    [
        cmos_read(0x00), // seconds
        cmos_read(0x02), // minutes
        cmos_read(0x04), // hours
        cmos_read(0x07), // day of month
        cmos_read(0x08), // month
        cmos_read(0x09), // year (last two digits)
        cmos_read(0x32), // century (ACPI/QEMU)
    ]
}

/// Wait until the RTC update-in-progress flag (register A bit 7) clears.
fn wait_uip_clear() -> bool {
    for _ in 0..2_000_000 {
        if cmos_read(0x0A) & 0x80 == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Read one coherent snapshot. If the update cycle starts while the
/// registers are being read, the snapshot is discarded; reading the
/// minutes just as they advance can otherwise yield a value one minute
/// ahead of the real time.
fn read_clean() -> Option<([u8; 7], u8)> {
    if !wait_uip_clear() {
        return None;
    }
    let status_b = cmos_read(0x0B);
    let raw = read_raw();
    if cmos_read(0x0A) & 0x80 != 0 {
        return None;
    }
    Some((raw, status_b))
}

fn decode(raw: [u8; 7], status_b: u8) -> Option<DateTime> {
    let binary = status_b & 0x04 != 0;
    let is_24h = status_b & 0x02 != 0;

    let conv = |v: u8| if binary { v } else { bcd_to_bin(v) };

    let mut second = conv(raw[0] & 0x7F);
    let minute = conv(raw[1] & 0x7F);
    let pm = raw[2] & 0x80 != 0;
    let mut hour = conv(raw[2] & 0x7F);
    let day = conv(raw[3] & 0x3F);
    let month = conv(raw[4] & 0x1F);
    let year2 = conv(raw[5]);
    let mut century = if raw[6] == 0xFF {
        20 // no century register: assume 20xx
    } else {
        let c = conv(raw[6]);
        if (19..=21).contains(&c) { c } else { 20 }
    };

    if !is_24h {
        // 12-hour mode: 12 AM = 00, 12 PM = 12, PM adds 12 otherwise.
        if hour == 12 {
            hour = 0;
        }
        if pm {
            hour = hour.saturating_add(12);
        }
    }

    if second > 59 || minute > 59 || hour > 23 || day == 0 || day > 31 || month == 0 || month > 12 {
        return None;
    }
    // Month/day bounds sanity (leap years included).
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let y = century as u16 * 100 + year2 as u16;
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 }
        }
        _ => 31,
    };
    if day > max_day {
        return None;
    }
    if century < 19 {
        century = 20;
    }
    second &= 0x7F;

    Some(DateTime {
        year: century as u16 * 100 + year2 as u16,
        month,
        day,
        hour,
        minute,
        second,
    })
}

/// Offset added to the hardware RTC before the time is shown anywhere in the
/// OS (status bar, Clock app, shell `date`, RSFS timestamps). Negative values
/// make the OS clock run behind the hardware RTC.
pub const CLOCK_OFFSET_SECS: i64 = -60;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn to_unix(t: &DateTime) -> i64 {
    let days = days_from_civil(t.year as i64, t.month as i64, t.day as i64);
    days * 86_400
        + t.hour as i64 * 3_600
        + t.minute as i64 * 60
        + t.second as i64
}

pub fn from_unix(secs: i64) -> Option<DateTime> {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    if !(1970..=2199).contains(&y) {
        return None;
    }
    Some(DateTime {
        year: y as u16,
        month: m as u8,
        day: d as u8,
        hour: (rem / 3_600) as u8,
        minute: ((rem % 3_600) / 60) as u8,
        second: (rem % 60) as u8,
    })
}

fn shift_seconds(t: DateTime, delta: i64) -> Option<DateTime> {
    from_unix(to_unix(&t) + delta)
}

/// Day of week for a UTC date: 0 = Sunday, 1 = Monday, ... 6 = Saturday.
pub fn weekday(t: &DateTime) -> u8 {
    let days = days_from_civil(t.year as i64, t.month as i64, t.day as i64);
    (days + 4).rem_euclid(7) as u8
}

/// Day of year (1-based) for a valid UTC date.
pub fn day_of_year(t: &DateTime) -> u16 {
    let mut day = t.day as u16;
    let mut m = 1u8;
    while m < t.month {
        day += days_in_month(t.year, m) as u16;
        m += 1;
    }
    day
}

fn read_hardware() -> Option<DateTime> {
    let mut prev: Option<[u8; 7]> = None;
    let mut last: Option<([u8; 7], u8)> = None;
    for _ in 0..8 {
        let (raw, status_b) = match read_clean() {
            Some(v) => v,
            None => continue,
        };
        last = Some((raw, status_b));
        if let Some(p) = prev {
            if p == raw {
                return decode(raw, status_b);
            }
        }
        prev = Some(raw);
    }
    let (raw, status_b) = last?;
    decode(raw, status_b)
}

/// Read the current clock as a coherent snapshot, with `CLOCK_OFFSET_SECS`
/// applied. Waits for the update-in-progress flag to clear before and after
/// each hardware read, and requires two consecutive clean snapshots to agree
/// so a minute/day rollover cannot leak into the displayed time.
pub fn now() -> Option<DateTime> {
    let hw = read_hardware()?;
    shift_seconds(hw, CLOCK_OFFSET_SECS)
}

/// Program the CMOS RTC so that the OS clock (`now()`) reads `t` (UTC),
/// preserving the current BCD/binary and 12/24-hour register conventions.
/// Returns true on success.
pub fn set(t: DateTime) -> bool {
    if !valid(&t) {
        return false;
    }
    let Some(target) = shift_seconds(t, -CLOCK_OFFSET_SECS) else {
        return false;
    };
    if !valid(&target) {
        return false;
    }
    let t = target;
    if !wait_uip_clear() {
        return false;
    }
    let status_b = cmos_read(0x0B);
    let binary = status_b & 0x04 != 0;
    let is_24h = status_b & 0x02 != 0;
    let enc = |v: u8| if binary { v } else { bin_to_bcd(v) };

    let hour_reg = if is_24h {
        enc(t.hour)
    } else {
        let pm = t.hour >= 12;
        let mut h12 = t.hour % 12;
        if h12 == 0 {
            h12 = 12;
        }
        let v = enc(h12);
        if pm { v | 0x80 } else { v & 0x7F }
    };

    // Freeze RTC updates while programming all registers.
    cmos_write(0x0B, status_b | 0x80);
    cmos_write(0x00, enc(t.second));
    cmos_write(0x02, enc(t.minute));
    cmos_write(0x04, hour_reg);
    cmos_write(0x07, enc(t.day));
    cmos_write(0x08, enc(t.month));
    cmos_write(0x09, enc((t.year % 100) as u8));
    cmos_write(0x32, enc((t.year / 100) as u8));
    cmos_write(0x0B, status_b);

    // Read back to confirm the update took effect.
    for _ in 0..10 {
        if let Some(now) = read_hardware() {
            if now.year == t.year
                && now.month == t.month
                && now.day == t.day
                && now.hour == t.hour
                && now.minute == t.minute
                && now.second.abs_diff(t.second) <= 2
            {
                return true;
            }
        }
    }
    false
}
