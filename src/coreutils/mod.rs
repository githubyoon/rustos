//! Built-in GNU coreutils-compatible commands for the RustOS shell.
//!
//! The shell has no process spawning or pipes, so these are kernel-native
//! implementations operating on RSFS files and the framebuffer/serial
//! console.  They intentionally follow the common GNU command-line syntax
//! and output conventions so familiar coreutils commands behave as expected.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::vec;
use core::fmt::Write as _;
use spin::Mutex;

use crate::rsfs::{self, FsError, FileInfo};
use crate::{kprint, kprintln};

mod fs;
mod hash;
mod extra;
mod hashes;
mod more;
mod text;

static PIPE_INPUT: Mutex<Option<Vec<u8>>> = Mutex::new(None);

pub fn set_pipe_input(data: Option<Vec<u8>>) {
    *PIPE_INPUT.lock() = data;
}

pub const COMMAND_NAMES: &[&str] = &[
    "[",
    "arch",
    "b2sum",
    "base32",
    "base64",
    "basename",
    "basenc",
    "cat",
    "chcon",
    "chgrp",
    "chmod",
    "chown",
    "chroot",
    "cksum",
    "cmp",
    "comm",
    "cp",
    "csplit",
    "cut",
    "date",
    "dd",
    "df",
    "dir",
    "dircolors",
    "dirname",
    "du",
    "echo",
    "env",
    "expand",
    "expr",
    "factor",
    "false",
    "fmt",
    "fold",
    "grep",
    "groups",
    "head",
    "hostid",
    "hostname",
    "id",
    "install",
    "join",
    "kill",
    "link",
    "ln",
    "logname",
    "ls",
    "md5sum",
    "mkdir",
    "mkfifo",
    "mknod",
    "mktemp",
    "mv",
    "nice",
    "nl",
    "nohup",
    "nproc",
    "numfmt",
    "od",
    "passwd",
    "paste",
    "pathchk",
    "pinky",
    "pr",
    "printenv",
    "printf",
    "ptx",
    "pwd",
    "readlink",
    "realpath",
    "rm",
    "rmdir",
    "runcon",
    "seq",
    "sha1sum",
    "sha224sum",
    "sha256sum",
    "sha384sum",
    "sha512sum",
    "shred",
    "shuf",
    "sleep",
    "sort",
    "split",
    "stat",
    "stdbuf",
    "stty",
    "su",
    "sudo",
    "sum",
    "sync",
    "tac",
    "tail",
    "tee",
    "test",
    "time",
    "timeout",
    "touch",
    "tr",
    "true",
    "truncate",
    "tsort",
    "tty",
    "uname",
    "unexpand",
    "uniq",
    "unlink",
    "uptime",
    "useradd",
    "users",
    "vdir",
    "wc",
    "who",
    "whoami",
    "yes",
];

/// Dispatch a coreutils command.  Returns true when `cmd` is handled.
pub fn dispatch(cmd: &str, rest: &str) -> bool {
    match cmd {
        "base32" => hash::cmd_base32(rest),
        "base64" => hash::cmd_base64(rest),
        "basenc" => hashes::cmd_basenc(rest),
        "basename" => fs::cmd_basename(rest),
        "cat" => text::cmd_cat(rest),
        "cksum" => hash::cmd_cksum(rest),
        "cmp" => text::cmd_cmp(rest),
        "comm" => text::cmd_comm(rest),
        "cp" => fs::cmd_cp(rest),
        "cut" => text::cmd_cut(rest),
        "date" => cmd_date(rest),
        "dd" => cmd_dd(rest),
        "df" => fs::cmd_df(rest),
        "dirname" => fs::cmd_dirname(rest),
        "du" => fs::cmd_du(rest),
        "echo" => cmd_echo(rest),
        "env" | "printenv" => cmd_env(cmd, rest),
        "expand" => text::cmd_expand(rest),
        "expr" => cmd_expr(rest),
        "factor" => cmd_factor(rest),
        "false" => {}
        "fold" => text::cmd_fold(rest),
        "grep" => text::cmd_grep(rest),
        "groups" => cmd_groups(rest),
        "head" => text::cmd_head(rest),
        "hostid" => kprintln!("00000000"),
        "hostname" => kprintln!("rustos"),
        "id" => cmd_id(rest),
        "join" => text::cmd_join(rest),
        "logname" => kprintln!("{}", crate::users::current_name()),
        "ls" => fs::cmd_ls(rest),
        "md5sum" => hash::cmd_md5sum(rest),
        "mkdir" => fs::cmd_mkdir(rest),
        "mktemp" => fs::cmd_mktemp(rest),
        "mv" => fs::cmd_mv(rest),
        "nl" => text::cmd_nl(rest),
        "nproc" => cmd_nproc(rest),
        "od" => text::cmd_od(rest),
        "paste" => text::cmd_paste(rest),
        "passwd" => cmd_passwd(rest),
        "printf" => cmd_printf(rest),
        "pwd" => fs::cmd_pwd(rest),
        "realpath" => fs::cmd_realpath(rest),
        "rm" => fs::cmd_rm(rest),
        "rmdir" => fs::cmd_rmdir(rest),
        "seq" => cmd_seq(rest),
        "sha1sum" => hash::cmd_sha1sum(rest),
        "sha224sum" => hashes::cmd_sha224sum(rest),
        "sha256sum" => hash::cmd_sha256sum(rest),
        "sha384sum" => hashes::cmd_sha384sum(rest),
        "sha512sum" => hashes::cmd_sha512sum(rest),
        "b2sum" => hashes::cmd_b2sum(rest),
        "sum" => hashes::cmd_sum(rest),
        "shuf" => cmd_shuf(rest),
        "sleep" => cmd_sleep(rest),
        "su" => cmd_su(rest),
        "sudo" => crate::shell::run_sudo(rest),
        "split" => text::cmd_split(rest),
        "sort" => text::cmd_sort(rest),
        "stat" => fs::cmd_stat(rest),
        "sync" => {
            if let Err(e) = crate::block::flush() {
                kprintln!("sync: disk cache flush failed: {}", e.message());
            }
        }
        "tac" => text::cmd_tac(rest),
        "tail" => text::cmd_tail(rest),
        "tee" => text::cmd_tee(rest),
        "time" => cmd_date(rest), // historical RustOS alias for date
        "touch" => fs::cmd_touch(rest),
        "tr" => text::cmd_tr(rest),
        "truncate" => fs::cmd_truncate(rest),
        "test" | "[" => cmd_test(cmd, rest),
        "true" => {}
        "tty" => kprintln!("/dev/tty0"),
        "uname" => cmd_uname(rest),
        "unexpand" => text::cmd_unexpand(rest),
        "uniq" => text::cmd_uniq(rest),
        "unlink" => fs::cmd_unlink(rest),
        "uptime" => cmd_uptime(rest),
        "useradd" => cmd_useradd(rest),
        "users" => kprintln!("{}", crate::users::current_name()),
        "wc" => text::cmd_wc(rest),
        "who" => {
            let t = crate::rtc::now();
            let ts = t
                .map(|t| format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute))
                .unwrap_or_else(|| "1970-01-01 00:00".to_string());
            kprintln!("{}     tty0         {} (rustos)", crate::users::current_name(), ts);
        }
        "whoami" => kprintln!("{}", crate::users::current_name()),
        "dir" => fs::cmd_ls(&format!("-C {}", rest)),
        "vdir" => fs::cmd_ls(&format!("-l {}", rest)),
        "arch" => extra::cmd_arch(rest),
        "chmod" => extra::cmd_chmod(rest),
        "chown" => extra::cmd_chown(rest),
        "chgrp" => extra::cmd_chgrp(rest),
        "chcon" => extra::cmd_chcon(rest),
        "chroot" => extra::cmd_chroot(rest),
        "dircolors" => extra::cmd_dircolors(rest),
        "install" => extra::cmd_install(rest),
        "kill" => extra::cmd_kill(rest),
        "link" => extra::cmd_link(rest),
        "ln" => extra::cmd_ln(rest),
        "mkfifo" => extra::cmd_mkfifo(rest),
        "mknod" => extra::cmd_mknod(rest),
        "nice" => extra::cmd_nice(rest),
        "nohup" => extra::cmd_nohup(rest),
        "stdbuf" => extra::cmd_stdbuf(rest),
        "timeout" => extra::cmd_timeout(rest),
        "pinky" => extra::cmd_pinky(rest),
        "readlink" => extra::cmd_readlink(rest),
        "runcon" => extra::cmd_runcon(rest),
        "stty" => extra::cmd_stty(rest),
        "shred" => extra::cmd_shred(rest),
        "pathchk" => extra::cmd_pathchk(rest),
        "numfmt" => extra::cmd_numfmt(rest),
        "yes" => extra::cmd_yes(rest),
        "csplit" => more::cmd_csplit(rest),
        "fmt" => more::cmd_fmt(rest),
        "pr" => more::cmd_pr(rest),
        "ptx" => more::cmd_ptx(rest),
        "tsort" => more::cmd_tsort(rest),
        _ => return false,
    }
    true
}

