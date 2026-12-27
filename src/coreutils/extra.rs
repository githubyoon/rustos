//! Additional GNU coreutils-compatible commands for RustOS.
//!
//! Rust translations of the user-space utilities in GNU coreutils that make
//! sense on a single-process, RSFS-backed bare-metal OS.  Where RSFS has no
//! underlying OS facility (symlinks, processes, SELinux, devices), the command
//! follows GNU option parsing and diagnostics and reports Operation not
//! supported.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::*;
use crate::rsfs::{self, FsError};
use crate::{kprint, kprintln};

fn path_exists(p: &str) -> bool { rsfs::stat(p).is_ok() }

fn is_dir(p: &str) -> bool { matches!(rsfs::stat(p), Ok((i, _)) if i.is_dir) }

/// Lexically normalize `path` against the current working directory.
/// Resolves `.` and `..` without requiring the path to exist.
fn normalize_path(path: &str) -> String {
    let base = if path.starts_with('/') {
        String::new()
    } else {
        rsfs::cwd_path().unwrap_or_else(|_| "/".to_string())
    };
    let mut parts: Vec<&str> = Vec::new();
    let full = if base.is_empty() {
        path.to_string()
    } else if base == "/" {
        format!("/{}", path)
    } else {
        format!("{}/{}", base, path)
    };
    for comp in full.split('/') {
        match comp {
            "" | "." => {}
            ".." => { parts.pop(); }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        let mut out = String::new();
        for p in parts {
            out.push('/');
            out.push_str(p);
        }
        out
    }
}

fn walk_paths(path: &str, recursive: bool, out: &mut Vec<String>) {
    out.push(path.to_string());
    if !recursive || !is_dir(path) {
        return;
    }
    let mut entries: Vec<String> = Vec::new();
    let _ = rsfs::list_path(path, |e| {
        entries.push(join_path(path, e.name_str()));
    });
    entries.sort();
    for child in entries {
        walk_paths(&child, true, out);
    }
}

// ---------------------------------------------------------------------------
// arch
// ---------------------------------------------------------------------------

pub fn cmd_arch(rest: &str) -> () {
    let args = split_args(rest);
    for a in &args {
        if a == "--help" {
            kprintln!("Usage: arch [OPTION]...");
            kprintln!("Print machine hardware name.");
            return;
        } else if a == "--version" {
            kprintln!("arch (RustOS coreutils) 0.3");
            return;
        } else if a.starts_with('-') && a != "-" {
            usage("arch", &format!("invalid option '{}'", a));
            return;
        }
    }
    kprintln!("x86_64");
}

// ---------------------------------------------------------------------------
// chmod / chown / chgrp / chcon
// ---------------------------------------------------------------------------

fn parse_octal_mode(s: &str) -> Option<u16> {
    if s.is_empty() || !s.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return None;
    }
    u16::from_str_radix(s, 8).ok().map(|v| v & 0o7777)
}

fn apply_symbolic_mode(current: u16, spec: &str, is_dir: bool) -> Option<u16> {
    let mut mode = current;
    for clause in spec.split(',') {
        if clause.is_empty() {
            return None;
        }
        let bytes = clause.as_bytes();
        let mut i = 0usize;
        let mut who = 0u8;
        while i < bytes.len() {
            match bytes[i] {
                b'u' => { who |= 4; i += 1; }
                b'g' => { who |= 2; i += 1; }
                b'o' => { who |= 1; i += 1; }
                b'a' => { who |= 7; i += 1; }
                _ => break,
            }
        }
        let implicit_all = who == 0;
        if implicit_all { who = 7; }
        if i >= bytes.len() { return None; }
        let op = bytes[i];
        if op != b'+' && op != b'-' && op != b'=' { return None; }
        i += 1;
        let mut perm = 0u16;
        let mut special = 0u16;
        while i < bytes.len() {
            match bytes[i] {
                b'r' => perm |= 4,
                b'w' => perm |= 2,
                b'x' => perm |= 1,
                b'X' => { if is_dir || mode & 0o111 != 0 { perm |= 1; } }
                b's' => {
                    if who & 4 != 0 { special |= 0o4000; }
                    if who & 2 != 0 { special |= 0o2000; }
                }
                b't' => { if who & 1 != 0 { special |= 0o1000; } }
                _ => return None,
            }
            i += 1;
        }
        if i != bytes.len() { return None; }
        if op == b'=' {
            for (bit, shift) in [(4u8, 6u16), (2u8, 3u16), (1u8, 0u16)] {
                if who & bit != 0 {
                    mode &= !(7 << shift);
                }
            }
            if who & 4 != 0 { mode &= !0o4000; }
            if who & 2 != 0 { mode &= !0o2000; }
            if who & 1 != 0 { mode &= !0o1000; }
        }
        for (bit, shift) in [(4u8, 6u16), (2u8, 3u16), (1u8, 0u16)] {
            if who & bit == 0 { continue; }
            let bits = perm << shift;
            if op == b'+' { mode |= bits; }
            else if op == b'-' { mode &= !bits; }
            else { mode |= bits; }
        }
        if op == b'+' { mode |= special; }
        else if op == b'-' { mode &= !special; }
        else { mode |= special; }
    }
    Some(mode & 0o7777)
}

fn compute_chmod(current: u16, spec: &str, is_dir: bool) -> Option<u16> {
    if let Some(m) = parse_octal_mode(spec) {
        return Some(m);
    }
    apply_symbolic_mode(current, spec, is_dir)
}

fn parse_id(s: &str) -> Option<u32> {
    if s == "root" {
        return Some(0);
    }
    s.parse::<u32>().ok()
}

