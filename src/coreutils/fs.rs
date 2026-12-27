//! Filesystem-oriented coreutils commands (ls, cp, mv, rm, df, du, ...).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use super::*;
use crate::rsfs::{self, FileInfo, FsError};
use crate::{kprint, kprintln};

fn list_entries(path: &str) -> Result<Vec<FileInfo>, FsError> {
    let mut v = Vec::new();
    rsfs::list_path(path, |e| v.push(*e))?;
    Ok(v)
}

fn path_exists(path: &str) -> bool {
    rsfs::stat(path).is_ok()
}

fn is_dir(path: &str) -> bool {
    matches!(rsfs::stat(path), Ok((i, _)) if i.is_dir)
}

fn same_path(a: &str, b: &str) -> bool {
    match (lexical_abs(a), lexical_abs(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

pub fn cmd_pwd(rest: &str) -> () {
    for a in split_args(rest) {
        if a == "-P" || a == "-L" || a == "--physical" || a == "--logical" {
            continue;
        }
        usage("pwd", &format!("invalid option '{}'", a));
        return;
    }
    match rsfs::cwd_path() {
        Ok(p) => kprintln!("{}", p),
        Err(e) => fs_error("pwd", "", e),
    }
}

fn strip_suffix(name: String, suffix: &str) -> String {
    if !suffix.is_empty() && name.len() > suffix.len() && name.ends_with(suffix) {
        name[..name.len() - suffix.len()].to_string()
    } else {
        name
    }
}

pub fn cmd_basename(rest: &str) -> () {
    let args = split_args(rest);
    let mut multiple = false;
    let mut suffix: Option<String> = None;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { operands.extend_from_slice(&args[i + 1..]); break; }
        if a == "-a" || a == "--multiple" { multiple = true; }
        else if a == "-s" || a == "--suffix" {
            i += 1;
            if i >= args.len() { usage("basename", "option requires an argument -- 's'"); return; }
            suffix = Some(args[i].clone());
            multiple = true;
        } else if let Some(v) = a.strip_prefix("--suffix=") {
            suffix = Some(v.to_string());
            multiple = true;
        } else if a.starts_with('-') && a != "-" {
            usage("basename", &format!("invalid option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("basename", "missing operand");
        return;
    }
    if !multiple && operands.len() > 2 {
        usage("basename", "extra operand");
        return;
    }
    if !multiple && operands.len() == 2 {
        let base = basename_of(&operands[0]);
        kprintln!("{}", strip_suffix(base, &operands[1]));
        return;
    }
    if !multiple && suffix.is_none() {
        kprintln!("{}", basename_of(&operands[0]));
        return;
    }
    for op in &operands {
        let mut base = basename_of(op);
        if let Some(s) = &suffix {
            base = strip_suffix(base, s);
        }
        kprintln!("{}", base);
    }
}

fn dirname_str(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let mut s = path;
    while s.len() > 1 && s.ends_with('/') {
        s = &s[..s.len() - 1];
    }
    if s == "/" {
        return "/".to_string();
    }
    match s.rfind('/') {
        None => ".".to_string(),
        Some(0) => "/".to_string(),
        Some(i) => {
            let mut d = &s[..i];
            while d.len() > 1 && d.ends_with('/') {
                d = &d[..d.len() - 1];
            }
            if d.is_empty() { "/".to_string() } else { d.to_string() }
        }
    }
}

pub fn cmd_dirname(rest: &str) -> () {
    let args = split_args(rest);
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-z" || a == "--zero" { /* newline output is retained */ }
        else if a.starts_with('-') && a != "-" {
            usage("dirname", &format!("invalid option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("dirname", "missing operand");
        return;
    }
    for op in operands {
        kprintln!("{}", dirname_str(&op));
    }
}

pub fn cmd_realpath(rest: &str) -> () {
    let args = split_args(rest);
    let mut missing_ok = false;
    let mut quiet = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-m" || a == "--canonicalize-missing" { missing_ok = true; }
        else if a == "-e" || a == "--canonicalize-existing" { missing_ok = false; }
        else if a == "-q" || a == "--quiet" { quiet = true; }
        else if a == "-s" || a == "--strip" || a == "-z" || a == "--zero" { /* lexical result */ }
        else if a.starts_with('-') && a != "-" {
            usage("realpath", &format!("invalid option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("realpath", "missing operand");
        return;
    }
    for op in operands {
        let Some(abs) = lexical_abs(&op) else {
            if !quiet { usage("realpath", "cannot resolve path"); }
            return;
        };
        if !missing_ok {
            if let Err(e) = rsfs::stat(&abs) {
                if !quiet { fs_error("realpath", &op, e); }
                continue;
            }
        }
        kprintln!("{}", abs);
    }
}

pub fn cmd_mkdir(rest: &str) -> () {
    let args = split_args(rest);
    let mut parents = false;
    let mut verbose = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--parents" { parents = true; }
        else if a == "--verbose" { verbose = true; }
        else if a == "-m" || a == "--mode" {
            i += 1;
            if i >= args.len() { usage("mkdir", "option requires an argument -- 'm'"); return; }
        } else if a.starts_with("--mode=") { /* mode is not modelled */ }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'p' => parents = true,
                    'v' => verbose = true,
                    'm' => {
                        // -m MODE consumes the next argument.
                        i += 1;
                        if i >= args.len() { usage("mkdir", "option requires an argument -- 'm'"); return; }
                        break;
                    }
                    _ => { usage("mkdir", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("mkdir", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("mkdir", "missing operand");
        return;
    }
    for path in operands {
        if parents {
            if let Ok((info, _)) = rsfs::stat(&path) {
                if info.is_dir {
                    continue;
                }
                kprintln!("mkdir: cannot create directory '{}': File exists", path);
                continue;
            }
            match rsfs::mkdir_all(&path) {
                Ok(_) => if verbose { kprintln!("mkdir: created directory '{}'", path); }
                Err(e) => kprintln!("mkdir: cannot create directory '{}': {}", path, errno_message(e)),
            }
        } else {
            match rsfs::mkdir(&path) {
                Ok(_) => if verbose { kprintln!("mkdir: created directory '{}'", path); }
                Err(e) => kprintln!("mkdir: cannot create directory '{}': {}", path, errno_message(e)),
            }
        }
    }
}

pub fn cmd_rmdir(rest: &str) -> () {
    let args = split_args(rest);
    let mut parents = false;
    let mut verbose = false;
    let mut ignore_nonempty = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--parents" { parents = true; }
        else if a == "--verbose" { verbose = true; }
        else if a == "--ignore-fail-on-non-empty" { ignore_nonempty = true; }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'p' => parents = true,
                    'v' => verbose = true,
                    _ => { usage("rmdir", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("rmdir", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("rmdir", "missing operand");
        return;
    }
    for path in operands {
        let mut cur = path.clone();
        loop {
            match rsfs::rmdir(&cur) {
                Ok(()) => {
                    if verbose { kprintln!("rmdir: removing directory, '{}'", cur); }
                }
                Err(e) => {
                    if !(ignore_nonempty && e == FsError::DirectoryNotEmpty) {
                        kprintln!("rmdir: failed to remove '{}': {}", cur, errno_message(e));
                    }
                    break;
                }
            }
            if !parents { break; }
            let parent = dirname_str(&cur);
            if parent == "." || parent == "/" || parent == cur { break; }
            cur = parent;
        }
    }
}

fn remove_recursive(path: &str, verbose: bool) -> bool {
    let entries = match list_entries(path) {
        Ok(v) => v,
        Err(e) => {
            fs_error("rm", path, e);
            return false;
        }
    };
    let mut ok = true;
    for e in entries {
        let name = e.name_str();
        let child = join_path(path, name);
        if e.is_dir {
            if !remove_recursive(&child, verbose) { ok = false; }
        } else {
            match rsfs::delete(&child) {
                Ok(()) => if verbose { kprintln!("removed '{}'", child); }
                Err(er) => { fs_error("rm", &child, er); ok = false; }
            }
        }
    }
    match rsfs::rmdir(path) {
        Ok(()) => {
            if verbose { kprintln!("removed directory '{}'", path); }
            ok
        }
        Err(e) => {
            fs_error("rm", path, e);
            false
        }
    }
}

pub fn cmd_rm(rest: &str) -> () {
    let args = split_args(rest);
    let mut force = false;
    let mut recursive = false;
    let mut dir_ok = false;
    let mut verbose = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--force" { force = true; }
        else if a == "--recursive" { recursive = true; }
        else if a == "--dir" { dir_ok = true; }
        else if a == "--verbose" { verbose = true; }
        else if a == "--preserve-root" || a == "--one-file-system" { /* accepted */ }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'f' => force = true,
                    'r' | 'R' => recursive = true,
                    'd' => dir_ok = true,
                    'v' => verbose = true,
                    'i' | 'I' => { /* no interactive prompt in kernel shell */ }
                    _ => { usage("rm", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("rm", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        if !force { usage("rm", "missing operand"); }
        return;
    }
    for path in operands {
        let trimmed = path.trim_end_matches('/');
        let last = trimmed.rsplit('/').next().unwrap_or("");
        if path == "/" || last == "." || last == ".." || trimmed.is_empty() {
            if recursive || dir_ok {
                kprintln!("rm: refusing to remove '.' or '..' directory: skipping '{}'", path);
            } else {
                kprintln!("rm: cannot remove '{}': Is a directory", path);
            }
            continue;
        }
        let (info, _) = match rsfs::stat(&path) {
            Ok(v) => v,
            Err(FsError::NotFound) => {
                if !force { kprintln!("rm: cannot remove '{}': No such file or directory", path); }
                continue;
            }
            Err(e) => {
                kprintln!("rm: cannot remove '{}': {}", path, errno_message(e));
                continue;
            }
        };
        if info.is_dir {
            if recursive {
                // Never delete the current working directory or one of its
                // ancestors: RSFS guards this at rmdir time, but refuse up
                // front so the directory contents are not removed first.
                let cwd = rsfs::cwd_path().unwrap_or_else(|_| "/".to_string());
                let abs = lexical_abs(&path).unwrap_or_else(|| path.clone());
                if abs == "/" || cwd == abs || cwd.starts_with(&(abs.clone() + "/")) {
                    kprintln!("rm: refusing to remove '{}': it is in use", path);
                    continue;
                }
                remove_recursive(&path, verbose);
            } else if dir_ok {
                match rsfs::rmdir(&path) {
                    Ok(()) => if verbose { kprintln!("removed directory '{}'", path); }
                    Err(e) => kprintln!("rm: cannot remove '{}': {}", path, errno_message(e)),
                }
            } else {
                kprintln!("rm: cannot remove '{}': Is a directory", path);
            }
        } else {
            match rsfs::delete(&path) {
                Ok(()) => if verbose { kprintln!("removed '{}'", path); }
                Err(e) => kprintln!("rm: cannot remove '{}': {}", path, errno_message(e)),
            }
        }
    }
}

fn copy_dir(src: &str, target: &str, preserve: bool) -> Result<(), FsError> {
    if !is_dir(target) {
        rsfs::mkdir_all(target)?;
    }
    let entries = list_entries(src)?;
    for e in entries {
        let name = e.name_str();
        let s = join_path(src, name);
        let t = join_path(target, name);
        if e.is_dir {
            copy_dir(&s, &t, preserve)?;
            if preserve { rsfs::set_metadata(&t, Some(e.mode), Some(e.uid), Some(e.gid))?; }
        } else {
            rsfs::copy_file(&s, &t)?;
            if preserve { rsfs::set_metadata(&t, Some(e.mode), Some(e.uid), Some(e.gid))?; }
        }
    }
    Ok(())
}

pub fn cmd_cp(rest: &str) -> () {
    let args = split_args(rest);
    let mut recursive = false;
    let mut no_clobber = false;
    let mut verbose = false;
    let mut no_target_dir = false;
    let mut preserve = false;
    let mut target_dir: Option<String> = None;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--recursive" { recursive = true; }
        else if a == "--no-clobber" { no_clobber = true; }
        else if a == "--verbose" { verbose = true; }
        else if a == "--preserve" || a == "-p" { preserve = true; }
        else if a == "-a" || a == "--archive" { recursive = true; preserve = true; }
        else if a.starts_with("--preserve=") { preserve = true; }
        else if a == "--force" || a == "--interactive" || a == "--no-target-directory" {
            if a == "--no-target-directory" { no_target_dir = true; }
        }
        else if a == "-t" || a == "--target-directory" {
            i += 1;
            if i >= args.len() { usage("cp", "option requires an argument -- 't'"); return; }
            target_dir = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--target-directory=") {
            target_dir = Some(v.to_string());
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let mut j = 1usize;
            let bytes = a.as_bytes();
            while j < bytes.len() {
                match bytes[j] as char {
                    'r' | 'R' => recursive = true,
                    'n' => no_clobber = true,
                    'v' => verbose = true,
                    'f' | 'i' => {},
                    'p' => preserve = true,
                    'a' => { recursive = true; preserve = true; },
                    'T' => no_target_dir = true,
                    't' => {
                        let restopt = &a[j + 1..];
                        if !restopt.is_empty() {
                            target_dir = Some(restopt.to_string());
                        } else {
                            i += 1;
                            if i >= args.len() { usage("cp", "option requires an argument -- 't'"); return; }
                            target_dir = Some(args[i].clone());
                        }
                        break;
                    }
                    other => { usage("cp", &format!("invalid option -- '{}'", other)); return; }
                }
                j += 1;
            }
        } else if a.starts_with('-') && a != "-" {
            usage("cp", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    let using_target_dir = target_dir.is_some();
    let (sources, dest): (Vec<String>, String) = if let Some(td) = target_dir {
        (operands, td)
    } else {
        if operands.len() < 2 {
            if operands.is_empty() { usage("cp", "missing file operand"); }
            else { usage("cp", "missing destination file operand after operand"); }
            return;
        }
        let d = operands.pop().unwrap();
        (operands, d)
    };
    if sources.is_empty() {
        usage("cp", "missing file operand");
        return;
    }
    let dest_is_dir = is_dir(&dest);
    if sources.len() > 1 && !dest_is_dir {
        usage("cp", &format!("target '{}' is not a directory", dest));
        return;
    }
    let dest_exists = path_exists(&dest);
    for src in &sources {
        let info = match rsfs::stat(src) {
            Ok((i, _)) => i,
            Err(e) => {
                kprintln!("cp: cannot stat '{}': {}", src, errno_message(e));
                continue;
            }
        };
        let target = if using_target_dir || (dest_is_dir && !no_target_dir) {
            if !dest_is_dir {
                kprintln!("cp: target '{}' is not a directory", dest);
                continue;
            }
            join_path(&dest, &basename_of(src))
        } else {
            dest.clone()
        };
        if no_clobber && (path_exists(&target) || (dest_exists && !dest_is_dir && target == dest)) {
            continue;
        }
        if same_path(src, &target) {
            kprintln!("cp: '{}' and '{}' are the same file", src, target);
            continue;
        }
        if info.is_dir {
            if !recursive {
                kprintln!("cp: -r not specified; omitting directory '{}'", src);
                continue;
            }
            let abs_src = lexical_abs(src).unwrap_or_else(|| src.clone());
            let abs_tgt = lexical_abs(&target).unwrap_or_else(|| target.clone());
            if abs_tgt == abs_src || abs_tgt.starts_with(&(abs_src.clone() + "/")) {
                kprintln!("cp: cannot copy a directory, '{}', into itself, '{}'", src, target);
                continue;
            }
            match copy_dir(src, &target, preserve) {
                Ok(()) => if verbose { kprintln!("'{}' -> '{}'", src, target); }
                Err(e) => kprintln!("cp: cannot copy '{}' to '{}': {}", src, target, errno_message(e)),
            }
        } else {
            match rsfs::copy_file(src, &target) {
                Ok(()) => {
                    if preserve { let _ = rsfs::set_metadata(&target, Some(info.mode), Some(info.uid), Some(info.gid)); }
                    if verbose { kprintln!("'{}' -> '{}'", src, target); }
                }
                Err(e) => kprintln!("cp: cannot create regular file '{}': {}", target, errno_message(e)),
            }
        }
    }
}

pub fn cmd_mv(rest: &str) -> () {
    let args = split_args(rest);
    let mut no_clobber = false;
    let mut verbose = false;
    let mut no_target_dir = false;
    let mut target_dir: Option<String> = None;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--no-clobber" { no_clobber = true; }
        else if a == "--verbose" { verbose = true; }
        else if a == "--force" || a == "--interactive" { /* accepted */ }
        else if a == "--no-target-directory" { no_target_dir = true; }
        else if a == "-t" || a == "--target-directory" {
            i += 1;
            if i >= args.len() { usage("mv", "option requires an argument -- 't'"); return; }
            target_dir = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--target-directory=") {
            target_dir = Some(v.to_string());
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let bytes = a.as_bytes();
            let mut j = 1usize;
            while j < bytes.len() {
                match bytes[j] as char {
                    'n' => no_clobber = true,
                    'v' => verbose = true,
                    'f' | 'i' => {}
                    'T' => no_target_dir = true,
                    't' => {
                        let restopt = &a[j + 1..];
                        if !restopt.is_empty() { target_dir = Some(restopt.to_string()); }
                        else {
                            i += 1;
                            if i >= args.len() { usage("mv", "option requires an argument -- 't'"); return; }
                            target_dir = Some(args[i].clone());
                        }
                        break;
                    }
                    other => { usage("mv", &format!("invalid option -- '{}'", other)); return; }
                }
                j += 1;
            }
        } else if a.starts_with('-') && a != "-" {
            usage("mv", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    let using_target_dir = target_dir.is_some();
    let (sources, dest): (Vec<String>, String) = if let Some(td) = target_dir {
        (operands, td)
    } else {
        if operands.len() < 2 {
            if operands.is_empty() { usage("mv", "missing file operand"); }
            else { usage("mv", "missing destination file operand after operand"); }
            return;
        }
        let d = operands.pop().unwrap();
        (operands, d)
    };
    if sources.is_empty() {
        usage("mv", "missing file operand");
        return;
    }
    let dest_is_dir = is_dir(&dest);
    if sources.len() > 1 && !dest_is_dir {
        usage("mv", &format!("target '{}' is not a directory", dest));
        return;
    }
    for src in &sources {
        if let Err(e) = rsfs::stat(src) {
            kprintln!("mv: cannot stat '{}': {}", src, errno_message(e));
            continue;
        }
        let target = if using_target_dir || (dest_is_dir && !no_target_dir) {
            join_path(&dest, &basename_of(src))
        } else {
            dest.clone()
        };
        if same_path(src, &target) {
            kprintln!("mv: '{}' and '{}' are the same file", src, target);
            continue;
        }
        if no_clobber && path_exists(&target) {
            continue;
        }
        if path_exists(&target) && is_dir(&target) {
            kprintln!("mv: cannot move '{}' to '{}': File exists", src, target);
            continue;
        }
        match rsfs::rename(src, &target) {
            Ok(()) => if verbose { kprintln!("renamed '{}' -> '{}'", src, target); }
            Err(e) => kprintln!("mv: cannot move '{}' to '{}': {}", src, target, errno_message(e)),
        }
    }
}

pub fn cmd_touch(rest: &str) -> () {
    let args = split_args(rest);
    let mut no_create = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--no-create" { no_create = true; }
        else if a == "--date" || a == "-d" || a == "--reference" || a == "-r" || a == "-t" {
            i += 1;
            if i >= args.len() { usage("touch", "option requires an argument"); return; }
        } else if a.starts_with("--date=") || a.starts_with("--reference=") { }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let bytes = a.as_bytes();
            let mut j = 1usize;
            while j < bytes.len() {
                match bytes[j] as char {
                    'c' => no_create = true,
                    'a' | 'm' | 'h' => {}
                    'd' | 'r' | 't' => {
                        i += 1;
                        if i >= args.len() { usage("touch", "option requires an argument"); return; }
                        break;
                    }
                    other => { usage("touch", &format!("invalid option -- '{}'", other)); return; }
                }
                j += 1;
            }
        } else if a.starts_with('-') && a != "-" {
            usage("touch", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("touch", "missing file operand");
        return;
    }
    for path in operands {
        if no_create && !path_exists(&path) {
            continue;
        }
        if let Err(e) = rsfs::touch(&path) {
            kprintln!("touch: cannot touch '{}': {}", path, errno_message(e));
        }
    }
}

fn stat_perms(info: &FileInfo) -> String {
    permission_string(info.mode, info.is_dir)
}

fn stat_raw_mode(info: &FileInfo) -> u32 {
    (if info.is_dir { 0o040000 } else { 0o100000 }) | (info.mode as u32 & 0o7777)
}

fn id_name(id: u32) -> String {
    if id == 0 { "root".to_string() } else { format!("{}", id) }
}

fn format_stat(fmt: &str, path: &str, info: &FileInfo, blocks: u32) -> String {
    let dt = info_to_datetime(info);
    let full_time = format_date(&dt, "%Y-%m-%d %H:%M:%S.000000000 +0000");
    let mut out = String::new();
    let bytes = fmt.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push('\n'),
                b't' => out.push('\t'),
                b'r' => out.push('\r'),
                b'\\' => out.push('\\'),
                b'"' => out.push('"'),
                other => { out.push('\\'); out.push(other as char); }
            }
            i += 1;
            continue;
        }
        if bytes[i] != b'%' {
            if bytes[i] < 0x80 {
                out.push(bytes[i] as char);
                i += 1;
            } else {
                let ch = fmt[i..].chars().next().unwrap_or('?');
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        i += 1;
        if i >= bytes.len() { out.push('%'); break; }
        let spec = bytes[i] as char;
        i += 1;
        match spec {
            '%' => out.push('%'),
            'n' => out.push_str(path),
            'N' => { let _ = write!(out, "'{}'", path); }
            's' => { let _ = write!(out, "{}", info.size); }
            'b' => { let _ = write!(out, "{}", blocks); }
            'B' => out.push_str("512"),
            'f' => { let _ = write!(out, "{:x}", stat_raw_mode(info)); }
            'a' => { let _ = write!(out, "{:o}", stat_raw_mode(info) & 0o7777); }
            'A' => out.push_str(&stat_perms(info)),
            'F' => out.push_str(if info.is_dir { "directory" } else { "regular file" }),
            'h' => out.push('1'),
            'u' => { let _ = write!(out, "{}", info.uid); }
            'g' => { let _ = write!(out, "{}", info.gid); }
            'U' => out.push_str(&id_name(info.uid)),
            'G' => out.push_str(&id_name(info.gid)),
            'i' => { let _ = write!(out, "{}", info.id); }
            'd' => out.push('0'),
            'D' => out.push('0'),
            't' => out.push('0'),
            'T' => out.push('0'),
            'y' | 'x' => out.push_str(&full_time),
            'Y' | 'X' => { let _ = write!(out, "{}", crate::rtc::to_unix(&dt)); }
            'z' | 'Z' | 'w' | 'W' | 'C' => out.push('-'),
            other => { out.push('%'); out.push(other); }
        }
    }
    out
}

pub fn cmd_stat(rest: &str) -> () {
    let args = split_args(rest);
    let mut format: Option<String> = None;
    let mut printf_mode = false;
    let mut terse = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-c" || a == "--format" || a == "--printf" {
            let is_printf = a == "--printf";
            i += 1;
            if i >= args.len() { usage("stat", "option requires an argument -- 'c'"); return; }
            format = Some(args[i].clone());
            printf_mode = is_printf;
        } else if let Some(v) = a.strip_prefix("--format=") {
            format = Some(v.to_string());
            printf_mode = false;
        } else if let Some(v) = a.strip_prefix("--printf=") {
            format = Some(v.to_string());
            printf_mode = true;
        } else if a == "-t" || a == "--terse" {
            terse = true;
        } else if a == "-L" || a == "--dereference" || a == "--" {
            // no symlinks in RSFS
        } else if a.starts_with('-') && a != "-" {
            usage("stat", &format!("invalid option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("stat", "missing operand");
        return;
    }
    for path in operands {
        let (info, blocks) = match rsfs::stat(&path) {
            Ok(v) => v,
            Err(e) => {
                kprintln!("stat: cannot statx '{}': {}", path, errno_message(e));
                continue;
            }
        };
        if let Some(f) = &format {
            let rendered = format_stat(f, &path, &info, blocks);
            if printf_mode { kprint!("{}", rendered); } else { kprintln!("{}", rendered); }
        } else if terse {
            kprintln!("{} {} {} {:x} {} {} {} {} {} {} {}", path, info.size, blocks, stat_raw_mode(&info),
                0, 0, 0, info.id, 0, info.size, info_time_string(&info));
        } else {
            let dt = info_to_datetime(&info);
            kprintln!("  File: {}", path);
            kprintln!(
                "  Size: {:<10} Blocks: {:<10} IO Block: 512    {}",
                info.size, blocks, if info.is_dir { "directory" } else { "regular file" }
            );
            kprintln!("Device: 0,0\tInode: {}    Links: 1", info.id);
            kprintln!("Access: (0{:o}/{})  Uid: ({:>5}/{:>8})   Gid: ({:>5}/{:>8})",
                stat_raw_mode(&info) & 0o7777, stat_perms(&info),
                info.uid, id_name(info.uid), info.gid, id_name(info.gid));
            kprintln!("Modify: {}", format_date(&dt, "%Y-%m-%d %H:%M:%S.000000000 +0000"));
        }
    }
}

pub fn cmd_df(rest: &str) -> () {
    let args = split_args(rest);
    let mut human = false;
    let mut unit_kb = 1u64; // 1 = 1K blocks (default), 1024 = 1M blocks
    let mut paths: Vec<String> = Vec::new();
    for a in &args {
        match a.as_str() {
            "-h" | "--human-readable" => human = true,
            "-k" => unit_kb = 1,
            "-m" => unit_kb = 1024,
            "-P" | "--portability" => {}
            "-T" | "--print-type" => {}
            "--" => {}
            s if s.starts_with('-') && s.len() > 1 => {
                if s.starts_with("--block-size=") { /* ignored */ }
                else { usage("df", &format!("invalid option '{}'", s)); return; }
            }
            s => paths.push(s.to_string()),
        }
    }
    let s = match rsfs::stats() {
        Ok(s) => s,
        Err(e) => { fs_error("df", "", e); return; }
    };
    let total_kb = s.total_blocks as u64 / 2;
    let used_kb = s.used_blocks as u64 / 2;
    let avail_kb = s.free_blocks as u64 / 2;
    let denom = used_kb + avail_kb;
    let pct = if denom == 0 { 0 } else { (used_kb * 100 + denom - 1) / denom };
    if human {
        kprintln!("{:<14} {:>10} {:>10} {:>10} {:>4} {:<10}", "Filesystem", "Size", "Used", "Avail", "Use%", "Mounted on");
        kprintln!("{:<14} {:>10} {:>10} {:>10} {:>4} {:<10}", "RSFS",
            human_size(total_kb * 1024), human_size(used_kb * 1024),
            human_size(avail_kb * 1024), format!("{}%", pct), "/");
    } else {
        let div = unit_kb;
        let total = total_kb / div;
        let used = used_kb / div;
        let avail = avail_kb / div;
        let header = if unit_kb == 1 { "1K-blocks" } else { "1M-blocks" };
        kprintln!("{:<14} {:>10} {:>10} {:>10} {:>4} {:<10}", "Filesystem", header, "Used", "Available", "Use%", "Mounted on");
        kprintln!("{:<14} {:>10} {:>10} {:>10} {:>4} {:<10}", "RSFS", total, used, avail, format!("{}%", pct), "/");
    }
    let _ = paths;
}

fn du_entry(path: &str, show_all: bool, apparent: bool, out: &mut Vec<(u64, String)>) -> Result<u64, FsError> {
    let (info, blocks) = rsfs::stat(path)?;
    if !info.is_dir {
        let sz = if apparent { info.size as u64 } else { blocks as u64 * 512 };
        if show_all {
            out.push((sz, path.to_string()));
        }
        return Ok(sz);
    }
    let entries = list_entries(path)?;
    let mut total = 0u64;
    for e in entries {
        let name = e.name_str();
        let child = join_path(path, name);
        if e.is_dir {
            let sub = du_entry(&child, show_all, apparent, out)?;
            total += sub;
        } else {
            let blocks = rsfs::stat(&child).map(|(_, b)| b).unwrap_or(0);
            let sz = if apparent { e.size as u64 } else { blocks as u64 * 512 };
            total += sz;
            if show_all {
                out.push((sz, child.clone()));
            }
        }
    }
    out.push((total, path.to_string()));
    Ok(total)
}

pub fn cmd_du(rest: &str) -> () {
    let args = split_args(rest);
    let mut show_all = false;
    let mut human = false;
    let mut summary = false;
    let mut total_line = false;
    let mut bytes_mode = false;
    let mut kib = false;
    let mut mib = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--all" { show_all = true; }
        else if a == "--human-readable" { human = true; }
        else if a == "--summarize" { summary = true; }
        else if a == "--total" { total_line = true; }
        else if a == "--bytes" { bytes_mode = true; }
        else if a == "--block-size" || a == "--max-depth" {
            i += 1;
            if i >= args.len() { usage("du", "option requires an argument"); return; }
        } else if a.starts_with("--block-size=") || a.starts_with("--max-depth=") || a == "--one-file-system" { }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let bytes = a.as_bytes();
            let mut j = 1usize;
            while j < bytes.len() {
                match bytes[j] as char {
                    'a' => show_all = true,
                    'h' => human = true,
                    's' => summary = true,
                    'c' => total_line = true,
                    'b' => bytes_mode = true,
                    'k' => kib = true,
                    'm' => mib = true,
                    'x' => {}
                    'd' => {
                        i += 1;
                        if i >= args.len() { usage("du", "option requires an argument -- 'd'"); return; }
                        break;
                    }
                    'B' => {
                        // -B SIZE may be attached or separate; accept.
                        if j + 1 == bytes.len() {
                            i += 1;
                            if i >= args.len() { usage("du", "option requires an argument -- 'B'"); return; }
                        }
                        break;
                    }
                    other => { usage("du", &format!("invalid option -- '{}'", other)); return; }
                }
                j += 1;
            }
        } else if a.starts_with('-') && a != "-" {
            usage("du", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    let _ = kib;
    if operands.is_empty() {
        operands.push(".".to_string());
    }
    let mut grand = 0u64;
    let mut all_lines: Vec<(u64, String)> = Vec::new();
    for op in operands {
        let before = all_lines.len();
        match du_entry(&op, show_all, bytes_mode, &mut all_lines) {
            Ok(sz) => {
                grand += sz;
                if all_lines.len() == before {
                    all_lines.push((sz, op.clone()));
                }
                if summary {
                    let slice = &all_lines[before..];
                    if let Some(last) = slice.last() {
                        let total = last.0;
                        all_lines.truncate(before);
                        all_lines.push((total, op.clone()));
                    }
                }
            }
            Err(e) => {
                kprintln!("du: cannot access '{}': {}", op, errno_message(e));
            }
        }
    }
    if total_line {
        all_lines.push((grand, "total".to_string()));
    }
    for (bytes, path) in all_lines {
        let val = if human {
            if bytes == 0 { "0".to_string() } else { human_size(((bytes + 1023) / 1024) * 1024) }
        } else if bytes_mode {
            format!("{}", bytes)
        } else if mib {
            format!("{}", (bytes + 1024 * 1024 - 1) / (1024 * 1024))
        } else {
            // default and -k: 1K blocks, rounding up
            format!("{}", (bytes + 1023) / 1024)
        };
        kprintln!("{}\t{}", val, path);
    }
}

pub fn cmd_mktemp(rest: &str) -> () {
    let args = split_args(rest);
    let mut make_dir = false;
    let mut dir: Option<String> = None;
    let mut template: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            if let Some(t) = args.get(i + 1) { template = Some(t.clone()); }
            break;
        }
        if a == "-d" || a == "--directory" { make_dir = true; }
        else if a == "-p" || a == "--tmpdir" {
            i += 1;
            if i >= args.len() { usage("mktemp", "option requires an argument -- 'p'"); return; }
            dir = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--tmpdir=") {
            dir = Some(v.to_string());
        } else if a == "-q" || a == "--quiet" || a == "-t" || a == "--dry-run" { }
        else if a.starts_with('-') && a != "-" {
            usage("mktemp", &format!("invalid option '{}'", a));
            return;
        } else if template.is_none() {
            template = Some(a.clone());
        } else {
            usage("mktemp", "too many templates");
            return;
        }
        i += 1;
    }
    let mut tmpl = template.unwrap_or_else(|| "tmp.XXXXXXXXXX".to_string());
    if let Some(d) = dir {
        if !tmpl.contains('/') {
            tmpl = join_path(&d, &tmpl);
        }
    }
    let bytes = tmpl.as_bytes();
    let mut xstart = bytes.len();
    while xstart > 0 && bytes[xstart - 1] == b'X' {
        xstart -= 1;
    }
    let xcount = bytes.len() - xstart;
    if xcount < 3 {
        usage("mktemp", "too few X's in template");
        return;
    }
    let prefix = &tmpl[..xstart];
    let now = crate::rtc::now().map(|t| crate::rtc::to_unix(&t)).unwrap_or(0) as u64;
    let mut state = now.rotate_left(21) ^ crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A_1234_5678;
    if state == 0 { state = 0xDEAD_BEEF_CAFE_BABE; }
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    for _ in 0..100 {
        let mut candidate = prefix.to_string();
        for _ in 0..xcount {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            candidate.push(ALPHABET[(state % ALPHABET.len() as u64) as usize] as char);
        }
        if path_exists(&candidate) { continue; }
        let res = if make_dir { rsfs::mkdir(&candidate).map(|_| ()) } else { rsfs::write_file(&candidate, b"") };
        match res {
            Ok(()) => { kprintln!("{}", candidate); return; }
            Err(FsError::AlreadyExists) => continue,
            Err(e) => { usage("mktemp", &format!("failed to create file via template '{}': {}", tmpl, errno_message(e))); return; }
        }
    }
    usage("mktemp", "failed to create file via template");
}

pub fn cmd_truncate(rest: &str) -> () {
    let args = split_args(rest);
    let mut no_create = false;
    let mut size_spec: Option<String> = None;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-c" || a == "--no-create" { no_create = true; }
        else if a == "-s" || a == "--size" {
            i += 1;
            if i >= args.len() { usage("truncate", "option requires an argument -- 's'"); return; }
            size_spec = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--size=") {
            size_spec = Some(v.to_string());
        } else if let Some(v) = a.strip_prefix("-s") {
            size_spec = Some(v.to_string());
        } else if a == "-o" || a == "--io-blocks" { /* accepted, treated as bytes */ }
        else if a.starts_with('-') && a != "-" {
            usage("truncate", &format!("invalid option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    let Some(spec) = size_spec else {
        usage("truncate", "you must specify either '--size' or '--reference'");
        return;
    };
    if operands.is_empty() {
        usage("truncate", "missing file operand");
        return;
    }
    for path in operands {
        let existing = match rsfs::stat(&path) {
            Ok((info, _)) => {
                if info.is_dir {
                    kprintln!("truncate: cannot open '{}' for writing: Is a directory", path);
                    continue;
                }
                Some(info.size as u64)
            }
            Err(FsError::NotFound) => {
                if no_create { continue; }
                None
            }
            Err(e) => {
                kprintln!("truncate: cannot open '{}' for writing: {}", path, errno_message(e));
                continue;
            }
        };
        let old = existing.unwrap_or(0);
        let target = match compute_truncate_size(&spec, old) {
            Some(v) => v,
            None => {
                kprintln!("truncate: invalid number '{}'", spec);
                return;
            }
        };
        if target > 32 * 1024 * 1024 {
            kprintln!("truncate: cannot resize '{}' to {} bytes (limit 32 MiB)", path, target);
            continue;
        }
        let mut data = if existing.is_some() {
            match rsfs::read_vec(&path) {
                Ok(v) => v,
                Err(e) => { kprintln!("truncate: failed to read '{}': {}", path, errno_message(e)); continue; }
            }
        } else {
            Vec::new()
        };
        data.resize(target as usize, 0);
        if let Err(e) = rsfs::write_file(&path, &data) {
            kprintln!("truncate: failed to resize '{}': {}", path, errno_message(e));
        }
    }
}

fn compute_truncate_size(spec: &str, old: u64) -> Option<u64> {
    let bytes = spec.as_bytes();
    if bytes.is_empty() { return None; }
    let mut i = 0usize;
    let mode = bytes[0];
    let op: Option<u8> = match mode {
        b'+' | b'-' | b'<' | b'>' | b'/' => { i = 1; Some(mode) }
        _ => None,
    };
    let mut j = i;
    while j < bytes.len() && bytes[j].is_ascii_digit() { j += 1; }
    let num_part = &spec[i..j];
    let suffix = &spec[j..];
    let mult: u64 = match suffix {
        "" | "B" => 1,
        "K" | "k" | "KiB" => 1024,
        "KB" => 1000,
        "M" | "m" | "MiB" => 1024 * 1024,
        "MB" => 1_000_000,
        "G" | "g" | "GiB" => 1024 * 1024 * 1024,
        "GB" => 1_000_000_000,
        _ => return None,
    };
    let mut val: u64 = if num_part.is_empty() { 0 } else { num_part.parse().ok()? };
    if num_part.is_empty() && suffix.is_empty() { return None; }
    val = val.checked_mul(mult)?;
    match op {
        None => Some(val),
        Some(b'+') => old.checked_add(val),
        Some(b'-') => old.checked_sub(val),
        Some(b'<') => Some(old.min(val)),
        Some(b'>') => Some(old.max(val)),
        Some(b'/') => {
            if mult == 0 { None } else { Some((old / mult) * mult) }
        }
        _ => None,
    }
}

pub fn cmd_unlink(rest: &str) -> () {
    let args = split_args(rest);
    let mut operands = Vec::new();
    for a in &args {
        if a == "--" { continue; }
        if a.starts_with('-') && a != "-" {
            usage("unlink", &format!("invalid option '{}'", a));
            return;
        }
        operands.push(a.clone());
    }
    if operands.len() != 1 {
        usage("unlink", "missing operand or extra operand");
        return;
    }
    let path = &operands[0];
    match rsfs::stat(path) {
        Ok((info, _)) if info.is_dir => {
            kprintln!("unlink: cannot unlink '{}': Is a directory", path);
            return;
        }
        Err(e) => {
            kprintln!("unlink: cannot unlink '{}': {}", path, errno_message(e));
            return;
        }
        _ => {}
    }
    if let Err(e) = rsfs::delete(path) {
        kprintln!("unlink: cannot unlink '{}': {}", path, errno_message(e));
    }
}

#[derive(Clone, Copy)]
struct LsOpts {
    all: bool,
    almost_all: bool,
    long: bool,
    human: bool,
    reverse: bool,
    sort_time: bool,
    sort_size: bool,
    dir_self: bool,
    recursive: bool,
    classify: bool,
    inode: bool,
    blocks: bool,
}

fn ls_indicator(info: &FileInfo, classify: bool) -> &'static str {
    if classify && info.is_dir { "/" } else { "" }
}

fn ls_sort(entries: &mut Vec<FileInfo>, o: &LsOpts) {
    entries.sort_by(|a, b| {
        let ord = if o.sort_time {
            (b.year, b.month, b.day, b.hour, b.minute, b.second)
                .cmp(&(a.year, a.month, a.day, a.hour, a.minute, a.second))
        } else if o.sort_size {
            b.size.cmp(&a.size)
        } else {
            core::cmp::Ordering::Equal
        };
        let ord = ord.then_with(|| a.name_str().cmp(b.name_str()));
        if o.reverse { ord.reverse() } else { ord }
    });
}

fn ls_print_entry(info: &FileInfo, display: &str, o: &LsOpts) {
    let indicator = ls_indicator(info, o.classify);
    if o.long {
        let blocks = if info.is_dir { 0 } else { (info.size + 511) / 512 };
        if o.inode {
            kprint!("{:>7} ", info.id);
        }
        if o.blocks {
            kprint!("{:>6} ", (blocks + 1) / 2);
        }
        let size = if o.human { human_size(info.size as u64) } else { format!("{}", info.size) };
        let date = format!("{:04}-{:02}-{:02} {:02}:{:02}", info.year, info.month, info.day, info.hour, info.minute);
        kprintln!(
            "{} 1 {} {} {:>8} {} {}{}",
            permission_string(info.mode, info.is_dir), id_name(info.uid), id_name(info.gid),
            size, date, display, indicator
        );
    } else {
        if o.inode {
            kprint!("{:>7} ", info.id);
        }
        if o.blocks {
            let blocks = if info.is_dir { 0 } else { (info.size + 1023) / 1024 };
            kprint!("{:>6} ", blocks);
        }
        kprintln!("{}{}", display, indicator);
    }
}

fn ls_dir(path: &str, o: &LsOpts, first_header: &mut bool, header_needed: bool) {
    let entries = match list_entries(path) {
        Ok(v) => v,
        Err(e) => {
            kprintln!("ls: cannot open directory '{}': {}", path, errno_message(e));
            return;
        }
    };
    let mut visible: Vec<FileInfo> = entries;
    if !o.all && !o.almost_all {
        visible.retain(|e| !e.name_str().starts_with('.'));
    }
    ls_sort(&mut visible, o);
    if header_needed {
        if !*first_header { kprintln!(); }
        kprintln!("{}:", if o.dir_self { path } else { path });
        *first_header = false;
    }
    if visible.is_empty() {
        return;
    }
    if o.long {
        let mut total_kb = 0u64;
        for e in &visible {
            if !e.is_dir {
                total_kb += ((e.size as u64) + 1023) / 1024;
            }
        }
        if o.human {
            kprintln!("total {}", human_size(total_kb * 1024));
        } else {
            kprintln!("total {}", total_kb);
        }
        for e in &visible {
            ls_print_entry(e, e.name_str(), o);
        }
    } else {
        for e in &visible {
            ls_print_entry(e, e.name_str(), o);
        }
    }
    if o.recursive {
        for e in &visible {
            if e.is_dir {
                let child = join_path(path, e.name_str());
                let mut first = *first_header;
                ls_dir(&child, o, &mut first, true);
                *first_header = first;
            }
        }
    }
}

pub fn cmd_ls(rest: &str) -> () {
    let args = split_args(rest);
    let mut o = LsOpts {
        all: false, almost_all: false, long: false, human: false, reverse: false,
        sort_time: false, sort_size: false, dir_self: false, recursive: false,
        classify: false, inode: false, blocks: false,
    };
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--all" { o.all = true; }
        else if a == "--almost-all" { o.almost_all = true; }
        else if a == "--long" || a == "--format=long" { o.long = true; }
        else if a == "--human-readable" { o.human = true; o.long = true; }
        else if a == "--reverse" { o.reverse = true; }
        else if a == "--recursive" { o.recursive = true; }
        else if a == "--directory" { o.dir_self = true; }
        else if a == "--classify" { o.classify = true; }
        else if a == "--inode" { o.inode = true; }
        else if a == "--size" { o.blocks = true; }
        else if a == "--numeric-uid-gid" { o.long = true; }
        else if a.starts_with("--color") || a == "--group-directories-first" || a == "--time-style" || a.starts_with("--time-style=") || a == "--format=single-column" || a == "--format=across" || a == "--format=commas" || a == "--format=horizontal" || a == "--format=vertical" || a == "--indicator-style=slash" || a == "--full-time" { }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'a' => o.all = true,
                    'A' => o.almost_all = true,
                    'l' | 'n' => o.long = true,
                    'h' => { o.human = true; o.long = true; }
                    'r' => o.reverse = true,
                    't' => o.sort_time = true,
                    'S' => o.sort_size = true,
                    'd' => o.dir_self = true,
                    'R' => o.recursive = true,
                    'F' => o.classify = true,
                    'i' => o.inode = true,
                    's' => o.blocks = true,
                    '1' => {}
                    'C' | 'x' | 'm' => {}
                    other => { usage("ls", &format!("invalid option -- '{}'", other)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("ls", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.is_empty() {
        operands.push(".".to_string());
    }
    let total_ops = operands.len();
    let mut first_output = true;
    let mut dir_ops: Vec<String> = Vec::new();
    let mut file_ops: Vec<(String, FileInfo)> = Vec::new();
    for op in &operands {
        match rsfs::stat(op) {
            Ok((info, _)) => {
                if info.is_dir && !o.dir_self {
                    dir_ops.push(op.clone());
                } else {
                    file_ops.push((op.clone(), info));
                }
            }
            Err(e) => {
                kprintln!("ls: cannot access '{}': {}", op, errno_message(e));
            }
        }
    }
    // Sort operands like GNU ls does for multiple args.
    dir_ops.sort();
    if o.reverse { dir_ops.reverse(); }
    for (op, info) in &file_ops {
        if o.long && !first_output { kprintln!(); }
        if o.long {
            // print file path as operand, without total header
            let indicator = ls_indicator(info, o.classify);
            let size = if o.human { human_size(info.size as u64) } else { format!("{}", info.size) };
            let date = format!("{:04}-{:02}-{:02} {:02}:{:02}", info.year, info.month, info.day, info.hour, info.minute);
            if o.inode { kprint!("{:>7} ", info.id); }
            if o.blocks { kprint!("{:>6} ", (info.size + 1023) / 1024); }
            kprintln!(
                "{} 1 {} {} {:>8} {} {}{}",
                permission_string(info.mode, info.is_dir), id_name(info.uid), id_name(info.gid),
                size, date, op, indicator
            );
        } else {
            if o.inode { kprint!("{:>7} ", info.id); }
            if o.blocks { kprint!("{:>6} ", (info.size + 1023) / 1024); }
            kprintln!("{}{}", op, ls_indicator(info, o.classify));
        }
        first_output = false;
    }
    let header_needed = total_ops > 1 || o.recursive || !file_ops.is_empty();
    for d in &dir_ops {
        let mut first = first_output;
        let show_header = header_needed;
        // For the common single-directory case, no header is printed.
        if show_header && o.recursive && dir_ops.len() == 1 && total_ops == 1 {
            // GNU ls -R prints the starting directory as a header.
        }
        ls_dir(d, &o, &mut first, show_header);
        first_output = first;
    }
}