// ---------------------------------------------------------------------------
// Shared helpers used by the coreutils submodules
// ---------------------------------------------------------------------------

/// Split a command tail into words, honouring single/double quotes and
/// backslash escapes (the shell has no variable expansion yet).
pub fn split_args(s: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_arg = false;
    let mut quote: u8 = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            b'\'' => {
                if c == '\'' {
                    quote = 0;
                } else {
                    cur.push(c);
                }
            }
            b'"' => {
                if c == '"' {
                    quote = 0;
                } else if c == '\\' {
                    if let Some(&n) = chars.peek() {
                        if n == '"' || n == '\\' || n == '$' || n == '`' || n == '\n' {
                            chars.next();
                            cur.push(n);
                        } else {
                            cur.push('\\');
                        }
                    } else {
                        cur.push('\\');
                    }
                } else {
                    cur.push(c);
                }
            }
            _ => {
                if c == '\'' || c == '"' {
                    quote = c as u8;
                    in_arg = true;
                } else if c == '\\' {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                        in_arg = true;
                    }
                } else if c.is_ascii_whitespace() {
                    if in_arg {
                        args.push(cur.clone());
                        cur.clear();
                        in_arg = false;
                    }
                } else {
                    cur.push(c);
                    in_arg = true;
                }
            }
        }
    }
    if in_arg || quote != 0 {
        args.push(cur);
    }
    args
}

pub fn errno_message(e: FsError) -> &'static str {
    match e {
        FsError::NoDisk | FsError::NoPartition => "No such device",
        FsError::Io => "Input/output error",
        FsError::NotMounted | FsError::Unformatted => "No such device",
        FsError::ReadOnly => "Read-only file system",
        FsError::MediaChanged => "No medium found",
        FsError::NoSpace | FsError::DirectoryFull => "No space left on device",
        FsError::NotFound => "No such file or directory",
        FsError::InvalidName => "Invalid argument",
        FsError::NameTooLong | FsError::PathTooLong => "File name too long",
        FsError::AlreadyExists => "File exists",
        FsError::NotDirectory => "Not a directory",
        FsError::IsDirectory => "Is a directory",
        FsError::DirectoryNotEmpty => "Directory not empty",
        FsError::Busy => "Device or resource busy",
        FsError::InvalidMove => "Invalid argument",
        FsError::PermissionDenied => "Permission denied",
        FsError::Corrupt => "Structure needs cleaning",
    }
}

pub fn fs_error(cmd: &str, path: &str, e: FsError) {
    if path.is_empty() {
        kprintln!("{}: {}", cmd, errno_message(e));
    } else {
        kprintln!("{}: {}: {}", cmd, path, errno_message(e));
    }
}

pub fn usage(cmd: &str, msg: &str) {
    kprintln!("{}: {}", cmd, msg);
}

/// Read a whole file, printing a GNU-style diagnostic on failure.
pub fn read_file(cmd: &str, path: &str) -> Option<Vec<u8>> {
    if path == "-" {
        return Some(PIPE_INPUT.lock().clone().unwrap_or_default());
    }
    match rsfs::read_vec(path) {
        Ok(v) => Some(v),
        Err(e) => {
            fs_error(cmd, path, e);
            None
        }
    }
}

pub fn write_file(cmd: &str, path: &str, data: &[u8]) -> bool {
    match rsfs::write_file(path, data) {
        Ok(()) => true,
        Err(e) => {
            fs_error(cmd, path, e);
            false
        }
    }
}

/// Print arbitrary bytes to the console; invalid UTF-8 bytes outside the
/// printable ASCII range become '?' (matching the kernel's cat behaviour).
pub fn print_bytes(data: &[u8]) {
    let mut i = 0usize;
    while i < data.len() {
        match core::str::from_utf8(&data[i..]) {
            Ok(s) => {
                kprint!("{}", s);
                break;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    if let Ok(s) = core::str::from_utf8(&data[i..i + valid]) {
                        kprint!("{}", s);
                    }
                    i += valid;
                }
                let bad = e.error_len().unwrap_or(data.len() - i);
                for &b in &data[i..i + bad] {
                    if (0x20..0x7F).contains(&b) || b == b'\n' || b == b'\r' || b == b'\t' {
                        kprint!("{}", b as char);
                    } else {
                        kprint!("?");
                    }
                }
                i += bad;
            }
        }
    }
}

/// Parse a decimal integer with an optional K/M/G/T (1024-based) suffix.
pub fn parse_size(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if bytes[0] == b'+' {
        i = 1;
    }
    let start = i;
    let mut val: u64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        val = val.checked_mul(10)?.checked_add((bytes[i] - b'0') as u64)?;
        i += 1;
    }
    if i == start {
        return None;
    }
    let suffix = &s[i..];
    let mult: u64 = match suffix {
        "" | "B" => 1,
        "K" | "k" | "KiB" | "kiB" => 1024,
        "KB" | "kB" => 1000,
        "M" | "m" | "MiB" | "miB" => 1024 * 1024,
        "MB" | "mB" => 1_000_000,
        "G" | "g" | "GiB" | "giB" => 1024 * 1024 * 1024,
        "GB" | "gB" => 1_000_000_000,
        "T" | "t" | "TiB" => 1024u64 * 1024 * 1024 * 1024,
        "TB" => 1_000_000_000_000,
        _ => return None,
    };
    val.checked_mul(mult)
}

/// Human-readable size using 1024-based units (GNU `-h` style).
pub fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return bytes.to_string();
    }
    let units = ["B", "K", "M", "G", "T", "P", "E"];
    let mut div = 1u64;
    let mut u = 0usize;
    while u + 1 < units.len() && bytes >= div.saturating_mul(1024) {
        div = div.saturating_mul(1024);
        u += 1;
    }
    let whole = bytes / div;
    if whole < 10 {
        let tenths = (((bytes % div) as u128 * 10 + (div as u128 / 2)) / div as u128) as u64;
        if tenths >= 10 {
            format!("{}{}", whole + 1, units[u])
        } else {
            format!("{}.{}{}", whole, tenths, units[u])
        }
    } else {
        let rounded = (bytes as u128 + div as u128 / 2) / div as u128;
        format!("{}{}", rounded, units[u])
    }
}