pub fn cmd_chmod(rest: &str) -> () {
    let args = split_args(rest);
    let mut recursive = false;
    let mut verbose = false;
    let mut changes_only = false;
    let mut silent = false;
    let mut reference: Option<String> = None;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut no_more_opts = false;
    while i < args.len() {
        let a = &args[i];
        if no_more_opts || !a.starts_with('-') || a == "-" {
            operands.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" { no_more_opts = true; }
        else if a == "-R" || a == "--recursive" { recursive = true; }
        else if a == "-v" || a == "--verbose" { verbose = true; }
        else if a == "-c" || a == "--changes" { changes_only = true; }
        else if a == "-f" || a == "--silent" || a == "--quiet" { silent = true; }
        else if a == "--preserve-root" || a == "--no-preserve-root" || a == "-H" || a == "-L" || a == "-P" { }
        else if a == "--reference" {
            i += 1;
            if i >= args.len() { usage("chmod", "option '--reference' requires an argument"); return; }
            reference = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--reference=") {
            reference = Some(v.to_string());
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'R' => recursive = true,
                    'v' => verbose = true,
                    'c' => changes_only = true,
                    'f' => silent = true,
                    'H' | 'L' | 'P' => {}
                    _ => { usage("chmod", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else {
            usage("chmod", &format!("unrecognized option '{}'", a));
            return;
        }
        i += 1;
    }
    let (mode_spec, paths): (Option<String>, Vec<String>) = if let Some(rf) = reference {
        let ref_mode = match rsfs::stat(&rf) {
            Ok((info, _)) => Some(info.mode),
            Err(e) => {
                if !silent { kprintln!("chmod: failed to get attributes of '{}': {}", rf, errno_message(e)); }
                return;
            }
        };
        (Some(format!("{:o}", ref_mode.unwrap_or(0))), operands)
    } else {
        if operands.is_empty() { usage("chmod", "missing operand"); return; }
        let s = operands.remove(0);
        (Some(s), operands)
    };
    if paths.is_empty() { usage("chmod", "missing operand after mode"); return; }
    let spec = mode_spec.unwrap_or_else(|| "0".to_string());
    // Validate the mode once against a dummy entry so a bad mode is diagnosed
    // even when the target list is empty.
    if compute_chmod(0o644, &spec, false).is_none() {
        kprintln!("chmod: invalid mode: '{}'", spec);
        return;
    }
    for p in &paths {
        if rsfs::stat(p).is_err() {
            if !silent { kprintln!("chmod: cannot access '{}': No such file or directory", p); }
            continue;
        }
        let mut targets = Vec::new();
        walk_paths(p, recursive, &mut targets);
        for t in targets {
            let (info, _) = match rsfs::stat(&t) { Ok(v) => v, Err(_) => continue };
            let new_mode = match compute_chmod(info.mode, &spec, info.is_dir) {
                Some(m) => m,
                None => { kprintln!("chmod: invalid mode: '{}'", spec); return; }
            };
            let changed = new_mode != info.mode;
            if let Err(e) = rsfs::set_metadata(&t, Some(new_mode), None, None) {
                if !silent { kprintln!("chmod: changing permissions of '{}': {}", t, errno_message(e)); }
                continue;
            }
            if verbose || (changes_only && changed) {
                kprintln!("mode of '{}' changed to {:04o} ({})", t, new_mode,
                    permission_string(new_mode, info.is_dir));
            }
        }
    }
}

fn change_owner(cmd: &str, rest: &str, owner: bool, group: bool, context: bool) -> () {
    let args = split_args(rest);
    let mut recursive = false;
    let mut verbose = false;
    let mut changes_only = false;
    let mut silent = false;
    let mut reference: Option<String> = None;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut no_more_opts = false;
    while i < args.len() {
        let a = &args[i];
        if no_more_opts || !a.starts_with('-') || a == "-" {
            operands.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" { no_more_opts = true; }
        else if a == "-R" || a == "--recursive" { recursive = true; }
        else if a == "-v" || a == "--verbose" { verbose = true; }
        else if a == "-c" || a == "--changes" { changes_only = true; }
        else if a == "-f" || a == "--silent" || a == "--quiet" { silent = true; }
        else if a == "--preserve-root" || a == "--no-preserve-root" || a == "-H" || a == "-L" || a == "-P" || a == "-h" || a == "--no-dereference" { }
        else if a == "--reference" {
            i += 1;
            if i >= args.len() { usage(cmd, "option '--reference' requires an argument"); return; }
            reference = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--reference=") {
            reference = Some(v.to_string());
        } else if owner && (a == "--from" || a.starts_with("--from=")) {
            // --from=OLD-OWNER is accepted for compatibility.
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'R' => recursive = true,
                    'v' => verbose = true,
                    'c' => changes_only = true,
                    'f' => silent = true,
                    'H' | 'L' | 'P' | 'h' => {}
                    _ => { usage(cmd, &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else {
            usage(cmd, &format!("unrecognized option '{}'", a));
            return;
        }
        i += 1;
    }
    let (spec, paths): (Option<String>, Vec<String>) = if let Some(rf) = reference {
        match rsfs::stat(&rf) {
            Ok((info, _)) => {
                let s = if context { format!("{}", info.uid) } else { format!("{}:{}", info.uid, info.gid) };
                (Some(s), operands)
            }
            Err(e) => {
                if !silent { kprintln!("{}: failed to get attributes of '{}': {}", cmd, rf, errno_message(e)); }
                return;
            }
        }
    } else {
        if operands.is_empty() { usage(cmd, "missing operand"); return; }
        let s = operands.remove(0);
        (Some(s), operands)
    };
    if paths.is_empty() {
        usage(cmd, &format!("missing operand after '{}'", spec.as_deref().unwrap_or("")));
        return;
    }
    let spec = spec.unwrap_or_default();
    let mut new_uid: Option<u32> = None;
    let mut new_gid: Option<u32> = None;
    if context {
        // SELinux contexts are not modelled; the context string is validated
        // for non-emptiness and otherwise accepted.
        if spec.is_empty() {
            usage(cmd, "missing operand");
            return;
        }
    } else if owner && group {
        let mut parts = spec.splitn(2, ':');
        let u = parts.next().unwrap_or("");
        let g = parts.next();
        if !u.is_empty() {
            match parse_id(u) {
                Some(v) => new_uid = Some(v),
                None => { kprintln!("chown: invalid user: '{}'", u); return; }
            }
        }
        if let Some(g) = g {
            if !g.is_empty() {
                match parse_id(g) {
                    Some(v) => new_gid = Some(v),
                    None => { kprintln!("chown: invalid group: '{}'", g); return; }
                }
            }
        }
        if new_uid.is_none() && new_gid.is_none() {
            kprintln!("chown: invalid spec: '{}'", spec);
            return;
        }
    } else if owner {
        match parse_id(&spec) {
            Some(v) => new_uid = Some(v),
            None => { kprintln!("chown: invalid user: '{}'", spec); return; }
        }
    } else {
        match parse_id(&spec) {
            Some(v) => new_gid = Some(v),
            None => { kprintln!("chgrp: invalid group: '{}'", spec); return; }
        }
    }
    for p in &paths {
        if rsfs::stat(p).is_err() {
            if !silent { kprintln!("{}: cannot access '{}': No such file or directory", cmd, p); }
            continue;
        }
        let mut targets = Vec::new();
        walk_paths(p, recursive, &mut targets);
        for t in targets {
            let (info, _) = match rsfs::stat(&t) { Ok(v) => v, Err(_) => continue };
            let changed = new_uid.map_or(false, |v| v != info.uid) || new_gid.map_or(false, |v| v != info.gid);
            if let Err(e) = rsfs::set_metadata(&t, None, new_uid, new_gid) {
                if !silent { kprintln!("{}: changing ownership of '{}': {}", cmd, t, errno_message(e)); }
                continue;
            }
            if verbose || (changes_only && changed) {
                let shown_uid = new_uid.unwrap_or(info.uid);
                let shown_gid = new_gid.unwrap_or(info.gid);
                if owner && group {
                    kprintln!("changed ownership of '{}' to {}:{}", t, shown_uid, shown_gid);
                } else if owner {
                    kprintln!("changed ownership of '{}' to {}", t, shown_uid);
                } else {
                    kprintln!("changed group of '{}' to {}", t, shown_gid);
                }
            }
        }
    }
}

pub fn cmd_chown(rest: &str) -> () { change_owner("chown", rest, true, true, false); }
pub fn cmd_chgrp(rest: &str) -> () { change_owner("chgrp", rest, false, true, false); }
pub fn cmd_chcon(rest: &str) -> () { change_owner("chcon", rest, false, false, true); }

pub fn cmd_chroot(rest: &str) -> () {
    let args = split_args(rest);
    let mut operands: Vec<String> = Vec::new();
    for a in &args {
        if a == "--" { continue; }
        if a == "--userspec" || a == "--groups" { /* option arg handled below roughly */ }
        if a.starts_with('-') && a != "-" { continue; }
        operands.push(a.clone());
    }
    if operands.is_empty() {
        usage("chroot", "missing operand");
        return;
    }
    if operands.len() == 1 {
        usage("chroot", "missing operand");
        return;
    }
    kprintln!("chroot: cannot change root directory to '{}': Operation not supported", operands[0]);
}

// ---------------------------------------------------------------------------
// dircolors
// ---------------------------------------------------------------------------

pub fn cmd_dircolors(rest: &str) -> () {
    let args = split_args(rest);
    let mut shell = String::from("sh");
    for a in &args {
        if a == "-b" || a == "--sh" || a == "--bourne-shell" { shell = "sh".to_string(); }
        else if a == "-c" || a == "--csh" || a == "--tcsh" { shell = "csh".to_string(); }
        else if a == "-p" || a == "--print-database" {
            kprintln!("TERM xterm");
            kprintln!("NORMAL 00");
            kprintln!("DIR 01;34");
            kprintln!("LINK 01;36");
            kprintln!("EXEC 01;32");
            return;
        } else if a.starts_with('-') && a != "-" {
            usage("dircolors", &format!("invalid option '{}'", a));
            return;
        }
    }
    let colors = "rs=0:di=01;34:ln=01;36:mh=00:pi=40;33:so=01;35:do=01;35:bd=40;33;01:cd=40;33;01:or=40;31;01:mi=00:su=37;41:sg=30;43:ca=00:tw=30;42:ow=34;42:st=37;44:ex=01;32:*.tar=01;31:*.tgz=01;31:*.zip=01;31:*.gz=01;31:*.png=01;35:*.jpg=01;35:*.txt=00";
    if shell == "csh" {
        kprintln!("setenv LS_COLORS '{}'", colors);
    } else {
        kprintln!("LS_COLORS='{}';", colors);
        kprintln!("export LS_COLORS");
    }
}

// ---------------------------------------------------------------------------
// install
// ---------------------------------------------------------------------------

fn copy_one(src: &str, dst: &str, mode: Option<u16>, verbose: bool) -> bool {
    let (info, _) = match rsfs::stat(src) {
        Ok(v) => v,
        Err(e) => { kprintln!("install: cannot stat '{}': {}", src, errno_message(e)); return false; }
    };
    if info.is_dir { kprintln!("install: omitting directory '{}'", src); return false; }
    if let Err(e) = rsfs::copy_file(src, dst) {
        kprintln!("install: cannot copy '{}' to '{}': {}", src, dst, errno_message(e));
        return false;
    }
    if let Some(m) = mode {
        let _ = rsfs::set_metadata(dst, Some(m), None, None);
    }
    if verbose { kprintln!("'{}' -> '{}'", src, dst); }
    true
}

pub fn cmd_install(rest: &str) -> () {
    let args = split_args(rest);
    let mut directory = false;
    let mut create_leading = false;
    let mut target_dir: Option<String> = None;
    let mut no_target_dir = false;
    let mut verbose = false;
    let mut mode: Option<u16> = None;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { operands.extend_from_slice(&args[i + 1..]); break; }
        if a == "-d" || a == "--directory" { directory = true; }
        else if a == "-D" { create_leading = true; }
        else if a == "-v" || a == "--verbose" { verbose = true; }
        else if a == "-T" || a == "--no-target-directory" { no_target_dir = true; }
        else if a == "-p" || a == "--preserve-timestamps" || a == "-s" || a == "--strip" || a == "-b" || a == "--backup" || a == "-c" || a == "-C" || a == "--compare" || a == "-S" || a == "--suffix" { }
        else if a == "-m" || a == "--mode" {
            i += 1;
            if i >= args.len() { usage("install", "option requires an argument -- 'm'"); return; }
            match parse_octal_mode(&args[i]) {
                Some(m) => mode = Some(m),
                None => { kprintln!("install: invalid mode: '{}'", args[i]); return; }
            }
        } else if let Some(v) = a.strip_prefix("--mode=") {
            match parse_octal_mode(v) {
                Some(m) => mode = Some(m),
                None => { kprintln!("install: invalid mode: '{}'", v); return; }
            }
        } else if a.starts_with("-m") && a.len() > 2 {
            match parse_octal_mode(&a[2..]) {
                Some(m) => mode = Some(m),
                None => { kprintln!("install: invalid mode: '{}'", &a[2..]); return; }
            }
        } else if a == "-o" || a == "--owner" || a == "-g" || a == "--group" {
            i += 1;
            if i >= args.len() { usage("install", "option requires an argument"); return; }
            if parse_id(&args[i]).is_none() {
                kprintln!("install: invalid {}: '{}'", if a == "-o" || a == "--owner" { "user" } else { "group" }, args[i]);
                return;
            }
        } else if let Some(v) = a.strip_prefix("--owner=").or_else(|| a.strip_prefix("--group=")) {
            if parse_id(v).is_none() { kprintln!("install: invalid id: '{}'", v); return; }
        } else if a == "-t" || a == "--target-directory" {
            i += 1;
            if i >= args.len() { usage("install", "option requires an argument -- 't'"); return; }
            target_dir = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--target-directory=") {
            target_dir = Some(v.to_string());
        } else if a.starts_with('-') && a != "-" {
            usage("install", &format!("invalid option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if directory {
        if operands.is_empty() { usage("install", "missing operand"); return; }
        for d in &operands {
            if let Err(e) = rsfs::mkdir_all(d) {
                if e != FsError::AlreadyExists {
                    kprintln!("install: cannot create directory '{}': {}", d, errno_message(e));
                    continue;
                }
            }
            if let Some(m) = mode {
                let _ = rsfs::set_metadata(d, Some(m), None, None);
            }
            if verbose { kprintln!("install: creating directory '{}'", d); }
        }
        return;
    }
    let has_target_dir = target_dir.is_some();
    let (sources, dest): (Vec<String>, String) = if let Some(td) = target_dir {
        (operands, td)
    } else {
        if operands.is_empty() { usage("install", "missing file operand"); return; }
        if operands.len() == 1 { usage("install", "missing destination file operand after operand"); return; }
        let d = operands.pop().unwrap();
        (operands, d)
    };
    if sources.is_empty() { usage("install", "missing file operand"); return; }
    let dest_is_dir = is_dir(&dest);
    if sources.len() > 1 && !dest_is_dir {
        usage("install", &format!("target '{}' is not a directory", dest));
        return;
    }
    for src in &sources {
        if create_leading {
            let parent = dest.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            if !parent.is_empty() && parent != "/" {
                let _ = rsfs::mkdir_all(parent);
            }
        }
        let target = if (dest_is_dir && !no_target_dir) || has_target_dir {
            if !dest_is_dir {
                let _ = rsfs::mkdir_all(&dest);
            }
            join_path(&dest, &basename_of(src))
        } else {
            dest.clone()
        };
        copy_one(src, &target, mode, verbose);
    }
}

// ---------------------------------------------------------------------------
// kill
// ---------------------------------------------------------------------------

const SIGNALS: [(&str, u32); 31] = [
    ("HUP", 1), ("INT", 2), ("QUIT", 3), ("ILL", 4), ("TRAP", 5), ("ABRT", 6),
    ("BUS", 7), ("FPE", 8), ("KILL", 9), ("USR1", 10), ("SEGV", 11), ("USR2", 12),
    ("PIPE", 13), ("ALRM", 14), ("TERM", 15), ("STKFLT", 16), ("CHLD", 17),
    ("CONT", 18), ("STOP", 19), ("TSTP", 20), ("TTIN", 21), ("TTOU", 22),
    ("URG", 23), ("XCPU", 24), ("XFSZ", 25), ("VTALRM", 26), ("PROF", 27),
    ("WINCH", 28), ("IO", 29), ("PWR", 30), ("SYS", 31),
];

fn signal_number(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Ok(n) = t.parse::<u32>() { return if n <= 64 { Some(n) } else { None }; }
    let name = t.strip_prefix("SIG").unwrap_or(t).to_ascii_uppercase();
    SIGNALS.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

pub fn cmd_kill(rest: &str) -> () {
    let args = split_args(rest);
    let mut list: Option<Option<String>> = None;
    let mut sig: u32 = 15;
    let mut i = 0usize;
    let mut operands: Vec<String> = Vec::new();
    while i < args.len() {
        let a = &args[i];
        if a == "--" { operands.extend_from_slice(&args[i + 1..]); break; }
        if a == "-l" || a == "--list" {
            let next = args.get(i + 1).cloned();
            list = Some(next);
            break;
        } else if a == "-s" || a == "--signal" || a == "-n" {
            i += 1;
            if i >= args.len() { usage("kill", "option requires an argument"); return; }
            match signal_number(&args[i]) {
                Some(n) => sig = n,
                None => { kprintln!("kill: invalid signal '{}'", args[i]); return; }
            }
        } else if let Some(v) = a.strip_prefix("--signal=") {
            match signal_number(v) {
                Some(n) => sig = n,
                None => { kprintln!("kill: invalid signal '{}'", v); return; }
            }
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let v = &a[1..];
            if let Some(n) = signal_number(v) {
                sig = n;
            } else if let Some(n) = signal_number(&format!("SIG{}", v)) {
                sig = n;
            } else {
                usage("kill", &format!("invalid option -- '{}'", v));
                return;
            }
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if let Some(opt) = list {
        if let Some(v) = opt {
            match signal_number(&v) {
                Some(n) => {
                    if let Some((name, _)) = SIGNALS.iter().find(|(_, num)| *num == n) {
                        kprintln!("{}", name);
                    } else {
                        kprintln!("{}", n);
                    }
                }
                None => { kprintln!("kill: invalid signal '{}'", v); }
            }
        } else {
            for (idx, (name, num)) in SIGNALS.iter().enumerate() {
                if idx % 4 == 0 && idx != 0 { kprintln!(); } else if idx != 0 { kprint!(" "); }
                kprint!("{}) SIG{}", num, name);
            }
            kprintln!();
        }
        return;
    }
    let _ = sig;
    if operands.is_empty() { usage("kill", "missing operand"); return; }
    for pid in &operands {
        kprintln!("kill: ({}) - No such process", pid);
    }
}

// ---------------------------------------------------------------------------
// link / ln / mkfifo / mknod
// ---------------------------------------------------------------------------

pub fn cmd_link(rest: &str) -> () {
    let args = split_args(rest);
    let mut ops: Vec<String> = Vec::new();
    for a in &args {
        if a == "--" { continue; }
        if a.starts_with('-') && a != "-" {
            usage("link", &format!("invalid option '{}'", a));
            return;
        }
        ops.push(a.clone());
    }
    if ops.len() < 2 {
        usage("link", if ops.is_empty() { "missing operand" } else { "missing operand" });
        return;
    }
    if ops.len() > 2 { usage("link", "extra operand"); return; }
    kprintln!("link: failed to create hard link '{}' to '{}': Operation not supported", ops[1], ops[0]);
}

pub fn cmd_ln(rest: &str) -> () {
    let args = split_args(rest);
    let mut ops: Vec<String> = Vec::new();
    let mut symbolic = false;
    let mut force = false;
    let mut verbose = false;
    let mut no_target_dir = false;
    let mut target_dir: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { ops.extend_from_slice(&args[i + 1..]); break; }
        if a == "-s" || a == "--symbolic" { symbolic = true; }
        else if a == "-f" || a == "--force" { force = true; }
        else if a == "-v" || a == "--verbose" { verbose = true; }
        else if a == "-n" || a == "--no-dereference" || a == "-i" || a == "--interactive" || a == "-b" || a == "--backup" || a == "-r" || a == "--relative" || a == "-P" || a == "-L" || a == "-T" { }
        else if a == "-T" { no_target_dir = true; }
        else if a == "-t" || a == "--target-directory" {
            i += 1;
            if i >= args.len() { usage("ln", "option requires an argument -- 't'"); return; }
            target_dir = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--target-directory=") {
            target_dir = Some(v.to_string());
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    's' => symbolic = true,
                    'f' => force = true,
                    'v' => verbose = true,
                    'n' | 'i' | 'b' | 'r' | 'P' | 'L' | 'd' | 'F' => {}
                    _ => { usage("ln", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("ln", &format!("unrecognized option '{}'", a));
            return;
        } else {
            ops.push(a.clone());
        }
        i += 1;
    }
    let _ = (force, verbose, no_target_dir, target_dir);
    if ops.is_empty() { usage("ln", "missing file operand"); return; }
    let target = ops.last().cloned().unwrap_or_default();
    let kind = if symbolic { "symbolic link" } else { "hard link" };
    kprintln!("ln: failed to create {} '{}': Operation not supported", kind, target);
}

pub fn cmd_mkfifo(rest: &str) -> () {
    let args = split_args(rest);
    let mut mode = 0o666u16;
    let mut ops: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { ops.extend_from_slice(&args[i + 1..]); break; }
        if a == "-m" || a == "--mode" {
            i += 1;
            if i >= args.len() { usage("mkfifo", "option requires an argument -- 'm'"); return; }
            match parse_octal_mode(&args[i]) { Some(m) => mode = m, None => { kprintln!("mkfifo: invalid mode: '{}'", args[i]); return; } }
        } else if a.starts_with('-') && a != "-" {
            usage("mkfifo", &format!("invalid option '{}'", a));
            return;
        } else {
            ops.push(a.clone());
        }
        i += 1;
    }
    let _ = mode;
    if ops.is_empty() { usage("mkfifo", "missing operand"); return; }
    for p in &ops {
        kprintln!("mkfifo: cannot create fifo '{}': Operation not supported", p);
    }
}

pub fn cmd_mknod(rest: &str) -> () {
    let args = split_args(rest);
    let mut ops: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { ops.extend_from_slice(&args[i + 1..]); break; }
        if a == "-m" || a == "--mode" {
            i += 1;
            if i >= args.len() { usage("mknod", "option requires an argument -- 'm'"); return; }
        } else if a.starts_with('-') && a != "-" {
            usage("mknod", &format!("invalid option '{}'", a));
            return;
        } else {
            ops.push(a.clone());
        }
        i += 1;
    }
    if ops.is_empty() { usage("mknod", "missing operand"); return; }
    if ops.len() < 2 { usage("mknod", &format!("missing operand after '{}'", ops[0])); return; }
    match ops[1].as_str() {
        "p" => {
            if ops.len() > 2 {
                usage("mknod", &format!("extra operand '{}'", ops[2]));
                return;
            }
        }
        "b" | "c" | "u" => {
            if ops.len() < 4 {
                usage("mknod", &format!("missing operand after '{}'", ops[1]));
                return;
            }
        }
        _ => {
            kprintln!("mknod: invalid device type '{}'", ops[1]);
            return;
        }
    }
    kprintln!("mknod: cannot create special file '{}': Operation not supported", ops[0]);
}

// ---------------------------------------------------------------------------
// nice / nohup / stdbuf / timeout
// ---------------------------------------------------------------------------

pub fn cmd_nice(rest: &str) -> () {
    let args = split_args(rest);
    let mut i = 0usize;
    let mut adjustment: i64 = 10;
    let mut have_cmd = false;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { have_cmd = i + 1 < args.len(); break; }
        if a == "-n" || a == "--adjustment" {
            i += 1;
            if i >= args.len() { usage("nice", "option requires an argument -- 'n'"); return; }
            match args[i].parse::<i64>() { Ok(v) => adjustment = v, Err(_) => { kprintln!("nice: invalid adjustment '{}'", args[i]); return; } }
        } else if let Some(v) = a.strip_prefix("--adjustment=") {
            match v.parse::<i64>() { Ok(n) => adjustment = n, Err(_) => { kprintln!("nice: invalid adjustment '{}'", v); return; } }
        } else if a.starts_with("-n") && a.len() > 2 {
            match a[2..].parse::<i64>() { Ok(n) => adjustment = n, Err(_) => { kprintln!("nice: invalid adjustment '{}'", &a[2..]); return; } }
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            match a[1..].parse::<i64>() { Ok(n) => adjustment = n, Err(_) => { have_cmd = true; break; } }
        } else if a.starts_with("--") {
            usage("nice", &format!("unrecognized option '{}'", a));
            return;
        } else {
            have_cmd = true;
            break;
        }
        i += 1;
    }
    if !have_cmd {
        if !args.is_empty() && args.iter().any(|a| a == "--") { usage("nice", "missing operand"); return; }
        // GNU nice without a command prints the current niceness.
        kprintln!("{}", 0 + 0i64.min(adjustment)); // no process priority support; current niceness is 0
        return;
    }
    let _ = adjustment;
    kprintln!("nice: cannot execute '{}': Operation not supported", args[i]);
}

pub fn cmd_nohup(rest: &str) -> () {
    let args = split_args(rest);
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { i += 1; break; }
        if a.starts_with('-') && a != "-" {
            usage("nohup", &format!("invalid option '{}'", a));
            return;
        }
        break;
    }
    if i >= args.len() {
        usage("nohup", "missing operand");
        return;
    }
    kprintln!("nohup: failed to run command '{}': Operation not supported", args[i]);
}

pub fn cmd_stdbuf(rest: &str) -> () {
    let args = split_args(rest);
    let mut i = 0usize;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        if !no_more && a == "--" { no_more = true; i += 1; continue; }
        if !no_more && (a == "-i" || a == "-o" || a == "-e" || a == "--input" || a == "--output" || a == "--error") {
            i += 2;
            continue;
        }
        if !no_more && (a.starts_with("--input=") || a.starts_with("--output=") || a.starts_with("--error=")) {
            i += 1;
            continue;
        }
        if !no_more && (a.starts_with("-i") || a.starts_with("-o") || a.starts_with("-e")) && a.len() > 2 {
            i += 1;
            continue;
        }
        if !no_more && a.starts_with('-') && a.len() > 1 {
            if a == "--help" || a == "--version" {
                kprintln!("Usage: stdbuf OPTION... COMMAND");
                return;
            }
            usage("stdbuf", &format!("invalid option '{}'", a));
            return;
        }
        break;
    }
    if i >= args.len() {
        usage("stdbuf", "missing operand");
        return;
    }
    kprintln!("stdbuf: failed to run command '{}': Operation not supported", args[i]);
}

pub fn cmd_timeout(rest: &str) -> () {
    let args = split_args(rest);
    let mut i = 0usize;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        if !no_more && a == "--" { no_more = true; i += 1; continue; }
        if !no_more && a == "--preserve-status" { i += 1; continue; }
        if !no_more && a == "--foreground" { i += 1; continue; }
        if !no_more && a == "-v" || a == "--verbose" { i += 1; continue; }
        if !no_more && (a == "-s" || a == "--signal" || a == "-k" || a == "--kill-after") {
            i += 2;
            continue;
        }
        if !no_more && (a.starts_with("--signal=") || a.starts_with("--kill-after=")) {
            i += 1;
            continue;
        }
        if !no_more && a.starts_with('-') && a.len() > 1 && a != "-" {
            usage("timeout", &format!("invalid option '{}'", a));
            return;
        }
        break;
    }
    if i >= args.len() { usage("timeout", "missing operand"); return; }
    if i + 1 >= args.len() {
        usage("timeout", "missing operand");
        return;
    }
    kprintln!("timeout: failed to run command '{}': Operation not supported", args[i + 1]);
}

// ---------------------------------------------------------------------------
// pinky / readlink / runcon / stty
// ---------------------------------------------------------------------------

pub fn cmd_pinky(rest: &str) -> () {
    let args = split_args(rest);
    let mut long = false;
    let mut short = false;
    for a in &args {
        if a == "-l" || a == "--long" { long = true; }
        else if a == "-s" || a == "--short" { short = true; }
        else if a == "-b" || a == "-h" || a == "-p" || a == "-w" || a == "--no-heading" || a == "--no-hostname" || a == "--project" || a == "--plan" { }
        else if a == "--help" || a == "--version" { kprintln!("Usage: pinky [OPTION]... [USER]..."); return; }
        else if a.starts_with('-') && a != "-" {
            usage("pinky", &format!("invalid option '{}'", a));
            return;
        } else {
            // Only the root user exists in RustOS.
            if a != "root" { return; }
        }
    }
    if short {
        kprintln!("root");
    } else if long {
        kprintln!("Login name: root                         In real life: root");
        kprintln!("Directory: /root                         Shell: /bin/sh");
        kprintln!("On since: 1970-01-01 (UTC)");
    } else {
        kprintln!("Login    Name                 TTY      Idle   When         Where");
        let t = crate::rtc::now();
        let when = match t {
            Some(t) => format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute),
            None => "1970-01-01 00:00".to_string(),
        };
        kprintln!("root                          tty0      00:00  {}", when);
    }
}

pub fn cmd_readlink(rest: &str) -> () {
    let args = split_args(rest);
    let mut canonical = false;
    let mut canonical_existing = false;
    let mut canonical_missing = false;
    let mut no_newline = false;
    let mut quiet = false;
    let mut zero = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { operands.extend_from_slice(&args[i + 1..]); break; }
        if a == "-f" || a == "--canonicalize" { canonical = true; }
        else if a == "-e" || a == "--canonicalize-existing" { canonical = true; canonical_existing = true; }
        else if a == "-m" || a == "--canonicalize-missing" { canonical = true; canonical_missing = true; }
        else if a == "-n" || a == "--no-newline" { no_newline = true; }
        else if a == "-q" || a == "-s" || a == "--quiet" || a == "--silent" { quiet = true; }
        else if a == "-v" || a == "--verbose" { quiet = false; }
        else if a == "-z" || a == "--zero" { zero = true; }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'f' => canonical = true,
                    'e' => { canonical = true; canonical_existing = true; }
                    'm' => { canonical = true; canonical_missing = true; }
                    'n' => no_newline = true,
                    'q' | 's' => quiet = true,
                    'v' => quiet = false,
                    'z' => zero = true,
                    _ => { usage("readlink", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("readlink", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    let _ = canonical_missing;
    if operands.is_empty() { usage("readlink", "missing operand"); return; }
    for p in &operands {
        if canonical {
            let norm = normalize_path(p);
            if canonical_existing && !path_exists(&norm) {
                if !quiet { kprintln!("readlink: {}: No such file or directory", p); }
                continue;
            }
            if !canonical_missing && !canonical_existing {
                // -f: every component but the last must exist.
                let parent = match norm.rsplit_once('/') {
                    Some(("", _)) => "/",
                    Some((par, _)) => par,
                    None => ".",
                };
                if !path_exists(parent) {
                    if !quiet { kprintln!("readlink: {}: No such file or directory", p); }
                    continue;
                }
            }
            kprint!("{}", norm);
            if !no_newline { kprint!("{}", if zero { "\0" } else { "\n" }); }
        } else {
            match rsfs::stat(p) {
                Err(_) => { if !quiet { kprintln!("readlink: {}: No such file or directory", p); } }
                Ok(_) => { if !quiet { kprintln!("readlink: {}: Invalid argument", p); } }
            }
        }
    }
}

pub fn cmd_runcon(rest: &str) -> () {
    let args = split_args(rest);
    let mut ops: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { ops.extend_from_slice(&args[i + 1..]); break; }
        if a == "-u" || a == "--user" || a == "-r" || a == "--role" || a == "-t" || a == "--type" || a == "-l" || a == "--level" {
            i += 2;
            continue;
        }
        if a.starts_with('-') && a != "-" { i += 1; continue; }
        ops.push(a.clone());
        i += 1;
    }
    if ops.is_empty() {
        // Print the current (unconfined) context.
        kprintln!("unconfined_u:unconfined_r:unconfined_t:s0");
        return;
    }
    if ops.len() == 1 {
        usage("runcon", "missing operand");
        return;
    }
    kprintln!("runcon: failed to run command '{}': Operation not supported", ops[1]);
}

pub fn cmd_stty(rest: &str) -> () {
    let args = split_args(rest);
    let mut all = false;
    let mut save = false;
    let mut size = false;
    let mut ops: Vec<String> = Vec::new();
    for a in &args {
        if a == "--" { continue; }
        if a == "-a" || a == "--all" { all = true; }
        else if a == "-g" || a == "--save" { save = true; }
        else if a == "-F" || a == "--file" { }
        else if a.starts_with("--file=") { }
        else if a == "--help" || a == "--version" { kprintln!("Usage: stty [-a|--all] [-g|--save] [SETTING]..."); return; }
        else if a.starts_with('-') && a != "-" && a != "-F" {
            // Negated settings such as -echo or -icanon are accepted.
        } else {
            ops.push(a.clone());
        }
    }
    if args.iter().any(|a| a == "-F" || a == "--file") {
        // Consume the file operand as well; the console has a single tty.
        if args.iter().any(|a| a == "size") { size = true; }
    }
    if save {
        kprintln!("0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0");
        return;
    }
    if ops.iter().any(|a| a == "size") || size {
        kprintln!("24 80");
        return;
    }
    if all {
        kprintln!("speed 0 baud; rows 24; columns 80; line = 0;");
        kprintln!("intr = ^C; quit = ^\\; erase = ^?; kill = ^U; eof = ^D;");
        kprintln!("-parenb -parodd cs8 -hupcl -cstopb cread clocal -crtscts");
        kprintln!("-ignbrk -brkint -ignpar -parmrk -inpck -istrip -inlcr -igncr -icrnl -ixon -ixoff");
        kprintln!("-opost -isig -icanon -iexten -echo -echoe -echok -echonl -noflsh -tostop");
        return;
    }
    if ops.is_empty() {
        kprintln!("speed 0 baud; line = 0;");
        kprintln!("-brkint -imaxbel");
        kprintln!("-opost -isig -icanon -echo");
        return;
    }
    let mut recognized = false;
    for op in &ops {
        if op == "rows" || op == "cols" || op == "columns" || op == "row" || op == "col" {
            recognized = true;
        } else if op.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            recognized = true;
        } else {
            recognized = false;
            break;
        }
    }
    if !recognized {
        kprintln!("stty: invalid argument '{}'", ops.join(" "));
    }
}

// ---------------------------------------------------------------------------
// shred
// ---------------------------------------------------------------------------

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 { x = 0x9E37_79B9_7F4A_7C15; }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn fill_pattern(buf: &mut [u8], pass: usize, state: &mut u64) {
    if pass == 0 {
        for b in buf.iter_mut() { *b = 0; }
    } else {
        let mut i = 0usize;
        while i < buf.len() {
            let v = xorshift64(state).to_le_bytes();
            let n = (buf.len() - i).min(8);
            buf[i..i + n].copy_from_slice(&v[..n]);
            i += n;
        }
    }
}

pub fn cmd_shred(rest: &str) -> () {
    let args = split_args(rest);
    let mut iterations: usize = 3;
    let mut remove = false;
    let mut zero = false;
    let mut verbose = false;
    let mut size: Option<usize> = None;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { files.extend_from_slice(&args[i + 1..]); break; }
        if a == "-n" || a == "--iterations" {
            i += 1;
            if i >= args.len() { usage("shred", "option requires an argument -- 'n'"); return; }
            match args[i].parse::<usize>() {
                Ok(v) if v > 0 => iterations = v,
                _ => { kprintln!("shred: invalid number of passes: '{}'", args[i]); return; }
            }
        } else if let Some(v) = a.strip_prefix("--iterations=") {
            match v.parse::<usize>() { Ok(n) if n > 0 => iterations = n, _ => { kprintln!("shred: invalid number of passes: '{}'", v); return; } }
        } else if a.starts_with("-n") && a.len() > 2 {
            match a[2..].parse::<usize>() { Ok(n) if n > 0 => iterations = n, _ => { kprintln!("shred: invalid number of passes: '{}'", &a[2..]); return; } }
        } else if a == "-u" || a == "--remove" { remove = true; }
        else if a == "-z" || a == "--zero" { zero = true; }
        else if a == "-v" || a == "--verbose" { verbose = true; }
        else if a == "-f" || a == "--force" || a == "-x" || a == "--exact" { }
        else if a == "-s" || a == "--size" {
            i += 1;
            if i >= args.len() { usage("shred", "option requires an argument -- 's'"); return; }
            match parse_size(&args[i]) { Some(n) => size = Some(n as usize), None => { kprintln!("shred: invalid file size: '{}'", args[i]); return; } }
        } else if let Some(v) = a.strip_prefix("--size=") {
            match parse_size(v) { Some(n) => size = Some(n as usize), None => { kprintln!("shred: invalid file size: '{}'", v); return; } }
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'u' => remove = true,
                    'z' => zero = true,
                    'v' => verbose = true,
                    'f' | 'x' => {}
                    _ => { usage("shred", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("shred", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { usage("shred", "missing file operand"); return; }
    let passes = iterations + if zero { 1 } else { 0 };
    for f in &files {
        let (info, _) = match rsfs::stat(f) {
            Ok(v) => v,
            Err(e) => { kprintln!("shred: {}: {}", f, errno_message(e)); continue; }
        };
        if info.is_dir { kprintln!("shred: {}: Is a directory", f); continue; }
        let len = size.unwrap_or(info.size as usize);
        if len > 1_500_000 {
            kprintln!("shred: {}: File too large for the RustOS heap", f);
            continue;
        }
        let mut buf = Vec::with_capacity(len);
        buf.resize(len, 0u8);
        let mut state = 0x1234_5678_9ABC_DEF0u64 ^ (info.id as u64 + 1);
        for pass in 0..passes {
            let label = if zero && pass + 1 == passes { "(zero)" } else { "(random)" };
            fill_pattern(&mut buf, if zero && pass + 1 == passes { 0 } else { 1 }, &mut state);
            if verbose {
                kprintln!("shred: {}: pass {}/{} {}...", f, pass + 1, passes, label);
            }
            if let Err(e) = rsfs::write_file(f, &buf) {
                kprintln!("shred: {}: failed to open for writing: {}", f, errno_message(e));
                break;
            }
        }
        if remove {
            if verbose { kprintln!("shred: {}: removing", f); }
            if let Err(e) = rsfs::delete(f) {
                kprintln!("shred: {}: failed to remove: {}", f, errno_message(e));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// pathchk / numfmt / yes
// ---------------------------------------------------------------------------

pub fn cmd_pathchk(rest: &str) -> () {
    let args = split_args(rest);
    let mut ops: Vec<String> = Vec::new();
    let mut no_more = false;
    for a in &args {
        if !no_more && a == "--" { no_more = true; continue; }
        if !no_more && (a == "-p" || a == "--portability" || a == "-P" || a == "--posix") { continue; }
        if !no_more && (a == "--help" || a == "--version") { kprintln!("Usage: pathchk [OPTION]... NAME..."); return; }
        if !no_more && a.starts_with('-') && a != "-" {
            usage("pathchk", &format!("invalid option '{}'", a));
            return;
        }
        ops.push(a.clone());
    }
    if ops.is_empty() { usage("pathchk", "missing operand"); return; }
    for p in &ops {
        if p.is_empty() {
            kprintln!("pathchk: '': No such file or directory");
            continue;
        }
        if p.len() > 127 {
            kprintln!("pathchk: '{}': File name too long", p);
            continue;
        }
        let mut bad = false;
        for comp in p.split('/') {
            if comp.is_empty() || comp == "." || comp == ".." { continue; }
            if comp.as_bytes().len() > 32 {
                kprintln!("pathchk: '{}': File name too long", p);
                bad = true;
                break;
            }
            if comp.bytes().any(|b| b < 0x20 || b == b'\\') {
                kprintln!("pathchk: '{}': No such file or directory", p);
                bad = true;
                break;
            }
        }
        let _ = bad;
    }
}

struct NumfmtOpts {
    from: String,
    to: String,
    suffix: String,
    padding: Option<i32>,
    field: String,
    delimiter: Option<u8>,
    format: Option<String>,
    round: String,
    grouping: bool,
    invalid: String,
    header: usize,
    to_unit: f64,
    from_unit: f64,
    zero_terminated: bool,
}

fn fabs(x: f64) -> f64 { if x < 0.0 { -x } else { x } }
fn ftrunc(x: f64) -> f64 { (x as i64) as f64 }
fn ffloor(x: f64) -> f64 { let t = ftrunc(x); if x < t { t - 1.0 } else { t } }
fn fceil(x: f64) -> f64 { let t = ftrunc(x); if x > t { t + 1.0 } else { t } }
fn fround(x: f64) -> f64 { if x >= 0.0 { ffloor(x + 0.5) } else { fceil(x - 0.5) } }
fn fpow(base: f64, exp: i32) -> f64 {
    let mut r = 1.0f64;
    for _ in 0..exp { r *= base; }
    r
}

fn parse_f64(s: &str) -> Option<f64> {
    if s.is_empty() { return None; }
    let t = s.trim();
    let (neg, rest) = if let Some(r) = t.strip_prefix('-') { (true, r) }
        else if let Some(r) = t.strip_prefix('+') { (false, r) }
        else { (false, t) };
    let mut int_part = 0f64;
    let mut frac_part = 0f64;
    let mut frac_div = 1f64;
    let mut seen_digit = false;
    let mut seen_dot = false;
    for ch in rest.chars() {
        if ch == '.' && !seen_dot { seen_dot = true; continue; }
        if let Some(d) = ch.to_digit(10) {
            seen_digit = true;
            if seen_dot {
                frac_div *= 10.0;
                frac_part += d as f64 / frac_div;
            } else {
                int_part = int_part * 10.0 + d as f64;
            }
        } else {
            return None;
        }
    }
    if !seen_digit { return None; }
    let val = int_part + frac_part;
    Some(if neg { -val } else { val })
}

fn unit_multiplier(c: char, iec: bool) -> Option<f64> {
    let base: f64 = if iec { 1024.0 } else { 1000.0 };
    let exp = match c {
        'k' | 'K' => 1,
        'M' => 2,
        'G' => 3,
        'T' => 4,
        'P' => 5,
        'E' => 6,
        'Z' => 7,
        'Y' => 8,
        _ => return None,
    };
    Some(fpow(base, exp))
}

fn parse_numfmt_input(s: &str, from: &str, suffix: &str, unit: f64) -> Result<f64, ()> {
    let mut t = s;
    if !suffix.is_empty() {
        if let Some(stripped) = t.strip_suffix(suffix) {
            t = stripped;
        }
    }
    if t.is_empty() { return Err(()); }
    let iec = from == "iec" || from == "iec-i";
    let mut suffix_start = t.len();
    for (idx, ch) in t.char_indices().rev() {
        if ch.is_ascii_alphabetic() { suffix_start = idx; } else { break; }
    }
    let num_str = &t[..suffix_start];
    let suf = &t[suffix_start..];
    let mut val = parse_f64(num_str).ok_or(())?;
    if suf.is_empty() {
        return Ok(val * unit);
    }
    let bytes = suf.as_bytes();
    let mult = match &from[..] {
        "none" => return Err(()),
        "si" | "iec" => {
            if bytes.len() != 1 { return Err(()); }
            unit_multiplier(bytes[0] as char, iec).ok_or(())?
        }
        "iec-i" => {
            let exp = match bytes.first().copied() {
                Some(b'k') | Some(b'K') => 1,
                Some(b'M') => 2,
                Some(b'G') => 3,
                Some(b'T') => 4,
                Some(b'P') => 5,
                Some(b'E') => 6,
                Some(b'Z') => 7,
                Some(b'Y') => 8,
                _ => return Err(()),
            };
            if bytes.len() != 2 || (bytes[1] != b'i' && bytes[1] != b'I') { return Err(()); }
            fpow(1024.0, exp)
        }
        "auto" => {
            match bytes.len() {
                1 => {
                    let c = bytes[0] as char;
                    if c == 'K' || c == 'k' { 1000.0 }
                    else { unit_multiplier(c, false).ok_or(())? }
                }
                2 => {
                    let exp = match bytes[0] {
                        b'k' | b'K' => 1, b'M' => 2, b'G' => 3, b'T' => 4,
                        b'P' => 5, b'E' => 6, b'Z' => 7, b'Y' => 8,
                        _ => return Err(()),
                    };
                    if bytes[1] != b'i' && bytes[1] != b'I' { return Err(()); }
                    fpow(1024.0, exp)
                }
                _ => return Err(()),
            }
        }
        _ => return Err(()),
    };
    val *= mult;
    Ok(val * unit)
}

fn round_away(x: f64, mode: &str) -> f64 {
    match mode {
        "up" | "from-zero" => if x >= 0.0 { fceil(x) } else { ffloor(x) },
        "down" | "towards-zero" => if x >= 0.0 { ffloor(x) } else { fceil(x) },
        "nearest" => fround(x),
        _ => fround(x),
    }
}

fn format_scaled_value(val: f64, to: &str, round: &str, fmt: Option<&str>, suffix: &str) -> (String, String) {
    let (base, units): (f64, &[&str]) = match to {
        "si" => (1000.0, &["", "k", "M", "G", "T", "P", "E", "Z", "Y"]),
        "iec" => (1024.0, &["", "K", "M", "G", "T", "P", "E", "Z", "Y"]),
        "iec-i" => (1024.0, &["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"]),
        _ => (1.0, &[""]),
    };
    let neg = val < 0.0;
    let vabs = fabs(val);
    let mut v = vabs;
    let mut idx = 0usize;
    while idx + 1 < units.len() && v >= base {
        v /= base;
        idx += 1;
    }
    if fmt.is_none() && to != "none" {
        loop {
            let decimals = if idx == 0 { 0usize } else if v < 10.0 { 1usize } else { 0usize };
            let mut factor = 1.0f64;
            for _ in 0..decimals { factor *= 10.0; }
            let mut mode = round;
            if mode.is_empty() { mode = "from-zero"; }
            let r = round_away(v * factor, mode) / factor;
            if r >= base && idx + 1 < units.len() {
                idx += 1;
                v /= base;
                continue;
            }
            let unit = units[idx].to_string();
            let sign = if neg { "-" } else { "" };
            let body = if idx == 0 {
                if r == ftrunc(r) {
                    format!("{}{}", sign, r as i64)
                } else {
                    format!("{}{}", sign, r)
                }
            } else if r < 10.0 {
                format!("{}{:.1}", sign, r)
            } else {
                format!("{}{}", sign, r as i64)
            };
            let _ = suffix;
            return (body, unit);
        }
    }
    // `--format` or `--to=none` path: keep the scaled value and let the
    // caller apply printf-style formatting.
    let scaled = if to == "none" { val } else if fmt.is_some() {
        let mut mode = round;
        if mode.is_empty() { mode = "from-zero"; }
        // GNU applies the requested rounding at the format precision when
        // possible; approximate with the raw scaled value.
        let _ = mode;
        v
    } else { val };
    if let Some(f) = fmt {
        let mut out = String::new();
        let trimmed = f.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        if let Some(pct) = trimmed.find('%') {
            let spec = &trimmed[pct + 1..];
            let mut width = 0usize;
            let mut zero = false;
            let mut precision: Option<usize> = None;
            let mut j = 0usize;
            let sb = spec.as_bytes();
            while j < sb.len() && (sb[j] == b'-' || sb[j] == b'+' || sb[j] == b' ' || sb[j] == b'0' || sb[j] == b'#') {
                if sb[j] == b'0' { zero = true; }
                j += 1;
            }
            let ws = j;
            while j < sb.len() && sb[j].is_ascii_digit() { j += 1; }
            if j > ws { width = spec[ws..j].parse().unwrap_or(0); }
            let mut prec_given = false;
            if j < sb.len() && sb[j] == b'.' {
                j += 1;
                let ps = j;
                while j < sb.len() && sb[j].is_ascii_digit() { j += 1; }
                precision = spec[ps..j].parse().ok();
                prec_given = true;
            }
            let p = precision.unwrap_or(6);
            let value = if prec_given {
                let mut mode = round;
                if mode.is_empty() { mode = "from-zero"; }
                let mut factor = 1.0f64;
                for _ in 0..p { factor *= 10.0; }
                round_away(scaled * factor, mode) / factor
            } else { scaled };
            let num = format!("{:.*}", p, value);
            let num = if zero && width > num.len() {
                let zeros = "0".repeat(width - num.len());
                format!("{}{}", zeros, num)
            } else if width > num.len() {
                let pad = " ".repeat(width - num.len());
                format!("{}{}", pad, num)
            } else { num };
            out.push_str(&num);
        } else {
            out.push_str(&format!("{}", scaled));
        }
        return (out, units[idx].to_string());
    }
    (format!("{}", scaled), units[idx].to_string())
}

fn parse_fields(spec: &str, n: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        if part == "-" {
            for i in 0..n { out.push(i); }
        } else if let Some((a, b)) = part.split_once('-') {
            let start = if a.is_empty() { 1 } else { a.parse::<usize>().unwrap_or(1) };
            let end = if b.is_empty() { n } else { b.parse::<usize>().unwrap_or(n) };
            let mut i = start;
            while i <= end && i <= n { if i >= 1 { out.push(i - 1); } i += 1; }
        } else if let Ok(v) = part.parse::<usize>() {
            if v >= 1 && v <= n { out.push(v - 1); }
        }
    }
    out
}

fn convert_numfmt_token(tok: &str, o: &NumfmtOpts, invalid_ignored: &mut bool) -> String {
    let parsed = match parse_numfmt_input(tok, &o.from, &o.suffix, o.from_unit) {
        Ok(v) => v,
        Err(_) => {
            *invalid_ignored = true;
            return tok.to_string();
        }
    };
    let val = parsed * if o.to == "none" { 1.0 } else { 1.0 };
    let (mut num, unit) = if o.to == "none" {
        (format!("{}", val), String::new())
    } else {
        format_scaled_value(val / o.to_unit, &o.to, &o.round, o.format.as_deref(), &o.suffix)
    };
    if o.to == "none" && !o.suffix.is_empty() {
        num.push_str(&o.suffix);
    } else if !o.suffix.is_empty() && o.format.is_none() {
        // GNU places the custom suffix after the unit.
        num.push_str(&unit);
        num.push_str(&o.suffix);
        let padded = apply_padding(num, o.padding);
        return padded;
    }
    let combined = if o.to == "none" { num } else { format!("{}{}", num, unit) };
    apply_padding(combined, o.padding)
}

fn apply_padding(mut s: String, padding: Option<i32>) -> String {
    if let Some(p) = padding {
        let width = p.unsigned_abs() as usize;
        if s.len() < width {
            let pad = " ".repeat(width - s.len());
            if p >= 0 { s = format!("{}{}", pad, s); }
            else { s.push_str(&pad); }
        }
    }
    s
}

fn substitute_fields(line: &str, o: &NumfmtOpts) -> String {
    // Split keeping delimiter/whitespace runs intact.  For the default
    // whitespace delimiter, replace leading/trailing whitespace runs exactly.
    let mut fields: Vec<(usize, usize)> = Vec::new();
    if let Some(d) = o.delimiter {
        let mut start = 0usize;
        for seg in line.split(d as char) {
            fields.push((start, start + seg.len()));
            start += seg.len() + 1;
        }
    } else {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') { i += 1; }
            if i >= bytes.len() { break; }
            let start = i;
            while i < bytes.len() && bytes[i] != b' ' && bytes[i] != b'\t' { i += 1; }
            fields.push((start, i));
        }
    }
    if fields.is_empty() { return line.to_string(); }
    let selected: Vec<usize> = if o.field == "-" { (0..fields.len()).collect() } else { parse_fields(&o.field, fields.len()) };
    if selected.is_empty() { return line.to_string(); }
    let mut out = String::new();
    let mut pos = 0usize;
    for (idx, &(s, e)) in fields.iter().enumerate() {
        if !selected.contains(&idx) { continue; }
        out.push_str(&line[pos..s]);
        let mut ignored = false;
        let replaced = convert_numfmt_token(&line[s..e], o, &mut ignored);
        if ignored && o.invalid == "abort" {
            return line.to_string();
        }
        if ignored && o.invalid == "ignore" {
            out.push_str(&line[s..e]);
        } else {
            out.push_str(&replaced);
        }
        pos = e;
    }
    out.push_str(&line[pos..]);
    out
}

pub fn cmd_numfmt(rest: &str) -> () {
    let args = split_args(rest);
    let mut o = NumfmtOpts {
        from: "none".to_string(),
        to: "none".to_string(),
        suffix: String::new(),
        padding: None,
        field: "1".to_string(),
        delimiter: None,
        format: None,
        round: "from-zero".to_string(),
        grouping: false,
        invalid: "abort".to_string(),
        header: 0,
        to_unit: 1.0,
        from_unit: 1.0,
        zero_terminated: false,
    };
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { operands.extend_from_slice(&args[i + 1..]); break; }
        let need = |o: &str, i: &mut usize| -> Option<String> {
            *i += 1;
            if *i >= args.len() { usage("numfmt", &format!("option '{}' requires an argument", o)); None } else { Some(args[*i].clone()) }
        };
        if a == "--from" {
            if let Some(v) = need(a, &mut i) { o.from = v; }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--from=") { o.from = v.to_string(); }
        else if a == "--to" {
            if let Some(v) = need(a, &mut i) { o.to = v; }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--to=") { o.to = v.to_string(); }
        else if a == "--suffix" {
            if let Some(v) = need(a, &mut i) { o.suffix = v; }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--suffix=") { o.suffix = v.to_string(); }
        else if a == "--padding" {
            if let Some(v) = need(a, &mut i) {
                match v.parse::<i32>() { Ok(n) => o.padding = Some(n), Err(_) => { kprintln!("numfmt: invalid padding value '{}'", v); return; } }
            } else { return; }
        } else if let Some(v) = a.strip_prefix("--padding=") {
            match v.parse::<i32>() { Ok(n) => o.padding = Some(n), Err(_) => { kprintln!("numfmt: invalid padding value '{}'", v); return; } }
        } else if a == "-d" || a == "--delimiter" {
            if let Some(v) = need(a, &mut i) {
                let b = v.as_bytes();
                if b.len() != 1 { kprintln!("numfmt: the delimiter must be a single character"); return; }
                o.delimiter = Some(b[0]);
            } else { return; }
        } else if let Some(v) = a.strip_prefix("--delimiter=") {
            let b = v.as_bytes();
            if b.len() != 1 { kprintln!("numfmt: the delimiter must be a single character"); return; }
            o.delimiter = Some(b[0]);
        } else if a == "--field" {
            if let Some(v) = need(a, &mut i) { o.field = v; }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--field=") { o.field = v.to_string(); }
        else if a == "--format" {
            if let Some(v) = need(a, &mut i) { o.format = Some(v); }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--format=") { o.format = Some(v.to_string()); }
        else if a == "--round" {
            if let Some(v) = need(a, &mut i) { o.round = v; }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--round=") { o.round = v.to_string(); }
        else if a == "--invalid" {
            if let Some(v) = need(a, &mut i) { o.invalid = v; }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--invalid=") { o.invalid = v.to_string(); }
        else if a == "--header" { o.header = 1; }
        else if let Some(v) = a.strip_prefix("--header=") { o.header = v.parse().unwrap_or(1); }
        else if a == "--to-unit" {
            if let Some(v) = need(a, &mut i) { o.to_unit = parse_f64(&v).unwrap_or(1.0); }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--to-unit=") { o.to_unit = parse_f64(v).unwrap_or(1.0); }
        else if a == "--from-unit" {
            if let Some(v) = need(a, &mut i) { o.from_unit = parse_f64(&v).unwrap_or(1.0); }
            else { return; }
        } else if let Some(v) = a.strip_prefix("--from-unit=") { o.from_unit = parse_f64(v).unwrap_or(1.0); }
        else if a == "--grouping" { o.grouping = true; }
        else if a == "--debug" { }
        else if a == "-z" || a == "--zero-terminated" { o.zero_terminated = true; }
        else if a == "--help" {
            kprintln!("Usage: numfmt [OPTION]... [NUMBER]...");
            kprintln!("Reformat NUMBER(s), or the numbers from standard input if none are specified.");
            return;
        } else if a == "--version" { kprintln!("numfmt (RustOS coreutils) 0.3"); return; }
        else if a.starts_with('-') && a != "-" {
            usage("numfmt", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    let _ = o.grouping;
    if !operands.is_empty() {
        for op in &operands {
            let mut ignored = false;
            let out = convert_numfmt_token(op, &o, &mut ignored);
            if ignored {
                match o.invalid.as_str() {
                    "ignore" => kprintln!("{}", op),
                    _ => { kprintln!("numfmt: invalid number: '{}'", op); }
                }
            } else {
                kprintln!("{}", out);
            }
        }
        return;
    }
    let Some(data) = read_file("numfmt", "-") else { return; };
    let sep = if o.zero_terminated { b'\0' } else { b'\n' };
    let mut lines: Vec<&[u8]> = data.split(|&b| b == sep).collect();
    if !data.is_empty() && data.last() == Some(&sep) { lines.pop(); }
    for (idx, raw) in lines.iter().enumerate() {
        let line = String::from_utf8_lossy(raw);
        if idx < o.header {
            kprintln!("{}", line);
            continue;
        }
        let out = if o.field == "-" || o.field == "1" {
            // Default replaces whitespace-separated fields while preserving
            // surrounding whitespace.  For a single plain token this is exact.
            substitute_fields(&line, &o)
        } else {
            substitute_fields(&line, &o)
        };
        kprintln!("{}", out);
    }
}

pub fn cmd_yes(rest: &str) -> () {
    let args = split_args(rest);
    let mut words: Vec<String> = Vec::new();
    for a in &args {
        if a == "--help" { kprintln!("Usage: yes [STRING]..."); kprintln!("Repeatedly output a line with all specified STRING(s), or 'y'."); return; }
        if a == "--version" { kprintln!("yes (RustOS coreutils) 0.3"); return; }
        if a == "--" { continue; }
        if a.starts_with('-') && a.len() > 1 {
            usage("yes", &format!("invalid option '{}'", a));
            return;
        }
        words.push(a.clone());
    }
    let line = if words.is_empty() { "y".to_string() } else { words.join(" ") };
    // GNU yes is unbounded.  Because the RustOS shell is cooperative and
    // captures pipeline output in memory, bound the output to avoid an
    // unbreakable infinite loop; this is still far more than any consumer
    // such as `head` needs.
    // The pipeline engine buffers a stage's output before feeding it to the
    // next command and the kernel heap is only 2 MiB, so use a small bound.
    let max_bytes: usize = if crate::console_capturing() { 16 * 1024 } else { 16 * 1024 };
    let mut written = 0usize;
    let mut line_buf = String::with_capacity(line.len() + 1);
    line_buf.push_str(&line);
    line_buf.push('\n');
    while written + line_buf.len() <= max_bytes {
        kprint!("{}", line_buf);
        written += line_buf.len();
    }
}