pub fn basename_of(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { String::new() } else { "/".to_string() };
    }
    match trimmed.rfind('/') {
        Some(i) => trimmed[i + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

pub fn join_path(base: &str, name: &str) -> String {
    if base.is_empty() || base == "." {
        name.to_string()
    } else if base == "/" {
        format!("/{}", name)
    } else if base.ends_with('/') {
        format!("{}{}", base, name)
    } else {
        format!("{}/{}", base, name)
    }
}

/// Resolve `.`/`..` and relative paths lexically against the shell cwd.
pub fn lexical_abs(path: &str) -> Option<String> {
    let base = if path.starts_with('/') {
        String::new()
    } else {
        rsfs::cwd_path().ok()?
    };
    let mut parts: Vec<&str> = Vec::new();
    for comp in base.split('/').chain(path.split('/')) {
        match comp {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let mut s = String::new();
    for p in parts {
        s.push('/');
        s.push_str(p);
    }
    if s.is_empty() {
        s.push('/');
    }
    Some(s)
}

/// Format Unix-style permission bits as the 10-character `ls -l` string.
pub fn permission_string(mode: u16, is_dir: bool) -> String {
    let mut s = String::with_capacity(10);
    s.push(if is_dir { 'd' } else { '-' });
    for (idx, b) in [(mode >> 6) & 7, (mode >> 3) & 7, mode & 7].into_iter().enumerate() {
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        let (special, letter) = match idx { 0 => (0o4000, 's'), 1 => (0o2000, 's'), _ => (0o1000, 't') };
        let has_special = mode & special != 0;
        s.push(if has_special { if b & 1 != 0 { letter } else { letter.to_ascii_uppercase() } }
              else if b & 1 != 0 { 'x' } else { '-' });
    }
    s
}

pub fn info_time_string(info: &FileInfo) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        info.year, info.month, info.day, info.hour, info.minute, info.second
    )
}

pub fn info_to_datetime(info: &FileInfo) -> crate::rtc::DateTime {
    crate::rtc::DateTime {
        year: info.year,
        month: info.month,
        day: info.day,
        hour: info.hour,
        minute: info.minute,
        second: info.second,
    }
}

// ---------------------------------------------------------------------------
// date / calendar formatting
// ---------------------------------------------------------------------------

fn pad_num(out: &mut String, val: u64, width: usize, pad: char) {
    let digits = format!("{}", val);
    for _ in digits.len()..width {
        out.push(pad);
    }
    out.push_str(&digits);
}

fn append_date_format(out: &mut String, t: &crate::rtc::DateTime, fmt: &str) {
    const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const DAYS_LONG: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS_SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const MONTHS_LONG: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

    let bytes = fmt.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            let ch = fmt[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            out.push('%');
            break;
        }
        // Skip GNU flags/width/colons; the common C-locale specifiers do not
        // need them for this small OS.
        while i < bytes.len() && matches!(bytes[i], b'-' | b'_' | b'0' | b'^' | b'#' | b':') {
            i += 1;
        }
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let spec = bytes[i] as char;
        i += 1;
        let wd = crate::rtc::weekday(t) as usize;
        let mi = (t.month as usize).saturating_sub(1).min(11);
        match spec {
            '%' => out.push('%'),
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'Y' => pad_num(out, t.year as u64, 4, '0'),
            'y' => pad_num(out, (t.year % 100) as u64, 2, '0'),
            'C' => pad_num(out, (t.year / 100) as u64, 2, '0'),
            'm' => pad_num(out, t.month as u64, 2, '0'),
            'd' => pad_num(out, t.day as u64, 2, '0'),
            'e' => pad_num(out, t.day as u64, 2, ' '),
            'H' => pad_num(out, t.hour as u64, 2, '0'),
            'k' => pad_num(out, t.hour as u64, 2, ' '),
            'I' => {
                let h = if t.hour % 12 == 0 { 12 } else { t.hour % 12 };
                pad_num(out, h as u64, 2, '0');
            }
            'l' => {
                let h = if t.hour % 12 == 0 { 12 } else { t.hour % 12 };
                pad_num(out, h as u64, 2, ' ');
            }
            'M' => pad_num(out, t.minute as u64, 2, '0'),
            'S' => pad_num(out, t.second as u64, 2, '0'),
            'F' => {
                pad_num(out, t.year as u64, 4, '0'); out.push('-');
                pad_num(out, t.month as u64, 2, '0'); out.push('-');
                pad_num(out, t.day as u64, 2, '0');
            }
            'T' | 'X' => {
                pad_num(out, t.hour as u64, 2, '0'); out.push(':');
                pad_num(out, t.minute as u64, 2, '0'); out.push(':');
                pad_num(out, t.second as u64, 2, '0');
            }
            'R' => {
                pad_num(out, t.hour as u64, 2, '0'); out.push(':');
                pad_num(out, t.minute as u64, 2, '0');
            }
            'D' | 'x' => {
                pad_num(out, t.month as u64, 2, '0'); out.push('/');
                pad_num(out, t.day as u64, 2, '0'); out.push('/');
                pad_num(out, (t.year % 100) as u64, 2, '0');
            }
            'r' => {
                let h = if t.hour % 12 == 0 { 12 } else { t.hour % 12 };
                pad_num(out, h as u64, 2, '0'); out.push(':');
                pad_num(out, t.minute as u64, 2, '0'); out.push(':');
                pad_num(out, t.second as u64, 2, '0');
                out.push_str(if t.hour < 12 { " AM" } else { " PM" });
            }
            'j' => pad_num(out, crate::rtc::day_of_year(t) as u64, 3, '0'),
            'u' => out.push_str(&format!("{}", if wd == 0 { 7 } else { wd })),
            'w' => out.push_str(&format!("{}", wd)),
            'a' => out.push_str(DAYS_SHORT[wd]),
            'A' => out.push_str(DAYS_LONG[wd]),
            'b' | 'h' => out.push_str(MONTHS_SHORT[mi]),
            'B' => out.push_str(MONTHS_LONG[mi]),
            'p' => out.push_str(if t.hour < 12 { "AM" } else { "PM" }),
            'P' => out.push_str(if t.hour < 12 { "am" } else { "pm" }),
            's' => out.push_str(&format!("{}", crate::rtc::to_unix(t))),
            'z' => out.push_str("+0000"),
            'Z' => out.push_str("UTC"),
            'N' => out.push_str("000000000"),
            'c' => {
                out.push_str(&format!(
                    "{} {} {:2} {:02}:{:02}:{:02} UTC {:04}",
                    DAYS_SHORT[wd], MONTHS_SHORT[mi], t.day, t.hour, t.minute, t.second, t.year
                ));
            }
            '+' => {
                out.push_str(&format!(
                    "{} {} {:2} {:02}:{:02}:{:02} UTC {:04}",
                    DAYS_SHORT[wd], MONTHS_SHORT[mi], t.day, t.hour, t.minute, t.second, t.year
                ));
            }
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
}

pub fn format_date(t: &crate::rtc::DateTime, fmt: &str) -> String {
    let mut out = String::new();
    append_date_format(&mut out, t, fmt);
    out
}

/// `settime` helper shared with the shell: set the displayed OS clock.
pub fn set_clock_command(spec: &str) {
    let spec = spec.trim();
    if spec.is_empty() {
        kprintln!("usage: settime YYYY-MM-DD HH:MM:SS | HH:MM:SS");
        return;
    }
    let Some(t) = parse_time_spec(spec) else {
        kprintln!("date: invalid date '{}'", spec);
        return;
    };
    if crate::rtc::set(t) {
        kprintln!(
            "clock set: {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
    } else {
        kprintln!("date: cannot set date: failed to set the RTC clock");
    }
}

fn parse_ymd(s: &str) -> Option<(u16, u8, u8)> {
    let mut it = s.split('-');
    let y = it.next()?.parse::<u16>().ok()?;
    let m = it.next()?.parse::<u8>().ok()?;
    let d = it.next()?.parse::<u8>().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((y, m, d))
}

fn parse_hms(s: &str) -> Option<(u8, u8, u8)> {
    let mut it = s.split(':');
    let h = it.next()?.parse::<u8>().ok()?;
    let m = it.next()?.parse::<u8>().ok()?;
    let sec = it.next()?.parse::<u8>().ok()?;
    if it.next().is_some() || h > 23 || m > 59 || sec > 59 {
        return None;
    }
    Some((h, m, sec))
}

pub fn parse_time_spec(spec: &str) -> Option<crate::rtc::DateTime> {
    let mut it = spec.split_whitespace();
    let first = it.next()?;
    let second = it.next();
    if it.next().is_some() {
        return None;
    }
    if let Some(ts) = second {
        let (year, month, day) = parse_ymd(first)?;
        let (hour, minute, second) = parse_hms(ts)?;
        let t = crate::rtc::DateTime { year, month, day, hour, minute, second };
        if crate::rtc::valid(&t) { Some(t) } else { None }
    } else {
        let (hour, minute, second) = parse_hms(first)?;
        let now = crate::rtc::now()?;
        Some(crate::rtc::DateTime {
            year: now.year, month: now.month, day: now.day, hour, minute, second,
        })
    }
}

pub fn cmd_date(rest: &str) -> () {
    let args = split_args(rest);
    let mut utc = false;
    let mut fmt: Option<String> = None;
    let mut set_spec: Option<String> = None;
    let mut date_spec: Option<String> = None;
    let mut rfc = false;
    let mut iso: Option<usize> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "-u" || a == "--utc" || a == "--universal" {
            utc = true;
        } else if a == "-R" || a == "--rfc-2822" {
            rfc = true;
        } else if a == "-I" || a == "--iso-8601" {
            iso = Some(0);
        } else if let Some(p) = a.strip_prefix("-I") {
            if p.chars().all(|c| c == 's' || c == 'm') {
                iso = Some(if p == "s" { 0 } else if p == "m" { 1 } else { 2 });
            } else {
                usage("date", "invalid argument");
                return;
            }
        } else if a == "-s" || a == "--set" {
            i += 1;
            if i >= args.len() {
                usage("date", "option requires an argument -- 's'");
                return;
            }
            set_spec = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--set=") {
            set_spec = Some(v.to_string());
        } else if a == "-d" || a == "--date" {
            i += 1;
            if i >= args.len() {
                usage("date", "option requires an argument -- 'd'");
                return;
            }
            date_spec = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--date=") {
            date_spec = Some(v.to_string());
        } else if a == "set" && args.len() >= i + 2 {
            // RustOS extension kept for backwards compatibility:
            // date set YYYY-MM-DD HH:MM:SS
            set_spec = Some(format!("{} {}", args[i + 1], args.get(i + 2).map(|s| s.as_str()).unwrap_or("")));
            i = args.len();
            continue;
        } else if let Some(f) = a.strip_prefix('+') {
            fmt = Some(f.to_string());
        } else {
            usage("date", &format!("invalid date '{}'", a));
            return;
        }
        i += 1;
    }
    let _ = utc;
    if let Some(spec) = set_spec {
        set_clock_command(&spec);
        return;
    }
    let t = if let Some(ds) = date_spec {
        if ds == "now" || ds == "today" {
            match crate::rtc::now() {
                Some(t) => t,
                None => { usage("date", "RTC read failed"); return; }
            }
        } else if let Some(ep) = ds.strip_prefix('@') {
            let secs: i64 = match ep.parse() {
                Ok(v) => v,
                Err(_) => { usage("date", &format!("invalid date '{}'", ds)); return; }
            };
            match crate::rtc::from_unix(secs) {
                Some(t) => t,
                None => { usage("date", &format!("invalid date '{}'", ds)); return; }
            }
        } else if let Some(t) = parse_time_spec(&ds) {
            t
        } else if let Some((year, month, day)) = parse_ymd(&ds) {
            let t = crate::rtc::DateTime { year, month, day, hour: 0, minute: 0, second: 0 };
            if !crate::rtc::valid(&t) {
                usage("date", &format!("invalid date '{}'", ds));
                return;
            }
            t
        } else {
            usage("date", &format!("invalid date '{}'", ds));
            return;
        }
    } else {
        match crate::rtc::now() {
            Some(t) => t,
            None => { usage("date", "RTC read failed"); return; }
        }
    };
    if let Some(f) = fmt {
        kprintln!("{}", format_date(&t, &f));
    } else if rfc {
        kprintln!("{}", format_date(&t, "%a, %d %b %Y %H:%M:%S +0000"));
    } else if let Some(prec) = iso {
        let f = match prec {
            0 => "%Y-%m-%d",
            1 => "%Y-%m-%dT%H:%M:%S+00:00",
            _ => "%Y-%m-%dT%H:%M:%S.%N+00:00",
        };
        kprintln!("{}", format_date(&t, f));
    } else {
        kprintln!("{}", format_date(&t, "%a %b %e %H:%M:%S UTC %Y"));
    }
}

// ---------------------------------------------------------------------------
// echo / printf
// ---------------------------------------------------------------------------

fn decode_escape(bytes: &[u8], i: &mut usize) -> Option<u8> {
    if *i >= bytes.len() {
        return Some(b'\\');
    }
    let c = bytes[*i];
    *i += 1;
    Some(match c {
        b'a' => 0x07,
        b'b' => 0x08,
        b'e' | b'E' => 0x1B,
        b'f' => 0x0C,
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'v' => 0x0B,
        b'\\' => b'\\',
        b'x' => {
            let mut v = 0u8;
            let mut n = 0;
            while n < 2 && *i < bytes.len() {
                let h = bytes[*i];
                let d = match h {
                    b'0'..=b'9' => h - b'0',
                    b'a'..=b'f' => h - b'a' + 10,
                    b'A'..=b'F' => h - b'A' + 10,
                    _ => break,
                };
                v = v.wrapping_mul(16).wrapping_add(d);
                *i += 1;
                n += 1;
            }
            if n == 0 { b'x' } else { v }
        }
        b'0'..=b'7' => {
            let mut v = c - b'0';
            let mut n = 1;
            while n < 3 && *i < bytes.len() && (b'0'..=b'7').contains(&bytes[*i]) {
                v = v.wrapping_mul(8).wrapping_add(bytes[*i] - b'0');
                *i += 1;
                n += 1;
            }
            v
        }
        other => return Some(other),
    })
}

/// Expand backslash escapes; stops at `\c` when `stop` is true.
fn expand_escapes(s: &str, stop: &mut bool) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i >= bytes.len() {
                out.push(b'\\');
                break;
            }
            if bytes[i] == b'c' {
                *stop = true;
                break;
            }
            if let Some(b) = decode_escape(bytes, &mut i) {
                out.push(b);
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn cmd_echo(rest: &str) -> () {
    let args = split_args(rest);
    let mut newline = true;
    let mut escapes = false;
    let mut idx = 0usize;
    while idx < args.len() {
        let a = &args[idx];
        if a.len() >= 2 && a.starts_with('-') && a[1..].chars().all(|c| matches!(c, 'n' | 'e' | 'E')) {
            for c in a[1..].chars() {
                match c {
                    'n' => newline = false,
                    'e' => escapes = true,
                    'E' => escapes = false,
                    _ => {}
                }
            }
            idx += 1;
        } else {
            break;
        }
    }
    let joined = args[idx..].join(" ");
    let mut stop = false;
    let bytes = if escapes {
        expand_escapes(&joined, &mut stop)
    } else {
        joined.as_bytes().to_vec()
    };
    print_bytes(&bytes);
    if newline && !stop {
        kprintln!();
    }
}

fn cmd_env(cmd: &str, rest: &str) {
    const VARS: [(&str, &str); 5] = [
        ("HOME", "/"), ("USER", "root"), ("LOGNAME", "root"),
        ("SHELL", "/bin/sh"), ("TERM", "rustos"),
    ];
    let args = split_args(rest);
    if cmd == "printenv" {
        let nul = args.iter().any(|a| a == "-0" || a == "--null");
        let names: Vec<&str> = args.iter().filter(|a| a.as_str() != "-0" && a.as_str() != "--null").map(|s| s.as_str()).collect();
        if names.is_empty() {
            for (name, value) in VARS { kprint!("{}={}{}", name, value, if nul { "\0" } else { "\n" }); }
        } else {
            for wanted in names {
                if let Some((_, value)) = VARS.iter().find(|(name, _)| *name == wanted) {
                    kprint!("{}{}", value, if nul { "\0" } else { "\n" });
                }
            }
        }
    } else if args.is_empty() || args.iter().any(|a| a == "-0" || a == "--null") {
        let nul = args.iter().any(|a| a == "-0" || a == "--null");
        for (name, value) in VARS {
            kprint!("{}={}{}", name, value, if nul { "\0" } else { "\n" });
        }
    } else {
        usage("env", "environment variables and command execution are not supported");
    }
}

fn cmd_test(cmd: &str, rest: &str) {
    let mut args = split_args(rest);
    if cmd == "[" {
        if args.last().map(|s| s.as_str()) != Some("]") {
            usage("[", "missing ']'");
            return;
        }
        args.pop();
    }
    let _result = match args.as_slice() {
        [] => false,
        [s] => !s.is_empty(),
        [op, s] if op == "!" => s.is_empty(),
        [op, s] if op == "-n" => !s.is_empty(),
        [op, s] if op == "-z" => s.is_empty(),
        [op, path] if ["-e", "-f", "-d"].contains(&op.as_str()) => {
            match rsfs::stat(path) {
                Ok((info, _)) => op == "-e" || (op == "-d" && info.is_dir) || (op == "-f" && !info.is_dir),
                Err(_) => false,
            }
        }
        [a, op, b] if op == "=" || op == "==" => a == b,
        [a, op, b] if op == "!=" => a != b,
        [a, op, b] => match (a.parse::<i64>(), b.parse::<i64>()) {
            (Ok(x), Ok(y)) => match op.as_str() {
                "-eq" => x == y, "-ne" => x != y, "-lt" => x < y,
                "-le" => x <= y, "-gt" => x > y, "-ge" => x >= y, _ => false,
            },
            _ => false,
        },
        _ => false,
    };
    let _ = _result;
}

fn cmd_dd(rest: &str) {
    let mut input = "-".to_string();
    let mut output: Option<String> = None;
    let mut block = 512usize;
    let mut count: Option<usize> = None;
    let mut skip = 0usize;
    for arg in split_args(rest) {
        if let Some(v) = arg.strip_prefix("if=") { input = v.to_string(); }
        else if let Some(v) = arg.strip_prefix("of=") { output = Some(v.to_string()); }
        else if let Some(v) = arg.strip_prefix("bs=") {
            block = parse_size(v).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        } else if let Some(v) = arg.strip_prefix("count=") { count = v.parse().ok(); }
        else if let Some(v) = arg.strip_prefix("skip=") { skip = v.parse().unwrap_or(usize::MAX); }
        else if arg == "status=none" { }
        else { usage("dd", "supported operands: if=FILE of=FILE bs=SIZE count=N skip=N"); return; }
    }
    if block == 0 || skip == usize::MAX {
        usage("dd", "invalid block size or skip count");
        return;
    }
    let Some(data) = read_file("dd", &input) else { return; };
    let start = skip.saturating_mul(block).min(data.len());
    let requested = count.map(|n| n.saturating_mul(block)).unwrap_or(usize::MAX);
    let end = start.saturating_add(requested).min(data.len());
    let slice = &data[start..end];
    if let Some(path) = output {
        write_file("dd", &path, slice);
    } else {
        print_bytes(slice);
    }
}

fn parse_int_arg(s: &str) -> (i64, u64, bool) {
    let t = s.trim_start();
    if t.is_empty() {
        return (0, 0, false);
    }
    let (neg, body) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r)
    } else {
        (false, t)
    };
    let b = body.as_bytes();
    let mut base = 10u64;
    let mut i = 0usize;
    if b.len() >= 2 && b[0] == b'0' && (b[1] == b'x' || b[1] == b'X') {
        base = 16;
        i = 2;
    } else if b.first() == Some(&b'0') && b.len() > 1 {
        base = 8;
        i = 1;
    }
    let start = i;
    let mut u: u64 = 0;
    let mut any = false;
    while i < b.len() {
        let d = match b[i] {
            b'0'..=b'9' => (b[i] - b'0') as u64,
            b'a'..=b'f' => (b[i] - b'a' + 10) as u64,
            b'A'..=b'F' => (b[i] - b'A' + 10) as u64,
            b'\'' => { i += 1; continue; }
            _ => break,
        };
        if d >= base {
            break;
        }
        u = u.wrapping_mul(base).wrapping_add(d);
        any = true;
        i += 1;
    }
    if i == start && base == 8 {
        // A lone "0" is zero.
        return (0, 0, true);
    }
    if !any {
        return (0, 0, false);
    }
    let signed = if neg { (u as i64).wrapping_neg() } else { u as i64 };
    (signed, if neg { u.wrapping_neg() } else { u }, true)
}

fn pad_out(out: &mut String, s: &str, width: usize, left: bool, pad: char) {
    let char_count = s.chars().count();
    if left {
        out.push_str(s);
        for _ in char_count..width {
            out.push(' ');
        }
    } else {
        for _ in char_count..width {
            out.push(pad);
        }
        out.push_str(s);
    }
}

fn format_signed(v: i64, flags: &str, width: usize, prec: Option<usize>, base: u32, upper: bool) -> String {
    let neg = v < 0;
    let mag = if neg { (v as i128).unsigned_abs() as u64 } else { v as u64 };
    let mut digits = if base == 8 {
        format!("{:o}", mag)
    } else if base == 16 {
        if upper { format!("{:X}", mag) } else { format!("{:x}", mag) }
    } else {
        format!("{}", mag)
    };
    if let Some(p) = prec {
        if p == 0 && mag == 0 {
            digits.clear();
        }
        while digits.len() < p {
            digits.insert(0, '0');
        }
    }
    let mut prefix = String::new();
    if neg {
        prefix.push('-');
    } else if flags.contains('+') {
        prefix.push('+');
    } else if flags.contains(' ') {
        prefix.push(' ');
    }
    if base == 16 && flags.contains('#') && mag != 0 {
        prefix.push_str(if upper { "0X" } else { "0x" });
    }
    let zero = flags.contains('0') && !flags.contains('-') && prec.is_none();
    let total = prefix.chars().count() + digits.chars().count();
    let mut out = String::new();
    if !flags.contains('-') && !zero {
        for _ in total..width { out.push(' '); }
    }
    out.push_str(&prefix);
    if !flags.contains('-') && zero {
        for _ in total..width { out.push('0'); }
    }
    out.push_str(&digits);
    if flags.contains('-') {
        for _ in total..width { out.push(' '); }
    }
    out
}

fn format_unsigned(v: u64, flags: &str, width: usize, prec: Option<usize>, base: u32, upper: bool) -> String {
    let mut digits = if base == 8 {
        format!("{:o}", v)
    } else if base == 16 {
        if upper { format!("{:X}", v) } else { format!("{:x}", v) }
    } else {
        format!("{}", v)
    };
    if let Some(p) = prec {
        if p == 0 && v == 0 {
            digits.clear();
        }
        while digits.len() < p {
            digits.insert(0, '0');
        }
    }
    let mut prefix = String::new();
    if flags.contains('+') {
        prefix.push('+');
    } else if flags.contains(' ') {
        prefix.push(' ');
    }
    if base == 16 && flags.contains('#') && v != 0 {
        prefix.push_str(if upper { "0X" } else { "0x" });
    }
    if base == 8 && flags.contains('#') && !digits.starts_with('0') {
        digits.insert(0, '0');
    }
    let zero = flags.contains('0') && !flags.contains('-') && prec.is_none();
    let total = prefix.chars().count() + digits.chars().count();
    let mut out = String::new();
    if !flags.contains('-') && !zero {
        for _ in total..width { out.push(' '); }
    }
    out.push_str(&prefix);
    if !flags.contains('-') && zero {
        for _ in total..width { out.push('0'); }
    }
    out.push_str(&digits);
    if flags.contains('-') {
        for _ in total..width { out.push(' '); }
    }
    out
}

fn cmd_printf(rest: &str) -> () {
    let args = split_args(rest);
    if args.is_empty() {
        usage("printf", "missing operand");
        return;
    }
    let fmt_str = args[0].clone();
    let fmt = fmt_str.as_bytes();
    let mut argi = 1usize;
    loop {
        let before = argi;
        let mut out = String::new();
        let mut i = 0usize;
        let mut stop = false;
        while i < fmt.len() {
            let c = fmt[i];
            if c == b'\\' {
                i += 1;
                if i >= fmt.len() {
                    out.push('\\');
                    break;
                }
                if fmt[i] == b'c' {
                    stop = true;
                    break;
                }
                if let Some(b) = decode_escape(fmt, &mut i) {
                    if b == 0 {
                        out.push('?');
                    } else {
                        out.push(b as char);
                    }
                }
                continue;
            }
            if c != b'%' {
                if c < 0x80 {
                    out.push(c as char);
                    i += 1;
                } else {
                    let ch = fmt_str[i..].chars().next().unwrap_or('?');
                    out.push(ch);
                    i += ch.len_utf8();
                }
                continue;
            }
            i += 1;
            if i >= fmt.len() {
                out.push('%');
                break;
            }
            if fmt[i] == b'%' {
                out.push('%');
                i += 1;
                continue;
            }
            let mut flags = String::new();
            while i < fmt.len() && matches!(fmt[i], b'-' | b'+' | b' ' | b'#' | b'0') {
                flags.push(fmt[i] as char);
                i += 1;
            }
            let mut width = 0usize;
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                width = width.saturating_mul(10).saturating_add((fmt[i] - b'0') as usize);
                i += 1;
            }
            let mut prec: Option<usize> = None;
            if i < fmt.len() && fmt[i] == b'.' {
                i += 1;
                let mut p = 0usize;
                while i < fmt.len() && fmt[i].is_ascii_digit() {
                    p = p.saturating_mul(10).saturating_add((fmt[i] - b'0') as usize);
                    i += 1;
                }
                prec = Some(p);
            }
            if i >= fmt.len() {
                break;
            }
            let spec = fmt[i] as char;
            i += 1;
            let arg = args.get(argi).map(|s| s.as_str());
            if arg.is_some() {
                argi += 1;
            }
            let arg = arg.unwrap_or("");
            match spec {
                's' | 'b' => {
                    let val = if spec == 'b' {
                        let mut stop_arg = false;
                        let bytes = expand_escapes(arg, &mut stop_arg);
                        if stop_arg {
                            stop = true;
                        }
                        let mut s = String::new();
                        for b in bytes {
                            if b != 0 { s.push(b as char); }
                        }
                        s
                    } else {
                        arg.to_string()
                    };
                    let mut val = val;
                    if let Some(p) = prec {
                        if val.chars().count() > p {
                            val = val.chars().take(p).collect();
                        }
                    }
                    pad_out(&mut out, &val, width, flags.contains('-'), ' ');
                }
                'c' => {
                    let val = arg.chars().next().map(|c| c.to_string()).unwrap_or_default();
                    let w = if width == 0 { 1 } else { width };
                    pad_out(&mut out, &val, w, flags.contains('-'), ' ');
                }
                'd' | 'i' => {
                    let (v, _, _) = parse_int_arg(arg);
                    out.push_str(&format_signed(v, &flags, width, prec, 10, false));
                }
                'u' => {
                    let (_, v, _) = parse_int_arg(arg);
                    out.push_str(&format_unsigned(v, &flags, width, prec, 10, false));
                }
                'o' => {
                    let (_, v, _) = parse_int_arg(arg);
                    out.push_str(&format_unsigned(v, &flags, width, prec, 8, false));
                }
                'x' | 'X' => {
                    let (_, v, _) = parse_int_arg(arg);
                    out.push_str(&format_unsigned(v, &flags, width, prec, 16, spec == 'X'));
                }
                'f' | 'F' => {
                    let v: f64 = arg.trim().parse().unwrap_or(0.0);
                    let p = prec.unwrap_or(6);
                    let mut s = format!("{:.*}", p, v);
                    if !s.contains('.') && (p > 0 || flags.contains('#')) {
                        if flags.contains('#') && p == 0 { s.push('.'); }
                    }
                    if v >= 0.0 && flags.contains('+') { s.insert(0, '+'); }
                    pad_out(&mut out, &s, width, flags.contains('-'), if flags.contains('0') { '0' } else { ' ' });
                }
                other => {
                    out.push('%');
                    out.push(other);
                }
            }
        }
        kprint!("{}", out);
        if stop || argi >= args.len() || argi == before {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// simple utility commands
// ---------------------------------------------------------------------------

fn cmd_factor(rest: &str) -> () {
    let args = split_args(rest);
    if args.is_empty() {
        usage("factor", "missing operand");
        return;
    }
    for a in args {
        let n: u64 = match a.parse() {
            Ok(v) if v > 0 => v,
            _ => {
                kprintln!("factor: '{}' is not a positive integer", a);
                continue;
            }
        };
        let mut x = n;
        let mut out = String::new();
        while x % 2 == 0 {
            out.push_str(" 2");
            x /= 2;
        }
        let mut d = 3u64;
        while d <= x / d {
            while x % d == 0 {
                let _ = write!(out, " {}", d);
                x /= d;
            }
            d += 2;
        }
        if x > 1 {
            let _ = write!(out, " {}", x);
        }
        kprintln!("{}:{}", n, out);
    }
}

fn cmd_seq(rest: &str) -> () {
    let args = split_args(rest);
    let mut sep = "\n".to_string();
    let mut equal_width = false;
    let mut nums: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "-s" || a == "--separator" {
            i += 1;
            if i >= args.len() {
                usage("seq", "option requires an argument -- 's'");
                return;
            }
            sep = args[i].clone();
        } else if a.starts_with("-s") && a.len() > 2 {
            sep = a[2..].to_string();
        } else if let Some(v) = a.strip_prefix("--separator=") {
            sep = v.to_string();
        } else if a == "-w" || a == "--equal-width" {
            equal_width = true;
        } else if a == "--" {
            nums.extend_from_slice(&args[i + 1..]);
            break;
        } else {
            nums.push(a.clone());
        }
        i += 1;
    }
    if nums.is_empty() || nums.len() > 3 {
        usage("seq", "missing operand or too many arguments");
        return;
    }
    let parse = |s: &str| -> Option<i64> { s.parse().ok() };
    let (first, step, last) = match nums.len() {
        1 => (1, 1, match parse(&nums[0]) { Some(v) => v, None => { usage("seq", &format!("invalid number: '{}'", nums[0])); return; } }),
        2 => (match parse(&nums[0]) { Some(v) => v, None => { usage("seq", &format!("invalid number: '{}'", nums[0])); return; } }, 1,
              match parse(&nums[1]) { Some(v) => v, None => { usage("seq", &format!("invalid number: '{}'", nums[1])); return; } }),
        _ => (
            match parse(&nums[0]) { Some(v) => v, None => { usage("seq", &format!("invalid number: '{}'", nums[0])); return; } },
            match parse(&nums[1]) { Some(v) if v != 0 => v, _ => { usage("seq", "invalid zero or non-numeric increment"); return; } },
            match parse(&nums[2]) { Some(v) => v, None => { usage("seq", &format!("invalid number: '{}'", nums[2])); return; } },
        ),
    };
    let mut vals = Vec::new();
    let mut cur = first;
    let mut guard = 0usize;
    while (step > 0 && cur <= last) || (step < 0 && cur >= last) {
        vals.push(cur);
        match cur.checked_add(step) {
            Some(v) => cur = v,
            None => break,
        }
        guard += 1;
        if guard > 1_000_000 {
            usage("seq", "output too long");
            return;
        }
    }
    if vals.is_empty() {
        return;
    }
    let width = if equal_width {
        let mut w = 0usize;
        for &v in &vals {
            let n = format!("{}", v).trim_start_matches('-').len();
            if n > w { w = n; }
        }
        w
    } else { 0 };
    let mut out = String::new();
    for (idx, v) in vals.iter().enumerate() {
        if idx > 0 { out.push_str(&sep); }
        if equal_width {
            let raw = format!("{}", v);
            if *v < 0 {
                out.push('-');
                for _ in raw.len() - 1..width { out.push('0'); }
                out.push_str(&raw[1..]);
            } else {
                for _ in raw.len()..width { out.push('0'); }
                out.push_str(&raw);
            }
        } else {
            let _ = write!(out, "{}", v);
        }
    }
    kprintln!("{}", out);
}

fn ex_tokens(rest: &str) -> Vec<String> {
    split_args(rest)
}

struct ExprParser<'a> {
    toks: &'a [String],
    pos: usize,
    err: bool,
}

impl<'a> ExprParser<'a> {
    fn peek(&self) -> Option<&str> { self.toks.get(self.pos).map(|s| s.as_str()) }
    fn next(&mut self) -> Option<String> {
        let v = self.toks.get(self.pos).cloned();
        if v.is_some() { self.pos += 1; }
        v
    }
    fn parse_i(&mut self) -> i64 {
        match self.next() {
            Some(t) if t == "(" => {
                let v = self.parse_or();
                if self.next().as_deref() != Some(")") { self.err = true; }
                v
            }
            Some(t) => t.parse().unwrap_or_else(|_| { self.err = true; 0 }),
            None => { self.err = true; 0 }
        }
    }
    fn parse_or(&mut self) -> i64 {
        let mut v = self.parse_and();
        while self.peek() == Some("|") {
            self.pos += 1;
            let r = self.parse_and();
            v = if v != 0 { v } else if r != 0 { r } else { 0 };
        }
        v
    }
    fn parse_and(&mut self) -> i64 {
        let mut v = self.parse_cmp();
        while self.peek() == Some("&") {
            self.pos += 1;
            let r = self.parse_cmp();
            v = if v != 0 && r != 0 { v } else { 0 };
        }
        v
    }
    fn parse_cmp(&mut self) -> i64 {
        let mut v = self.parse_add();
        loop {
            let op = match self.peek() { Some(op @ ("=" | "==" | "!=" | "<" | "<=" | ">" | ">=")) => op.to_string(), _ => break };
            self.pos += 1;
            let r = self.parse_add();
            v = match op.as_str() {
                "=" | "==" => (v == r) as i64,
                "!=" => (v != r) as i64,
                "<" => (v < r) as i64,
                "<=" => (v <= r) as i64,
                ">" => (v > r) as i64,
                ">=" => (v >= r) as i64,
                _ => 0,
            };
        }
        v
    }
    fn parse_add(&mut self) -> i64 {
        let mut v = self.parse_mul();
        loop {
            let op = match self.peek() { Some(op @ ("+" | "-")) => op.to_string(), _ => break };
            self.pos += 1;
            let r = self.parse_mul();
            v = if op == "+" { v.wrapping_add(r) } else { v.wrapping_sub(r) };
        }
        v
    }
    fn parse_mul(&mut self) -> i64 {
        let mut v = self.parse_i();
        loop {
            let op = match self.peek() { Some(op @ ("*" | "/" | "%")) => op.to_string(), _ => break };
            self.pos += 1;
            let r = self.parse_i();
            v = match op.as_str() {
                "*" => v.wrapping_mul(r),
                "/" => if r == 0 { self.err = true; 0 } else { v / r },
                "%" => if r == 0 { self.err = true; 0 } else { v % r },
                _ => 0,
            };
        }
        v
    }
}

fn cmd_expr(rest: &str) -> () {
    let toks = ex_tokens(rest);
    if toks.is_empty() {
        usage("expr", "missing operand");
        return;
    }
    // String operations that the integer parser does not handle.
    if toks.len() == 1 {
        if let Ok(v) = toks[0].parse::<i64>() {
            kprintln!("{}", v);
        } else {
            kprintln!("{}", toks[0]);
        }
        return;
    }
    if toks.len() == 2 && toks[0] == "length" {
        kprintln!("{}", toks[1].chars().count());
        return;
    }
    if toks.len() == 3 && toks[0] == "index" {
        let n = toks[1].chars().count();
        let pos = toks[1].chars().position(|c| toks[2].contains(c));
        kprintln!("{}", pos.map(|i| i + 1).unwrap_or(0));
        let _ = n;
        return;
    }
    if toks.len() == 3 && toks[1] == ":" {
        let pat = toks[2].strip_prefix('^').unwrap_or(&toks[2]);
        let len = text::regex_prefix_len(toks[0].as_bytes(), pat.as_bytes()).unwrap_or(0);
        kprintln!("{}", len);
        return;
    }
    if toks.len() == 3 && matches!(toks[1].as_str(), "=" | "==" | "!=" | "<" | "<=" | ">" | ">=") {
        let numeric = toks[0].parse::<i64>().ok().zip(toks[2].parse::<i64>().ok());
        if let Some((a, b)) = numeric {
            let r = match toks[1].as_str() {
                "=" | "==" => a == b, "!=" => a != b,
                "<" => a < b, "<=" => a <= b, ">" => a > b, ">=" => a >= b,
                _ => false,
            };
            kprintln!("{}", r as i32);
            return;
        }
        let a = &toks[0];
        let b = &toks[2];
        let r = match toks[1].as_str() {
            "=" | "==" => a == b, "!=" => a != b,
            "<" => a < b, "<=" => a <= b, ">" => a > b, ">=" => a >= b,
            _ => false,
        };
        kprintln!("{}", r as i32);
        return;
    }
    let mut p = ExprParser { toks: &toks, pos: 0, err: false };
    let v = p.parse_or();
    if p.err || p.pos != toks.len() {
        usage("expr", "syntax error");
        return;
    }
    kprintln!("{}", v);
}

fn cmd_id(rest: &str) -> () {
    let args = split_args(rest);
    let mut only_u = false;
    let mut only_g = false;
    let mut only_groups = false;
    let mut name = false;
    let mut target: Option<String> = None;
    for a in &args {
        match a.as_str() {
            "-u" => only_u = true,
            "-g" => only_g = true,
            "-G" => only_groups = true,
            "-n" => name = true,
            "-un" | "-nu" => { only_u = true; name = true; }
            "-gn" | "-ng" => { only_g = true; name = true; }
            "-Gn" | "-nG" => { only_groups = true; name = true; }
            "-a" => { only_u = false; only_g = false; only_groups = false; }
            _ if !a.starts_with('-') && target.is_none() => target = Some(a.clone()),
            _ => { usage("id", &format!("extra operand '{}'", a)); return; }
        }
    }
    let account = if let Some(user) = target {
        match crate::users::account_by_name(&user) {
            Some(a) => a,
            None => { kprintln!("id: '{}': no such user", user); return; }
        }
    } else {
        crate::users::account_by_uid(crate::users::current_uid()).unwrap_or(crate::users::Account {
            name: "root".to_string(), uid: 0, gid: 0, salt: 0, password_hash: String::new()
        })
    };
    if only_u {
        if name { kprintln!("{}", account.name); } else { kprintln!("{}", account.uid); }
    } else if only_g {
        if name { kprintln!("{}", crate::users::account_by_uid(account.gid).map(|a| a.name).unwrap_or_else(|| format!("{}", account.gid))); }
        else { kprintln!("{}", account.gid); }
    } else if only_groups {
        if name { kprintln!("{}", crate::users::account_by_uid(account.gid).map(|a| a.name).unwrap_or_else(|| format!("{}", account.gid))); }
        else { kprintln!("{}", account.gid); }
    } else {
        let group = crate::users::account_by_uid(account.gid).map(|a| a.name).unwrap_or_else(|| format!("{}", account.gid));
        kprintln!("uid={}({}) gid={}({}) groups={}({})", account.uid, account.name, account.gid, group, account.gid, group);
    }
}

fn cmd_groups(rest: &str) {
    let args = split_args(rest);
    if args.len() > 1 { usage("groups", "too many arguments"); return; }
    let account = if let Some(name) = args.first() {
        match crate::users::account_by_name(name) { Some(a) => a, None => { kprintln!("groups: '{}': no such user", name); return; } }
    } else {
        match crate::users::account_by_uid(crate::users::current_uid()) { Some(a) => a, None => { kprintln!("root"); return; } }
    };
    if account.gid == account.uid { kprintln!("{}", account.name); }
    else { kprintln!("{}", account.gid); }
}

fn cmd_useradd(rest: &str) {
    let args = split_args(rest);
    let mut uid = None;
    let mut gid = None;
    let mut create_home = false;
    let mut name = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--help" { kprintln!("Usage: useradd [-m] [-u UID] [-g GID] USER"); return; }
        if a == "-m" || a == "--create-home" { create_home = true; }
        else if a == "-M" || a == "--no-create-home" { create_home = false; }
        else if a == "-u" || a == "--uid" || a == "-g" || a == "--gid" {
            i += 1;
            if i >= args.len() { usage("useradd", "option requires an argument"); return; }
            let Ok(id) = args[i].parse::<u32>() else { kprintln!("useradd: invalid ID: '{}'", args[i]); return; };
            if a == "-u" || a == "--uid" { uid = Some(id); } else { gid = Some(id); }
        } else if let Some(v) = a.strip_prefix("--uid=") { uid = v.parse().ok(); }
        else if let Some(v) = a.strip_prefix("--gid=") { gid = v.parse().ok(); }
        else if a.starts_with('-') { usage("useradd", &format!("invalid option '{}'", a)); return; }
        else if name.is_none() { name = Some(a.clone()); }
        else { usage("useradd", &format!("extra operand '{}'", a)); return; }
        i += 1;
    }
    let Some(name) = name else { usage("useradd", "missing username"); return; };
    match crate::users::add(&name, uid, gid, create_home) {
        Ok(a) => kprintln!("useradd: added user '{}' (uid={}, gid={}){}", a.name, a.uid, a.gid, if create_home { format!(" with home /home/{}", a.name) } else { String::new() }),
        Err(e) => kprintln!("useradd: {}", e),
    }
}

fn cmd_passwd(rest: &str) {
    let args = split_args(rest);
    if args.iter().any(|a| a == "--help") {
        kprintln!("Usage: passwd [USER]");
        kprintln!("  Change the current account password; root may name another account.");
        return;
    }
    if args.len() > 1 {
        usage("passwd", "too many arguments");
        return;
    }
    let name = args
        .first()
        .cloned()
        .unwrap_or_else(|| crate::users::current_name());
    let Some(account) = crate::users::account_by_name(&name) else {
        kprintln!("passwd: user '{}' does not exist", name);
        return;
    };
    if crate::users::current_uid() != 0 && crate::users::current_uid() != account.uid {
        kprintln!("passwd: only root may change another user's password");
        return;
    }
    if crate::users::current_uid() == account.uid
        && account.password_hash != "!"
        && crate::users::current_uid() != 0
    {
        let Some(old) = crate::shell::read_secret("Current password: ") else {
            kprintln!("passwd: cancelled");
            return;
        };
        if !crate::users::authenticate(&name, &old) {
            kprintln!("passwd: authentication failure");
            return;
        }
    }
    let Some(first) = crate::shell::read_secret("New password: ") else {
        kprintln!("passwd: cancelled");
        return;
    };
    let Some(second) = crate::shell::read_secret("Retype new password: ") else {
        kprintln!("passwd: cancelled");
        return;
    };
    if first != second {
        kprintln!("passwd: passwords do not match");
        return;
    }
    match crate::users::set_password(&name, &first) {
        Ok(()) => kprintln!("passwd: password updated for {}", name),
        Err(e) => kprintln!("passwd: {}", e),
    }
}

fn cmd_su(rest: &str) {
    let args = split_args(rest);
    if args.iter().any(|a| a == "--help") {
        kprintln!("Usage: su [USER]");
        kprintln!("  Switch the shell account; root can switch without a password.");
        return;
    }
    if args.len() > 1 {
        usage("su", "too many arguments");
        return;
    }
    let name = args.first().map(|s| &s[..]).unwrap_or("root");
    let Some(account) = crate::users::account_by_name(name) else {
        kprintln!("su: user '{}' does not exist", name);
        return;
    };
    let current_uid = crate::users::current_uid();
    if account.uid == 0 && current_uid != 0 {
        kprintln!("su: use 'sudo su root' to enter the root session");
        return;
    }
    if current_uid != 0 && current_uid != account.uid {
        let Some(password) = crate::shell::read_secret("Password: ") else {
            kprintln!("su: authentication cancelled");
            return;
        };
        if !crate::users::authenticate(name, &password) {
            kprintln!("su: authentication failure");
            return;
        }
    }
    crate::users::set_current(&account);
    crate::config::request_reload();
    let home = format!("/home/{}", account.name);
    if crate::rsfs::cd(&home).is_err() && crate::rsfs::cd("/").is_err() {
        kprintln!("su: account switched, but cannot select a working directory");
        return;
    }
    kprintln!("switched to {}", account.name);
}

pub fn password_digest(data: &[u8]) -> [u8; 32] { hash::sha256(data) }

fn cmd_nproc(rest: &str) -> () {
    for a in split_args(rest) {
        if a != "--all" && a != "--ignore=0" && a != "--ignore=1" {
            usage("nproc", &format!("unrecognized option '{}'", a));
            return;
        }
    }
    kprintln!("1");
}

fn cmd_uname(rest: &str) -> () {
    const KERNEL: &str = "RustOS";
    const NODE: &str = "rustos";
    const RELEASE: &str = "0.3.0";
    const VERSION: &str = "#1 UEFI x86_64";
    const MACHINE: &str = "x86_64";
    const OS: &str = "RustOS";
    let args = split_args(rest);
    let mut flags: Vec<char> = Vec::new();
    for a in &args {
        if a == "--all" { flags.extend(['s', 'n', 'r', 'v', 'm', 'p', 'i', 'o']); }
        else if a == "--kernel-name" { flags.push('s'); }
        else if a == "--nodename" { flags.push('n'); }
        else if a == "--kernel-release" { flags.push('r'); }
        else if a == "--kernel-version" { flags.push('v'); }
        else if a == "--machine" { flags.push('m'); }
        else if a == "--processor" { flags.push('p'); }
        else if a == "--hardware-platform" { flags.push('i'); }
        else if a == "--operating-system" { flags.push('o'); }
        else if a.starts_with('-') && a.len() > 1 {
            for c in a[1..].chars() {
                if matches!(c, 'a' | 's' | 'n' | 'r' | 'v' | 'm' | 'p' | 'i' | 'o') {
                    if c == 'a' { flags.extend(['s', 'n', 'r', 'v', 'm', 'p', 'i', 'o']); }
                    else { flags.push(c); }
                } else {
                    usage("uname", &format!("invalid option -- '{}'", c));
                    return;
                }
            }
        } else {
            usage("uname", &format!("extra operand '{}'", a));
            return;
        }
    }
    if flags.is_empty() { flags.push('s'); }
    let mut parts: Vec<&str> = Vec::new();
    for f in ['s', 'n', 'r', 'v', 'm', 'p', 'i', 'o'] {
        if flags.contains(&f) {
            parts.push(match f {
                's' => KERNEL, 'n' => NODE, 'r' => RELEASE, 'v' => VERSION,
                'm' | 'p' | 'i' => MACHINE, _ => OS,
            });
        }
    }
    kprintln!("{}", parts.join(" "));
}

fn cmd_uptime(_rest: &str) -> () {
    let t = ticks();
    let total_secs = t / crate::interrupts::TIMER_HZ;
    let mins = total_secs / 60;
    let hm = crate::rtc::now()
        .map(|t| format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second))
        .unwrap_or_else(|| "00:00:00".to_string());
    let uptime = if mins < 1 {
        "0 min".to_string()
    } else if mins < 60 {
        format!("{} min", mins)
    } else {
        format!("{}:{:02}", mins / 60, mins % 60)
    };
    kprintln!(" {} up {},  1 user,  load average: 0.00, 0.00, 0.00", hm, uptime);
}

fn cmd_sleep(rest: &str) -> () {
    let args = split_args(rest);
    if args.is_empty() {
        usage("sleep", "missing operand");
        return;
    }
    let mut total_ticks = 0u64;
    let hz = crate::interrupts::TIMER_HZ;
    for a in &args {
        let (num, mult) = if let Some(v) = a.strip_suffix('s') {
            (v, hz)
        } else if let Some(v) = a.strip_suffix('m') {
            (v, hz * 60)
        } else if let Some(v) = a.strip_suffix('h') {
            (v, hz * 3600)
        } else if let Some(v) = a.strip_suffix('d') {
            (v, hz * 86400)
        } else {
            (a.as_str(), hz)
        };
        let ticks_for = match parse_decimal_scaled(num, mult) {
            Some(v) => v,
            None => {
                usage("sleep", &format!("invalid time interval '{}'", a));
                return;
            }
        };
        total_ticks = total_ticks.saturating_add(ticks_for);
    }
    let limit = hz * 60;
    if total_ticks > limit {
        kprintln!("sleep: interval exceeds 60s limit");
        return;
    }
    let target = ticks().saturating_add(total_ticks);
    while ticks() < target {
        x86_64::instructions::interrupts::enable_and_hlt();
    }
}

/// Parse a non-negative decimal number times `mult`, rounded to ticks.
fn parse_decimal_scaled(s: &str, mult: u64) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let mut parts = s.split('.');
    let whole_s = parts.next()?;
    let frac_s = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if whole_s.is_empty() && frac_s.map(|f| f.is_empty()).unwrap_or(true) {
        return None;
    }
    let whole: u64 = if whole_s.is_empty() { 0 } else { whole_s.parse().ok()? };
    let mut frac = 0u64;
    let mut scale = 1u64;
    if let Some(f) = frac_s {
        for ch in f.chars() {
            if !ch.is_ascii_digit() {
                return None;
            }
            if scale < 1_000_000_000 {
                frac = frac * 10 + (ch as u8 - b'0') as u64;
                scale *= 10;
            }
        }
    }
    let base = whole.checked_mul(mult)?;
    let extra = ((frac as u128 * mult as u128) + (scale as u128 / 2)) / scale as u128;
    Some(base.saturating_add(extra as u64))
}

fn cmd_shuf(rest: &str) -> () {
    let args = split_args(rest);
    let mut echo_mode = false;
    let mut count: Option<usize> = None;
    let mut range: Option<(i64, i64)> = None;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "-e" || a == "--echo" { echo_mode = true; }
        else if a == "-n" || a == "--head-count" {
            i += 1;
            if i >= args.len() { usage("shuf", "option requires an argument -- 'n'"); return; }
            count = args[i].parse().ok();
            if count.is_none() { usage("shuf", "invalid line count"); return; }
        } else if let Some(v) = a.strip_prefix("-n") {
            count = v.parse().ok();
            if count.is_none() { usage("shuf", "invalid line count"); return; }
        } else if a == "-i" || a == "--input-range" {
            i += 1;
            if i >= args.len() { usage("shuf", "option requires an argument -- 'i'"); return; }
            let r = &args[i];
            let (lo, hi) = match r.split_once('-') {
                Some((l, h)) => (l.parse::<i64>().ok(), h.parse::<i64>().ok()),
                None => (r.parse::<i64>().ok(), r.parse::<i64>().ok()),
            };
            match (lo, hi) {
                (Some(l), Some(h)) if l <= h && (h - l) < 100_000 => range = Some((l, h)),
                _ => { usage("shuf", &format!("invalid input range '{}'", r)); return; }
            }
        } else if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        } else if a.starts_with('-') {
            usage("shuf", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let mut lines: Vec<String> = Vec::new();
    if let Some((lo, hi)) = range {
        if echo_mode || !files.is_empty() { usage("shuf", "extra operand"); return; }
        let mut v = lo;
        loop {
            lines.push(format!("{}", v));
            if v == hi { break; }
            v += 1;
        }
    } else if echo_mode {
        lines = files;
    } else if !files.is_empty() {
        for f in &files {
            let Some(data) = read_file("shuf", f) else { return; };
            for line in split_lines(&data) {
                lines.push(String::from_utf8_lossy(line).into_owned());
            }
        }
    } else {
        usage("shuf", "missing input (no stdin/pipes in RustOS)");
        return;
    }
    // Fisher-Yates with xorshift seeded from the clock and PIT ticks.
    let now = crate::rtc::now().map(|t| crate::rtc::to_unix(&t)).unwrap_or(0) as u64;
    let mut state = now.rotate_left(17) ^ ticks().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    if state == 0 { state = 0x1234_5678_9ABC_DEF0; }
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut n = lines.len();
    while n > 1 {
        let j = (next() % n as u64) as usize;
        n -= 1;
        lines.swap(n, j);
    }
    let take = count.unwrap_or(lines.len()).min(lines.len());
    for line in lines.into_iter().take(take) {
        kprintln!("{}", line);
    }
}

pub fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            out.push(&data[start..i]);
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(&data[start..]);
    }
    out
}

fn ticks() -> u64 {
    crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed)
}
