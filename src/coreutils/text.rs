//! Text-processing coreutils commands (cat, head, tail, wc, sort, ...).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::Ordering;

use super::*;
use crate::{kprint, kprintln};

fn line_ranges(data: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < data.len() {
        if data[i] == b'\n' {
            out.push((start, i + 1));
            start = i + 1;
        }
        i += 1;
    }
    if start < data.len() {
        out.push((start, data.len()));
    }
    out
}

pub fn cmd_cat(rest: &str) -> () {
    let args = split_args(rest);
    let mut number = false;
    let mut number_nonblank = false;
    let mut squeeze = false;
    let mut show_ends = false;
    let mut show_tabs = false;
    let mut show_nonprinting = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--number" { number = true; }
        else if a == "--number-nonblank" { number_nonblank = true; }
        else if a == "--squeeze-blank" { squeeze = true; }
        else if a == "--show-ends" { show_ends = true; }
        else if a == "--show-tabs" { show_tabs = true; }
        else if a == "--show-all" { show_ends = true; show_tabs = true; show_nonprinting = true; }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'n' => number = true,
                    'b' => number_nonblank = true,
                    's' => squeeze = true,
                    'E' => show_ends = true,
                    'T' => show_tabs = true,
                    'v' => show_nonprinting = true,
                    'A' => { show_ends = true; show_tabs = true; show_nonprinting = true; }
                    'e' => { show_ends = true; show_nonprinting = true; }
                    't' => { show_tabs = true; show_nonprinting = true; }
                    'u' => {}
                    _ => { usage("cat", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("cat", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    let mut line_no: u64 = 0;
    let mut prev_blank = false;
    let mut first_file = true;
    for path in files {
        // Coreutils resets the blank-line squeeze state but keeps the line
        // number running across files.
        let data = match read_file("cat", &path) {
            Some(d) => d,
            None => continue,
        };
        let _ = first_file;
        first_file = false;
        let mut pos = 0usize;
        while pos < data.len() {
            let mut end = pos;
            while end < data.len() && data[end] != b'\n' {
                end += 1;
            }
            let has_nl = end < data.len();
            let line_end = if has_nl { end + 1 } else { end };
            let content = &data[pos..end];
            let blank = content.is_empty();
            let skip = squeeze && blank && prev_blank;
            prev_blank = blank;
            if !skip {
                if number_nonblank {
                    if !blank {
                        line_no += 1;
                        kprint!("{:6}\t", line_no);
                    }
                } else if number {
                    line_no += 1;
                    kprint!("{:6}\t", line_no);
                }
                if show_nonprinting || show_tabs || show_ends {
                    let mut out: Vec<u8> = Vec::with_capacity(content.len() + 8);
                    for &b in content {
                        if b == b'\t' && show_tabs {
                            out.extend_from_slice(b"^I");
                        } else if b == b'\t' {
                            out.push(b);
                        } else if show_nonprinting && !(0x20..0x7F).contains(&b) {
                            if b < 0x20 {
                                out.push(b'^');
                                out.push(b + 0x40);
                            } else if b == 0x7F {
                                out.extend_from_slice(b"^?");
                            } else if b >= 0x80 {
                                out.extend_from_slice(b"M-");
                                let c = b - 0x80;
                                if c < 0x20 {
                                    out.push(b'^');
                                    out.push(c + 0x40);
                                } else if c == 0x7F {
                                    out.extend_from_slice(b"^?");
                                } else {
                                    out.push(c);
                                }
                            } else {
                                out.push(b);
                            }
                        } else {
                            out.push(b);
                        }
                    }
                    if show_ends && has_nl { out.push(b'$'); }
                    if has_nl { out.push(b'\n'); }
                    print_bytes(&out);
                } else {
                    print_bytes(content);
                    if has_nl { kprintln!(); }
                }
            }
            pos = line_end;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PortionUnit { Lines, Bytes }

#[derive(Clone, Copy)]
struct Portion {
    unit: PortionUnit,
    value: i64,
    plus: bool,
}

fn parse_portion(cmd: &str, rest: &str) -> Option<(Portion, bool, bool, Vec<String>)> {
    let args = split_args(rest);
    let mut unit = PortionUnit::Lines;
    let mut value: i64 = 10;
    let mut plus = false;
    let mut quiet = false;
    let mut verbose = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-q" || a == "--quiet" || a == "--silent" { quiet = true; }
        else if a == "-v" || a == "--verbose" { verbose = true; }
        else if a == "-n" || a == "--lines" || a == "-c" || a == "--bytes" {
            if a == "-c" || a == "--bytes" { unit = PortionUnit::Bytes; } else { unit = PortionUnit::Lines; }
            i += 1;
            if i >= args.len() { usage(cmd, "option requires an argument"); return None; }
            if !parse_portion_number(cmd, &args[i], &mut value, &mut plus) { return None; }
        } else if let Some(v) = a.strip_prefix("--lines=") {
            unit = PortionUnit::Lines;
            if !parse_portion_number(cmd, v, &mut value, &mut plus) { return None; }
        } else if let Some(v) = a.strip_prefix("--bytes=") {
            unit = PortionUnit::Bytes;
            if !parse_portion_number(cmd, v, &mut value, &mut plus) { return None; }
        } else if a.starts_with("-n") && a.len() > 2 {
            unit = PortionUnit::Lines;
            if !parse_portion_number(cmd, &a[2..], &mut value, &mut plus) { return None; }
        } else if a.starts_with("-c") && a.len() > 2 {
            unit = PortionUnit::Bytes;
            if !parse_portion_number(cmd, &a[2..], &mut value, &mut plus) { return None; }
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") && a[1..].chars().all(|c| matches!(c, 'q' | 'v')) {
            for c in a[1..].chars() {
                if c == 'q' { quiet = true; } else { verbose = true; }
            }
        } else if a.starts_with('-') && a != "-" {
            usage(cmd, &format!("invalid option '{}'", a));
            return None;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    Some((Portion { unit, value, plus }, quiet, verbose, files))
}

fn parse_portion_number(cmd: &str, s: &str, value: &mut i64, plus: &mut bool) -> bool {
    let mut t = s;
    *plus = false;
    let mut neg = false;
    if let Some(v) = t.strip_prefix('+') {
        *plus = true;
        t = v;
    } else if let Some(v) = t.strip_prefix('-') {
        neg = true;
        t = v;
    }
    let clean = t.replace(',', "");
    if clean.is_empty() || !clean.chars().all(|c| c.is_ascii_digit()) {
        usage(cmd, &format!("invalid number of lines: '{}'", s));
        return false;
    }
    match clean.parse::<i64>() {
        Ok(v) if v >= 0 => {
            *value = if neg { -v } else { v };
            true
        }
        _ => { usage(cmd, &format!("invalid line count: '{}'", s)); false }
    }
}

fn print_file_header(path: &str, first: &mut bool) {
    if !*first {
        kprintln!();
    }
    kprintln!("==> {} <==", path);
    *first = false;
}

pub fn cmd_head(rest: &str) -> () {
    let Some((portion, quiet, verbose, mut files)) = parse_portion("head", rest) else { return; };
    if files.is_empty() { files.push("-".to_string()); }
    let multi = files.len() > 1;
    let mut first = true;
    for path in files {
        let Some(data) = read_file("head", &path) else { continue; };
        if (multi && !quiet) || verbose {
            print_file_header(&path, &mut first);
        } else {
            first = false;
        }
        let len = data.len();
        match portion.unit {
            PortionUnit::Lines => {
                let ranges = line_ranges(&data);
                let take = if portion.value < 0 {
                    ranges.len().saturating_sub((-portion.value) as usize)
                } else {
                    (portion.value as usize).min(ranges.len())
                };
                for &(s, e) in &ranges[..take] {
                    print_bytes(&data[s..e]);
                }
            }
            PortionUnit::Bytes => {
                let take = if portion.value < 0 {
                    len.saturating_sub((-portion.value) as usize)
                } else {
                    (portion.value as usize).min(len)
                };
                print_bytes(&data[..take]);
            }
        }
    }
}

pub fn cmd_tail(rest: &str) -> () {
    let Some((portion, quiet, verbose, mut files)) = parse_portion("tail", rest) else { return; };
    if files.is_empty() { files.push("-".to_string()); }
    let multi = files.len() > 1;
    let mut first = true;
    for path in files {
        let Some(data) = read_file("tail", &path) else { continue; };
        if (multi && !quiet) || verbose {
            print_file_header(&path, &mut first);
        } else {
            first = false;
        }
        let len = data.len();
        match portion.unit {
            PortionUnit::Lines => {
                let ranges = line_ranges(&data);
                let total = ranges.len();
                let (start, end) = if portion.plus {
                    let st = (portion.value.max(1) as usize).saturating_sub(1).min(total);
                    (st, total)
                } else {
                    let n = portion.value.unsigned_abs() as usize;
                    (total.saturating_sub(n), total)
                };
                for &(s, e) in &ranges[start..end] {
                    print_bytes(&data[s..e]);
                }
            }
            PortionUnit::Bytes => {
                let start = if portion.plus {
                    (portion.value.max(1) as usize).saturating_sub(1).min(len)
                } else {
                    let n = portion.value.unsigned_abs() as usize;
                    len.saturating_sub(n)
                };
                print_bytes(&data[start..]);
            }
        }
    }
}

pub fn cmd_tac(rest: &str) -> () {
    let args = split_args(rest);
    let mut sep = "\n".to_string();
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { files.extend_from_slice(&args[i + 1..]); break; }
        if a == "-s" || a == "--separator" {
            i += 1;
            if i >= args.len() { usage("tac", "option requires an argument -- 's'"); return; }
            sep = args[i].clone();
        } else if let Some(v) = a.strip_prefix("--separator=") {
            sep = v.to_string();
        } else if a.starts_with("-s") && a.len() > 2 {
            sep = a[2..].to_string();
        } else if a.starts_with('-') && a.len() > 1 {
            usage("tac", &format!("invalid option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let sep = decode_escapes_simple(&sep);
    if sep.is_empty() { usage("tac", "separator cannot be empty"); return; }
    let files = if files.is_empty() { alloc::vec!["-".to_string()] } else { files };
    for path in files {
        let Some(data) = read_file("tac", &path) else { continue; };
        if data.is_empty() { continue; }
        let mut recs: Vec<&[u8]> = Vec::new();
        let mut start = 0usize;
        let mut p = 0usize;
        while p + sep.len() <= data.len() {
            if &data[p..p + sep.len()] == sep.as_slice() {
                recs.push(&data[start..p + sep.len()]);
                p += sep.len();
                start = p;
            } else {
                p += 1;
            }
        }
        if start < data.len() { recs.push(&data[start..]); }
        for rec in recs.iter().rev() { print_bytes(rec); }
    }
}

fn decode_escapes_simple(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            out.push(match b[i] { b'n' => b'\n', b't' => b'\t', b'r' => b'\r', b'0' => 0, x => x });
            i += 1;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

struct WcStat {
    lines: u64,
    words: u64,
    chars: u64,
    bytes: u64,
    max_line: u64,
    name: String,
}

fn count_wc(data: &[u8], name: String) -> WcStat {
    let mut lines = 0u64;
    let mut words = 0u64;
    let mut in_word = false;
    let mut max_line = 0u64;
    let mut line_len = 0u64;
    let mut col = 0u64;
    for &b in data {
        if b == b'\n' {
            lines += 1;
            if col > max_line { max_line = col; }
            col = 0;
            line_len = 0;
            in_word = false;
            continue;
        }
        if b == b'\t' {
            col = (col / 8 + 1) * 8;
        } else {
            col += 1;
        }
        line_len += 1;
        if b.is_ascii_whitespace() {
            in_word = false;
        } else if !in_word {
            in_word = true;
            words += 1;
        }
    }
    if col > max_line { max_line = col; }
    let _ = line_len;
    let chars = match core::str::from_utf8(data) {
        Ok(s) => s.chars().count() as u64,
        Err(_) => data.len() as u64,
    };
    WcStat {
        lines,
        words,
        chars,
        bytes: data.len() as u64,
        max_line,
        name,
    }
}

pub fn cmd_wc(rest: &str) -> () {
    let args = split_args(rest);
    let mut c_lines = false;
    let mut c_words = false;
    let mut c_chars = false;
    let mut c_bytes = false;
    let mut c_max = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--lines" { c_lines = true; }
        else if a == "--words" { c_words = true; }
        else if a == "--chars" { c_chars = true; }
        else if a == "--bytes" { c_bytes = true; }
        else if a == "--max-line-length" { c_max = true; }
        else if a == "--files0-from" {
            i += 1;
            if i >= args.len() { usage("wc", "option requires an argument -- 'files0-from'"); return; }
        } else if a.starts_with("--files0-from=") { }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'l' => c_lines = true,
                    'w' => c_words = true,
                    'm' => c_chars = true,
                    'c' => c_bytes = true,
                    'L' => c_max = true,
                    _ => { usage("wc", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("wc", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if !c_lines && !c_words && !c_chars && !c_bytes && !c_max {
        c_lines = true; c_words = true; c_bytes = true;
    }
    let implicit_stdin = files.is_empty();
    if implicit_stdin { files.push("-".to_string()); }
    let mut rows: Vec<WcStat> = Vec::new();
    for f in &files {
        match read_file("wc", f) {
            Some(d) => rows.push(count_wc(&d, if implicit_stdin { String::new() } else { f.clone() })),
            None => {}
        }
    }
    let total = if rows.len() > 1 {
        let mut t = WcStat { lines: 0, words: 0, chars: 0, bytes: 0, max_line: 0, name: "total".to_string() };
        for r in &rows {
            t.lines += r.lines; t.words += r.words; t.chars += r.chars;
            t.bytes += r.bytes; t.max_line = t.max_line.max(r.max_line);
        }
        Some(t)
    } else { None };
    let fields: [u64; 5] = [
        if rows.is_empty() { 0 } else { rows.iter().map(|r| r.lines).max().unwrap_or(0).max(total.as_ref().map(|t| t.lines).unwrap_or(0)) },
        if rows.is_empty() { 0 } else { rows.iter().map(|r| r.words).max().unwrap_or(0).max(total.as_ref().map(|t| t.words).unwrap_or(0)) },
        if rows.is_empty() { 0 } else { rows.iter().map(|r| r.chars).max().unwrap_or(0).max(total.as_ref().map(|t| t.chars).unwrap_or(0)) },
        if rows.is_empty() { 0 } else { rows.iter().map(|r| r.bytes).max().unwrap_or(0).max(total.as_ref().map(|t| t.bytes).unwrap_or(0)) },
        if rows.is_empty() { 0 } else { rows.iter().map(|r| r.max_line).max().unwrap_or(0).max(total.as_ref().map(|t| t.max_line).unwrap_or(0)) },
    ];
    let w = |v: u64| -> usize { format!("{}", v).len() };
    let widths = [w(fields[0]), w(fields[1]), w(fields[2]), w(fields[3]), w(fields[4])];
    let selected = [c_lines, c_words, c_chars, c_bytes, c_max];
    let multi = rows.len() > 1;
    let print_row = |r: &WcStat| {
        let vals = [r.lines, r.words, r.chars, r.bytes, r.max_line];
        let mut first = true;
        for (idx, on) in selected.iter().enumerate() {
            if !*on { continue; }
            if first {
                if multi { kprint!("{:>width$}", vals[idx], width = widths[idx]); }
                else { kprint!("{}", vals[idx]); }
                first = false;
            } else {
                kprint!(" {:>width$}", vals[idx], width = widths[idx]);
            }
        }
        if r.name.is_empty() { kprintln!(); } else { kprintln!(" {}", r.name); }
    };
    for r in &rows { print_row(r); }
    if let Some(t) = &total { print_row(t); }
}

fn parse_sort_number(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0usize;
    while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
    let start = i;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') { i += 1; }
    let mut digits = false;
    while i < b.len() && b[i].is_ascii_digit() { i += 1; digits = true; }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; digits = true; }
    }
    if !digits { return 0.0; }
    s[start..i].parse::<f64>().unwrap_or(0.0)
}

fn sort_key<'a>(line: &'a [u8], key: Option<usize>, sep: Option<u8>) -> &'a [u8] {
    let Some(k) = key else { return line; };
    if let Some(d) = sep {
        let mut it = line.split(|&c| c == d);
        return it.nth(k).unwrap_or(&[]);
    }
    let mut idx = 0usize;
    let mut i = 0usize;
    while i < line.len() {
        while i < line.len() && line[i].is_ascii_whitespace() { i += 1; }
        if i >= line.len() { break; }
        let start = i;
        while i < line.len() && !line[i].is_ascii_whitespace() { i += 1; }
        if idx == k { return &line[start..i]; }
        idx += 1;
    }
    &[]
}

fn cmp_sort_lines(a: &[u8], b: &[u8], numeric: bool, fold: bool, ignore_blanks: bool, key: Option<usize>, sep: Option<u8>) -> Ordering {
    let a = sort_key(a, key, sep);
    let b = sort_key(b, key, sep);
    if numeric {
        let sa = String::from_utf8_lossy(a);
        let sb = String::from_utf8_lossy(b);
        let na = parse_sort_number(&sa);
        let nb = parse_sort_number(&sb);
        match na.partial_cmp(&nb) {
            Some(Ordering::Less) => return Ordering::Less,
            Some(Ordering::Greater) => return Ordering::Greater,
            _ => {}
        }
    }
    let mut ia = 0usize;
    let mut ib = 0usize;
    if ignore_blanks {
        while ia < a.len() && (a[ia] == b' ' || a[ia] == b'\t') { ia += 1; }
        while ib < b.len() && (b[ib] == b' ' || b[ib] == b'\t') { ib += 1; }
    }
    loop {
        let ca = a.get(ia).copied().map(|c| if fold { c.to_ascii_lowercase() } else { c });
        let cb = b.get(ib).copied().map(|c| if fold { c.to_ascii_lowercase() } else { c });
        match (ca, cb) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                if x != y { return if x < y { Ordering::Less } else { Ordering::Greater }; }
            }
        }
        ia += 1;
        ib += 1;
    }
}

pub fn cmd_sort(rest: &str) -> () {
    let args = split_args(rest);
    let mut reverse = false;
    let mut numeric = false;
    let mut unique = false;
    let mut fold = false;
    let mut ignore_blanks = false;
    let mut output: Option<String> = None;
    let mut key_field: Option<usize> = None;
    let mut field_sep: Option<u8> = None;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--reverse" { reverse = true; }
        else if a == "--numeric-sort" { numeric = true; }
        else if a == "--unique" { unique = true; }
        else if a == "--ignore-case" { fold = true; }
        else if a == "--ignore-leading-blanks" { ignore_blanks = true; }
        else if a == "--output" || a == "-o" {
            i += 1;
            if i >= args.len() { usage("sort", "option requires an argument -- 'o'"); return; }
            output = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--output=") {
            output = Some(v.to_string());
        } else if a.starts_with("-o") && a.len() > 2 {
            output = Some(a[2..].to_string());
        } else if a == "-k" || a == "--key" || a == "-t" || a == "--field-separator" {
            i += 1;
            if i >= args.len() { usage("sort", "option requires an argument"); return; }
            if a == "-k" || a == "--key" {
                let v = &args[i];
                let num = v.split(|c| c == ',' || c == '.').next().unwrap_or("");
                match num.parse::<usize>() {
                    Ok(n) if n > 0 => key_field = Some(n - 1),
                    _ => { usage("sort", &format!("invalid field number: '{}'", v)); return; }
                }
            } else {
                field_sep = args[i].as_bytes().first().copied();
            }
        } else if let Some(v) = a.strip_prefix("--key=") {
            let num = v.split(|c| c == ',' || c == '.').next().unwrap_or("");
            match num.parse::<usize>() {
                Ok(n) if n > 0 => key_field = Some(n - 1),
                _ => { usage("sort", &format!("invalid field number: '{}'", v)); return; }
            }
        } else if let Some(v) = a.strip_prefix("--field-separator=") {
            field_sep = v.as_bytes().first().copied();
        } else if a.starts_with("-k") && a.len() > 2 {
            let v = &a[2..];
            let num = v.split(|c| c == ',' || c == '.').next().unwrap_or("");
            match num.parse::<usize>() {
                Ok(n) if n > 0 => key_field = Some(n - 1),
                _ => { usage("sort", &format!("invalid field number: '{}'", v)); return; }
            }
        } else if a.starts_with("-t") && a.len() > 2 {
            field_sep = a.as_bytes()[2..].first().copied();
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'r' => reverse = true,
                    'n' | 'g' => numeric = true,
                    'u' => unique = true,
                    'f' => fold = true,
                    'b' => ignore_blanks = true,
                    's' | 'd' | 'i' | 'M' => {}
                    _ => { usage("sort", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("sort", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    let mut lines: Vec<Vec<u8>> = Vec::new();
    for f in &files {
        let Some(data) = read_file("sort", f) else { continue; };
        for line in split_lines(&data) {
            lines.push(line.to_vec());
        }
    }
    lines.sort_by(|a, b| {
        let mut o = cmp_sort_lines(a, b, numeric, fold, ignore_blanks, key_field, field_sep);
        if reverse { o = o.reverse(); }
        o
    });
    if unique {
        let mut dedup: Vec<Vec<u8>> = Vec::new();
        for line in lines {
            if let Some(last) = dedup.last() {
                if cmp_sort_lines(last, &line, numeric, fold, ignore_blanks, key_field, field_sep) == Ordering::Equal {
                    continue;
                }
            }
            dedup.push(line);
        }
        lines = dedup;
    }
    if let Some(out_path) = output {
        let mut out = Vec::new();
        for line in &lines {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
        if !write_file("sort", &out_path, &out) { /* diagnostic already printed */ }
    } else {
        for line in &lines {
            print_bytes(line);
            kprintln!();
        }
    }
}

pub fn cmd_uniq(rest: &str) -> () {
    let args = split_args(rest);
    let mut count = false;
    let mut only_dup = false;
    let mut only_unique = false;
    let mut ignore_case = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            operands.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--count" { count = true; }
        else if a == "--repeated" { only_dup = true; }
        else if a == "--unique" { only_unique = true; }
        else if a == "--ignore-case" { ignore_case = true; }
        else if a == "-f" || a == "--skip-fields" || a == "-s" || a == "--skip-chars" || a == "-w" || a == "--check-chars" {
            i += 1;
            if i >= args.len() { usage("uniq", "option requires an argument"); return; }
        } else if a.starts_with("--skip-fields=") || a.starts_with("--skip-chars=") || a.starts_with("--check-chars=") { }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'c' => count = true,
                    'd' => only_dup = true,
                    'u' => only_unique = true,
                    'i' => ignore_case = true,
                    _ => { usage("uniq", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("uniq", &format!("unrecognized option '{}'", a));
            return;
        } else {
            operands.push(a.clone());
        }
        i += 1;
    }
    if operands.len() > 2 {
        usage("uniq", "extra operand");
        return;
    }
    let input = operands.get(0).map(|s| s.as_str()).unwrap_or("-");
    let output = operands.get(1).cloned();
    let Some(data) = read_file("uniq", input) else { return; };
    let lines = split_lines(&data);
    let eq = |a: &[u8], b: &[u8]| -> bool {
        if ignore_case {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_ascii_lowercase() == y.to_ascii_lowercase())
        } else {
            a == b
        }
    };
    let mut out = String::new();
    let mut idx = 0usize;
    while idx < lines.len() {
        let mut j = idx + 1;
        while j < lines.len() && eq(lines[idx], lines[j]) { j += 1; }
        let n = j - idx;
        let emit = if only_dup { n > 1 } else if only_unique { n == 1 } else { true };
        if emit {
            if count {
                let _ = write!(out, "{:>7} ", n);
            }
            if let Ok(s) = core::str::from_utf8(lines[idx]) {
                out.push_str(s);
            } else {
                for &b in lines[idx] { out.push(if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' }); }
            }
            out.push('\n');
        }
        idx = j;
    }
    if let Some(o) = output {
        write_file("uniq", &o, out.as_bytes());
    } else {
        print_bytes(out.as_bytes());
    }
}

pub fn cmd_comm(rest: &str) -> () {
    let args = split_args(rest);
    let mut sup1 = false;
    let mut sup2 = false;
    let mut sup3 = false;
    let mut files: Vec<String> = Vec::new();
    for a in &args {
        if a == "--" { continue; }
        if a == "--only-file-1" || a == "--suppress-column2" { sup2 = true; sup3 = true; }
        else if a == "--only-file-2" || a == "--suppress-column1" { sup1 = true; sup3 = true; }
        else if a == "--suppress-common-lines" || a == "--suppress-column3" { sup3 = true; }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    '1' => sup1 = true,
                    '2' => sup2 = true,
                    '3' => sup3 = true,
                    _ => { usage("comm", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a == "--output-delimiter" || a == "--output-delimiter=" { }
        else if a.starts_with('-') && a != "-" {
            usage("comm", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
    }
    if files.len() != 2 {
        usage("comm", "missing operand or extra operand");
        return;
    }
    let Some(d1) = read_file("comm", &files[0]) else { return; };
    let Some(d2) = read_file("comm", &files[1]) else { return; };
    let l1 = split_lines(&d1);
    let l2 = split_lines(&d2);
    let active = [!sup1, !sup2, !sup3];
    let mut i = 0usize;
    let mut j = 0usize;
    while i < l1.len() || j < l2.len() {
        let (col, line): (usize, &[u8]) = if i < l1.len() && (j >= l2.len() || l1[i] < l2[j]) {
            let v = l1[i]; i += 1; (0, v)
        } else if j < l2.len() && (i >= l1.len() || l2[j] < l1[i]) {
            let v = l2[j]; j += 1; (1, v)
        } else {
            let v = l1[i]; i += 1; j += 1; (2, v)
        };
        if !active[col] { continue; }
        let mut tabs = 0usize;
        for c in 0..col {
            if active[c] { tabs += 1; }
        }
        for _ in 0..tabs { kprint!("\t"); }
        print_bytes(line);
        kprintln!();
    }
}

fn paste_delims(spec: &str) -> Vec<u8> {
    if spec.is_empty() { return Vec::new(); }
    let cleaned = spec.replace("\\t", "\t").replace("\\n", "\n").replace("\\\\", "\\");
    cleaned.into_bytes()
}

pub fn cmd_paste(rest: &str) -> () {
    let args = split_args(rest);
    let mut serial = false;
    let mut delims_spec: Option<String> = None;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-s" || a == "--serial" { serial = true; }
        else if a == "-d" || a == "--delimiters" {
            i += 1;
            if i >= args.len() { usage("paste", "option requires an argument -- 'd'"); return; }
            delims_spec = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--delimiters=") {
            delims_spec = Some(v.to_string());
        } else if a.starts_with("-d") && a.len() > 2 {
            delims_spec = Some(a[2..].to_string());
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let bytes = a.as_bytes();
            let mut j = 1usize;
            let mut bad = None;
            while j < bytes.len() {
                match bytes[j] as char {
                    's' => { serial = true; j += 1; }
                    'd' => {
                        if j + 1 < bytes.len() {
                            delims_spec = Some(a[j + 1..].to_string());
                            j = bytes.len();
                        } else {
                            i += 1;
                            if i >= args.len() { usage("paste", "option requires an argument -- 'd'"); return; }
                            delims_spec = Some(args[i].clone());
                            j = bytes.len();
                        }
                    }
                    other => { bad = Some(other); break; }
                }
            }
            if let Some(c) = bad { usage("paste", &format!("invalid option -- '{}'", c)); return; }
        } else if a.starts_with('-') && a != "-" {
            usage("paste", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    let delims = paste_delims(delims_spec.as_deref().unwrap_or("\t"));
    let mut all: Vec<Vec<Vec<u8>>> = Vec::new();
    for f in &files {
        match read_file("paste", f) {
            Some(d) => all.push(split_lines(&d).into_iter().map(|l| l.to_vec()).collect()),
            None => return,
        }
    }
    if all.is_empty() { return; }
    let mut out: Vec<u8> = Vec::new();
    let delim_at = |k: usize| -> Option<u8> {
        if delims.is_empty() { None } else { Some(delims[k % delims.len()]) }
    };
    if serial {
        for lines in &all {
            for (idx, line) in lines.iter().enumerate() {
                if idx > 0 {
                    if let Some(d) = delim_at(idx - 1) { out.push(d); }
                }
                out.extend_from_slice(line);
            }
            out.push(b'\n');
        }
    } else {
        let max_rows = all.iter().map(|v| v.len()).max().unwrap_or(0);
        for row in 0..max_rows {
            for (col, lines) in all.iter().enumerate() {
                if col > 0 {
                    if let Some(d) = delim_at(col - 1) { out.push(d); }
                }
                if let Some(line) = lines.get(row) {
                    out.extend_from_slice(line);
                }
            }
            out.push(b'\n');
        }
    }
    print_bytes(&out);
}

struct CutRanges {
    ranges: Vec<(usize, Option<usize>)>,
    complement: bool,
}

impl CutRanges {
    fn parse(s: &str) -> Option<Self> {
        let mut ranges = Vec::new();
        for part in s.split(',') {
            if part.is_empty() { return None; }
            if let Some((a, b)) = part.split_once('-') {
                let lo = if a.is_empty() { 1 } else { a.parse::<usize>().ok()? };
                let hi = if b.is_empty() { None } else { Some(b.parse::<usize>().ok()?) };
                if let Some(h) = hi { if h < lo { return None; } }
                ranges.push((lo, hi));
            } else {
                let n = part.parse::<usize>().ok()?;
                if n == 0 { return None; }
                ranges.push((n, Some(n)));
            }
        }
        if ranges.is_empty() { None } else { Some(CutRanges { ranges, complement: false }) }
    }
    fn selected(&self, pos: usize) -> bool {
        let mut hit = false;
        for &(lo, hi) in &self.ranges {
            if pos >= lo && hi.map(|h| pos <= h).unwrap_or(true) { hit = true; break; }
        }
        if self.complement { !hit } else { hit }
    }
}

pub fn cmd_cut(rest: &str) -> () {
    let args = split_args(rest);
    let mut fields: Option<CutRanges> = None;
    let mut chars: Option<CutRanges> = None;
    let mut delim = b'\t';
    let mut suppress = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--complement" {
            if let Some(f) = &mut fields { f.complement = true; }
            if let Some(c) = &mut chars { c.complement = true; }
            // Also set a pending flag for an option that may appear later.
            // Parse it after the loop if needed (handled by pre-scan below).
        } else if a == "--only-delimited" { suppress = true; }
        else if a == "-s" { suppress = true; }
        else if a == "--fields" || a == "-f" {
            i += 1;
            if i >= args.len() { usage("cut", "option requires an argument -- 'f'"); return; }
            fields = match CutRanges::parse(&args[i]) { Some(v) => Some(v), None => { usage("cut", &format!("invalid field list '{}'", args[i])); return; } };
        } else if let Some(v) = a.strip_prefix("--fields=") {
            fields = match CutRanges::parse(v) { Some(r) => Some(r), None => { usage("cut", &format!("invalid field list '{}'", v)); return; } };
        } else if a.starts_with("-f") && a.len() > 2 {
            fields = match CutRanges::parse(&a[2..]) { Some(r) => Some(r), None => { usage("cut", "invalid field list"); return; } };
        } else if a == "--characters" || a == "-c" {
            i += 1;
            if i >= args.len() { usage("cut", "option requires an argument -- 'c'"); return; }
            chars = match CutRanges::parse(&args[i]) { Some(v) => Some(v), None => { usage("cut", &format!("invalid byte/character list '{}'", args[i])); return; } };
        } else if let Some(v) = a.strip_prefix("--characters=") {
            chars = match CutRanges::parse(v) { Some(r) => Some(r), None => { usage("cut", "invalid byte/character list"); return; } };
        } else if a.starts_with("-c") && a.len() > 2 {
            chars = match CutRanges::parse(&a[2..]) { Some(r) => Some(r), None => { usage("cut", "invalid byte/character list"); return; } };
        } else if a == "--delimiter" || a == "-d" {
            i += 1;
            if i >= args.len() { usage("cut", "option requires an argument -- 'd'"); return; }
            delim = parse_delim_char(&args[i]);
        } else if let Some(v) = a.strip_prefix("--delimiter=") {
            delim = parse_delim_char(v);
        } else if a.starts_with("-d") && a.len() > 2 {
            delim = parse_delim_char(&a[2..]);
        } else if a == "-n" || a == "--bytes" { }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let bytes = a.as_bytes();
            let mut j = 1usize;
            while j < bytes.len() {
                match bytes[j] as char {
                    's' => { suppress = true; }
                    'f' => {
                        let v = if j + 1 < bytes.len() { &a[j + 1..] } else {
                            i += 1;
                            if i >= args.len() { usage("cut", "option requires an argument -- 'f'"); return; }
                            args[i].as_str()
                        };
                        fields = match CutRanges::parse(v) { Some(r) => Some(r), None => { usage("cut", "invalid field list"); return; } };
                        break;
                    }
                    'c' => {
                        let v = if j + 1 < bytes.len() { &a[j + 1..] } else {
                            i += 1;
                            if i >= args.len() { usage("cut", "option requires an argument -- 'c'"); return; }
                            args[i].as_str()
                        };
                        chars = match CutRanges::parse(v) { Some(r) => Some(r), None => { usage("cut", "invalid byte/character list"); return; } };
                        break;
                    }
                    'd' => {
                        let v = if j + 1 < bytes.len() { &a[j + 1..] } else {
                            i += 1;
                            if i >= args.len() { usage("cut", "option requires an argument -- 'd'"); return; }
                            args[i].as_str()
                        };
                        delim = parse_delim_char(v);
                        break;
                    }
                    'n' => {}
                    other => { usage("cut", &format!("invalid option -- '{}'", other)); return; }
                }
                j += 1;
            }
        } else if a.starts_with('-') && a != "-" {
            usage("cut", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let complement = args.iter().any(|a| a == "--complement");
    if let Some(f) = &mut fields { if complement { f.complement = true; } }
    if let Some(c) = &mut chars { if complement { c.complement = true; } }
    if fields.is_none() && chars.is_none() {
        usage("cut", "you must specify a list of bytes, characters, or fields");
        return;
    }
    if fields.is_some() && chars.is_some() {
        usage("cut", "only one type of list may be specified");
        return;
    }
    if files.is_empty() { files.push("-".to_string()); }
    for f in &files {
        let Some(data) = read_file("cut", f) else { continue; };
        let mut pos = 0usize;
        while pos < data.len() {
            let mut end = pos;
            while end < data.len() && data[end] != b'\n' { end += 1; }
            let line = &data[pos..end];
            let has_nl = end < data.len();
            if let Some(r) = &fields {
                let has_delim = line.contains(&delim);
                if !has_delim {
                    if !suppress {
                        print_bytes(line);
                        if has_nl { kprintln!(); }
                    }
                } else {
                    let parts: Vec<&[u8]> = line.split(|&b| b == delim).collect();
                    let mut first = true;
                    for (idx, part) in parts.iter().enumerate() {
                        if r.selected(idx + 1) {
                            if !first { kprint!("{}", delim as char); }
                            print_bytes(part);
                            first = false;
                        }
                    }
                    if has_nl { kprintln!(); }
                }
            } else if let Some(r) = &chars {
                let mut first = true;
                for (idx, &b) in line.iter().enumerate() {
                    if r.selected(idx + 1) {
                        if !first { /* bytes concatenated */ }
                        print_bytes(&[b]);
                        first = false;
                    }
                }
                if has_nl { kprintln!(); }
            }
            pos = if has_nl { end + 1 } else { end };
        }
    }
}

fn parse_delim_char(s: &str) -> u8 {
    match s {
        "\\t" => b'\t',
        "\\n" => b'\n',
        "\\0" => 0,
        _ => s.as_bytes().first().copied().unwrap_or(b'\t'),
    }
}

pub fn cmd_nl(rest: &str) -> () {
    let args = split_args(rest);
    let mut body_style = b't';
    let mut width: usize = 6;
    let mut sep = "\t".to_string();
    let mut start: i64 = 1;
    let mut inc: i64 = 1;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        let short_arg = if a.len() >= 2 && a.starts_with('-') && !a.starts_with("--") {
            let c = a.as_bytes()[1];
            if matches!(c, b'b' | b'w' | b's' | b'v' | b'i' | b'n' | b'h' | b'f' | b'd') {
                if a.len() > 2 {
                    Some((c, a[2..].to_string()))
                } else {
                    i += 1;
                    if i >= args.len() { usage("nl", "option requires an argument"); return; }
                    Some((c, args[i].clone()))
                }
            } else { None }
        } else { None };
        if let Some((oc, v)) = short_arg {
            match oc {
                b'b' => body_style = v.as_bytes().first().copied().unwrap_or(b't'),
                b'w' => width = v.parse().unwrap_or(6),
                b's' => sep = v,
                b'v' => start = v.parse().unwrap_or(1),
                b'i' => inc = v.parse().unwrap_or(1),
                _ => {}
            }
        } else if a == "--number-format" || a == "--header-numbering" || a == "--footer-numbering" || a == "--section-delimiter" || a == "--body-numbering" || a == "--number-width" || a == "--number-separator" || a == "--starting-line-number" || a == "--line-increment" {
            i += 1;
            if i >= args.len() { usage("nl", "option requires an argument"); return; }
            let v = &args[i];
            match a.as_str() {
                "--body-numbering" => body_style = v.as_bytes().first().copied().unwrap_or(b't'),
                "--number-width" => width = v.parse().unwrap_or(6),
                "--number-separator" => sep = v.clone(),
                "--starting-line-number" => start = v.parse().unwrap_or(1),
                "--line-increment" => inc = v.parse().unwrap_or(1),
                _ => {}
            }
        } else if let Some(v) = a.strip_prefix("--body-numbering=") {
            body_style = v.as_bytes().first().copied().unwrap_or(b't');
        } else if let Some(v) = a.strip_prefix("--number-width=") {
            width = v.parse().unwrap_or(6);
        } else if let Some(v) = a.strip_prefix("--number-separator=") {
            sep = v.to_string();
        } else if let Some(v) = a.strip_prefix("--starting-line-number=") {
            start = v.parse().unwrap_or(1);
        } else if let Some(v) = a.strip_prefix("--line-increment=") {
            inc = v.parse().unwrap_or(1);
        } else if a.starts_with('-') && a != "-" {
            usage("nl", &format!("invalid option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    let mut num = start;
    for f in &files {
        let Some(data) = read_file("nl", f) else { continue; };
        let raw_lines = line_ranges(&data);
        for (s, e) in raw_lines {
            let mut end = e;
            let has_nl = end > s && data[end - 1] == b'\n';
            if has_nl { end -= 1; }
            let content = &data[s..end];
            let blank = content.is_empty();
            let number_this = match body_style {
                b'a' => true,
                b'n' => false,
                _ => !blank,
            };
            if number_this {
                let num_s = format!("{}", num);
                for _ in num_s.len()..width { kprint!(" "); }
                kprint!("{}{}", num_s, sep);
                num = num.wrapping_add(inc);
            }
            print_bytes(content);
            if has_nl { kprintln!(); }
        }
    }
}

fn expand_tabstops(spec: &str) -> Option<Vec<usize>> {
    if spec.is_empty() { return None; }
    let mut v = Vec::new();
    for p in spec.split(',') {
        let n: usize = p.parse().ok()?;
        if n == 0 { return None; }
        v.push(n);
    }
    if v.is_empty() { None } else { Some(v) }
}

fn next_stop(col: usize, stops: &[usize]) -> usize {
    if stops.len() == 1 {
        let t = stops[0];
        (col / t + 1) * t
    } else {
        for &s in stops {
            if s > col { return s; }
        }
        let last = *stops.last().unwrap_or(&8);
        let prev = if stops.len() >= 2 { stops[stops.len() - 2] } else { last };
        let step = last.saturating_sub(prev).max(1);
        col + step - ((col - last) % step)
    }
}

pub fn cmd_expand(rest: &str) -> () {
    let args = split_args(rest);
    let mut stops = vec![8usize];
    let mut initial_only = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-i" || a == "--initial" { initial_only = true; }
        else if a == "-t" || a == "--tabs" {
            i += 1;
            if i >= args.len() { usage("expand", "option requires an argument -- 't'"); return; }
            stops = match expand_tabstops(&args[i]) { Some(v) => v, None => { usage("expand", "invalid tab size"); return; } };
        } else if let Some(v) = a.strip_prefix("--tabs=") {
            stops = match expand_tabstops(v) { Some(v) => v, None => { usage("expand", "invalid tab size"); return; } };
        } else if a.starts_with("-t") && a.len() > 2 {
            stops = match expand_tabstops(&a[2..]) { Some(v) => v, None => { usage("expand", "invalid tab size"); return; } };
        } else if a.starts_with('-') && a != "-" {
            usage("expand", &format!("invalid option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    for f in &files {
        let Some(data) = read_file("expand", f) else { continue; };
        let mut out = Vec::with_capacity(data.len());
        let mut col = 0usize;
        let mut leading = true;
        for &b in &data {
            match b {
                b'\n' => { out.push(b); col = 0; leading = true; }
                b'\t' => {
                    if !initial_only || leading {
                        let ns = next_stop(col, &stops);
                        for _ in col..ns { out.push(b' '); }
                        col = ns;
                    } else {
                        out.push(b);
                        col = next_stop(col, &stops);
                    }
                }
                b'\r' => { out.push(b); col = 0; }
                b'\x08' => { out.push(b); col = col.saturating_sub(1); }
                _ => {
                    out.push(b);
                    col += 1;
                    if b != b' ' { leading = false; }
                }
            }
        }
        print_bytes(&out);
    }
}

pub fn cmd_unexpand(rest: &str) -> () {
    let args = split_args(rest);
    let mut stops = vec![8usize];
    let mut all = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-a" || a == "--all" { all = true; }
        else if a == "--first-only" { all = false; }
        else if a == "-t" || a == "--tabs" {
            i += 1;
            if i >= args.len() { usage("unexpand", "option requires an argument -- 't'"); return; }
            stops = match expand_tabstops(&args[i]) { Some(v) => v, None => { usage("unexpand", "invalid tab size"); return; } };
        } else if let Some(v) = a.strip_prefix("--tabs=") {
            stops = match expand_tabstops(v) { Some(v) => v, None => { usage("unexpand", "invalid tab size"); return; } };
        } else if a.starts_with("-t") && a.len() > 2 {
            stops = match expand_tabstops(&a[2..]) { Some(v) => v, None => { usage("unexpand", "invalid tab size"); return; } };
        } else if a.starts_with('-') && a != "-" {
            usage("unexpand", &format!("invalid option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    for f in &files {
        let Some(data) = read_file("unexpand", f) else { continue; };
        let mut out = Vec::with_capacity(data.len());
        let mut col = 0usize;
        let mut pending = 0usize;
        let mut leading = true;
        let flush = |out: &mut Vec<u8>, col: &mut usize, pending: &mut usize, allow: bool| {
            while *pending > 0 {
                if allow {
                    let ns = next_stop(*col, &stops);
                    let dist = ns - *col;
                    if dist <= *pending {
                        out.push(b'\t');
                        *col = ns;
                        *pending -= dist;
                        continue;
                    }
                }
                out.push(b' ');
                *col += 1;
                *pending -= 1;
            }
        };
        for &b in &data {
            match b {
                b' ' => pending += 1,
                b'\t' => {
                    let allow = all || leading;
                    flush(&mut out, &mut col, &mut pending, allow);
                    out.push(b'\t');
                    col = next_stop(col, &stops);
                }
                b'\n' => {
                    let allow = all || leading;
                    flush(&mut out, &mut col, &mut pending, allow);
                    out.push(b'\n');
                    col = 0;
                    leading = true;
                }
                _ => {
                    let allow = all || leading;
                    flush(&mut out, &mut col, &mut pending, allow);
                    out.push(b);
                    col += 1;
                    if b != b'\r' && b != b'\x08' { leading = false; }
                }
            }
        }
        flush(&mut out, &mut col, &mut pending, all || leading);
        print_bytes(&out);
    }
}

pub fn cmd_od(rest: &str) -> () {
    let args = split_args(rest);
    let mut addr_radix = b'o'; // o, d, x, n
    let mut type_spec = "o2".to_string();
    let mut skip: usize = 0;
    let mut limit: Option<usize> = None;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-A" || a == "--address-radix" {
            i += 1;
            if i >= args.len() { usage("od", "option requires an argument -- 'A'"); return; }
            addr_radix = args[i].as_bytes().first().copied().unwrap_or(b'o');
        } else if a.starts_with("-A") && a.len() > 2 {
            addr_radix = a.as_bytes()[2];
        } else if let Some(v) = a.strip_prefix("--address-radix=") {
            addr_radix = v.as_bytes().first().copied().unwrap_or(b'o');
        } else if a == "-t" || a == "--format" {
            i += 1;
            if i >= args.len() { usage("od", "option requires an argument -- 't'"); return; }
            type_spec = args[i].clone();
        } else if a.starts_with("-t") && a.len() > 2 {
            type_spec = a[2..].to_string();
        } else if let Some(v) = a.strip_prefix("--format=") {
            type_spec = v.to_string();
        } else if a == "-N" || a == "--read-bytes" {
            i += 1;
            if i >= args.len() { usage("od", "option requires an argument -- 'N'"); return; }
            limit = parse_size(&args[i]).map(|v| v as usize);
        } else if a.starts_with("-N") && a.len() > 2 {
            limit = parse_size(&a[2..]).map(|v| v as usize);
        } else if a == "-j" || a == "--skip-bytes" {
            i += 1;
            if i >= args.len() { usage("od", "option requires an argument -- 'j'"); return; }
            skip = parse_size(&args[i]).map(|v| v as usize).unwrap_or(0);
        } else if a.starts_with("-j") && a.len() > 2 {
            skip = parse_size(&a[2..]).map(|v| v as usize).unwrap_or(0);
        } else if a == "-v" || a == "--output-duplicates" { }
        else if a == "-c" { type_spec = "c".to_string(); }
        else if a == "-b" { type_spec = "o1".to_string(); }
        else if a == "-x" { type_spec = "x2".to_string(); }
        else if a == "-d" { type_spec = "u2".to_string(); }
        else if a.starts_with('-') && a != "-" {
            usage("od", &format!("invalid option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    let mut all_data: Vec<u8> = Vec::new();
    for f in &files {
        let Some(d) = read_file("od", f) else { return; };
        all_data.extend_from_slice(&d);
    }
    if skip >= all_data.len() {
        if addr_radix != b'n' {
            print_od_addr(0, addr_radix);
            kprintln!();
        }
        return;
    }
    let mut data = &all_data[skip..];
    if let Some(n) = limit {
        if n < data.len() { data = &data[..n]; }
    }
    let ts = type_spec.split(',').next().unwrap_or("o2");
    let bytes_per = ts.chars().last().and_then(|c| c.to_digit(10)).unwrap_or(2).max(1) as usize;
    let code = ts.chars().next().unwrap_or('o');
    let per_line = (16 / bytes_per).max(1);
    let mut off = 0usize;
    while off < data.len() {
        let want = (per_line * bytes_per).min(16);
        let chunk = &data[off..(off + want).min(data.len())];
        if addr_radix != b'n' {
            print_od_addr(off, addr_radix);
            kprint!(" ");
        }
        if code == 'c' {
            for (k, &b) in chunk.iter().enumerate() {
                if k > 0 { kprint!(" "); }
                let s = match b {
                    b'\n' => "\\n".to_string(),
                    b'\t' => "\\t".to_string(),
                    b'\r' => "\\r".to_string(),
                    b'\0' => "\\0".to_string(),
                    b' '..=b'~' => format!("  {}", b as char),
                    _ => format!("{:03o}", b),
                };
                kprint!("{:>3}", s);
            }
        } else {
            let mut idx = 0usize;
            let mut first = true;
            while idx < chunk.len() {
                let mut val: u64 = 0;
                for k in 0..bytes_per {
                    if idx + k < chunk.len() {
                        val |= (chunk[idx + k] as u64) << (8 * k);
                    }
                }
                if !first { kprint!(" "); }
                first = false;
                match code {
                    'x' => kprint!("{:0width$x}", val, width = bytes_per * 2),
                    'o' => kprint!("{:0width$o}", val, width = ((bytes_per * 8) + 2) / 3),
                    'u' | 'd' => kprint!("{:>width$}", val, width = bytes_per * 3),
                    _ => kprint!("{:0width$o}", val, width = ((bytes_per * 8) + 2) / 3),
                }
                idx += bytes_per;
            }
        }
        kprintln!();
        off += per_line * bytes_per;
    }
    if addr_radix != b'n' {
        print_od_addr(data.len(), addr_radix);
        kprintln!();
    }
}

fn grep_class(pattern: &[u8], pi: usize) -> Option<usize> {
    let mut i = pi + 1;
    if i < pattern.len() && matches!(pattern[i], b'^' | b'!') { i += 1; }
    let mut any = false;
    if i < pattern.len() && pattern[i] == b']' { i += 1; }
    while i < pattern.len() && pattern[i] != b']' {
        if i + 2 < pattern.len() && pattern[i + 1] == b'-' && pattern[i + 2] != b']' {
            i += 3;
        } else {
            i += 1;
        }
        any = true;
    }
    if i >= pattern.len() || !any { return None; }
    Some(i + 1)
}

fn grep_class_matches(pattern: &[u8], pi: usize, input: u8) -> Option<(usize, bool)> {
    let mut i = pi + 1;
    let negated = i < pattern.len() && matches!(pattern[i], b'^' | b'!');
    if negated { i += 1; }
    let mut found = false;
    let mut any = false;
    if i < pattern.len() && pattern[i] == b']' {
        found = input == b']';
        any = true;
        i += 1;
    }
    while i < pattern.len() && pattern[i] != b']' {
        let lo = pattern[i];
        if i + 2 < pattern.len() && pattern[i + 1] == b'-' && pattern[i + 2] != b']' {
            let hi = pattern[i + 2];
            found |= lo <= input && input <= hi;
            i += 3;
        } else {
            found |= input == lo;
            i += 1;
        }
        any = true;
    }
    if i >= pattern.len() || !any { return None; }
    Some((i + 1, if negated { !found } else { found }))
}

fn grep_regex_at(line: &[u8], pattern: &[u8], mut li: usize, pi: usize, whole: bool, extended: bool) -> Option<usize> {
    if pi == pattern.len() { return if !whole || li == line.len() { Some(li) } else { None }; }
    if pattern[pi] == b'$' && pi + 1 == pattern.len() { return if li == line.len() { Some(li) } else { None }; }
    if pattern[pi] == b'[' {
        if let Some(next) = grep_class(pattern, pi) {
            let quant = if next < pattern.len() && (pattern[next] == b'*' || extended && matches!(pattern[next], b'+' | b'?')) { Some(pattern[next]) } else { None };
            if let Some(q) = quant {
                let after = next + 1;
                let can_match = |b| grep_class_matches(pattern, pi, b).map(|x| x.1).unwrap_or(false);
                if q != b'+' { if let Some(end) = grep_regex_at(line, pattern, li, after, whole, extended) { return Some(end); } }
                if q != b'?' { while li < line.len() && can_match(line[li]) {
                    li += 1;
                    if let Some(end) = grep_regex_at(line, pattern, li, after, whole, extended) { return Some(end); }
                } } else if li < line.len() && can_match(line[li]) {
                    li += 1;
                    if let Some(end) = grep_regex_at(line, pattern, li, after, whole, extended) { return Some(end); }
                }
                return None;
            }
            if li < line.len() && grep_class_matches(pattern, pi, line[li]).map(|x| x.1).unwrap_or(false) {
                return grep_regex_at(line, pattern, li + 1, next, whole, extended);
            }
            return None;
        }
    }
    let (token, next, any) = if pattern[pi] == b'\\' && pi + 1 < pattern.len() {
        (pattern[pi + 1], pi + 2, false)
    } else {
        (pattern[pi], pi + 1, pattern[pi] == b'.')
    };
    let quant = if next < pattern.len() && (pattern[next] == b'*' || extended && matches!(pattern[next], b'+' | b'?')) { Some(pattern[next]) } else { None };
    if let Some(q) = quant {
        let after = next + 1;
        let can_match = |b| any || token == b;
        if q != b'+' { if let Some(end) = grep_regex_at(line, pattern, li, after, whole, extended) { return Some(end); } }
        if q == b'?' {
            if li < line.len() && can_match(line[li]) {
                return grep_regex_at(line, pattern, li + 1, after, whole, extended);
            }
            return None;
        }
        while li < line.len() && can_match(line[li]) {
            li += 1;
            if let Some(end) = grep_regex_at(line, pattern, li, after, whole, extended) { return Some(end); }
        }
        None
    } else if li < line.len() && (any || token == line[li]) {
        grep_regex_at(line, pattern, li + 1, next, whole, extended)
    } else {
        None
    }
}

/// Length of the longest prefix of `line` matching basic regex `pattern`
/// anchored at the start (used by `expr STRING : REGEX`).
pub fn regex_prefix_len(line: &[u8], pattern: &[u8]) -> Option<usize> {
    if pattern.is_empty() { return Some(0); }
    grep_regex_at(line, pattern, 0, 0, false, false)
}

fn grep_match(line: &[u8], pattern: &[u8], fixed: bool, whole: bool, word: bool, extended: bool) -> bool {
    if pattern.is_empty() { return true; }
    let anchored_start = !fixed && pattern.first() == Some(&b'^');
    let body = &pattern[anchored_start as usize..];
    if body.is_empty() { return line.is_empty(); }
    let starts: alloc::vec::Vec<usize> = if anchored_start || whole { alloc::vec![0] } else { (0..=line.len()).collect() };
    for start in starts {
        if whole && start != 0 { continue; }
        let matched_end = if fixed {
            let end = start.saturating_add(body.len());
            if end <= line.len() && &line[start..end] == body && (!whole || end == line.len()) { Some(end) } else { None }
        } else {
            grep_regex_at(line, body, start, 0, whole, extended)
        };
        if let Some(end) = matched_end {
            if !word || ((start == 0 || !line[start - 1].is_ascii_alphanumeric() && line[start - 1] != b'_')
                && (end == line.len() || !line[end].is_ascii_alphanumeric() && line[end] != b'_')) { return true; }
        }
    }
    false
}

pub fn cmd_grep(rest: &str) {
    let args = split_args(rest);
    let mut ignore_case = false;
    let mut invert = false;
    let mut number = false;
    let mut count = false;
    let mut files_only = false;
    let mut no_files = false;
    let mut quiet = false;
    let mut fixed = false;
    let mut extended = false;
    let mut whole = false;
    let mut word = false;
    let mut before_context = 0usize;
    let mut after_context = 0usize;
    let mut group_separator = true;
    let mut patterns: Vec<String> = Vec::new();
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { files.extend_from_slice(&args[i + 1..]); break; }
        if a == "-e" || a == "--regexp" {
            i += 1;
            if i == args.len() { usage("grep", "option requires a pattern"); return; }
            patterns.push(args[i].clone());
        } else if a == "-f" || a == "--file" {
            i += 1;
            if i == args.len() { usage("grep", "option requires a file name"); return; }
            let Some(contents) = read_file("grep", &args[i]) else { return; };
            if contents.is_empty() { patterns.push(String::new()); }
            for (s, e) in line_ranges(&contents) {
                let end = if e > s && contents[e - 1] == b'\n' { e - 1 } else { e };
                patterns.push(String::from_utf8_lossy(&contents[s..end]).into_owned());
            }
        } else if a == "-i" || a == "--ignore-case" { ignore_case = true; }
        else if a == "-v" || a == "--invert-match" { invert = true; }
        else if a == "-n" || a == "--line-number" { number = true; }
        else if a == "-c" || a == "--count" { count = true; }
        else if a == "-l" || a == "--files-with-matches" { files_only = true; }
        else if a == "-L" || a == "--files-without-match" { no_files = true; }
        else if a == "-q" || a == "--quiet" || a == "--silent" { quiet = true; }
        else if a == "-F" || a == "--fixed-strings" { fixed = true; }
        else if a == "-E" || a == "--extended-regexp" { extended = true; }
        else if a == "-x" || a == "--line-regexp" { whole = true; }
        else if a == "-w" || a == "--word-regexp" { word = true; }
        else if a == "--no-group-separator" { group_separator = false; }
        else if a == "-A" || a == "--after-context" || a == "-B" || a == "--before-context" || a == "-C" || a == "--context" {
            i += 1;
            if i >= args.len() { usage("grep", "option requires an argument"); return; }
            let Ok(n) = args[i].parse::<usize>() else { usage("grep", "invalid context length"); return; };
            if a == "-A" || a == "--after-context" { after_context = n; }
            else if a == "-B" || a == "--before-context" { before_context = n; }
            else { before_context = n; after_context = n; }
        }
        else if let Some(v) = a.strip_prefix("--after-context=") {
            match v.parse::<usize>() { Ok(n) => after_context = n, Err(_) => { usage("grep", "invalid context length"); return; } }
        }
        else if let Some(v) = a.strip_prefix("--before-context=") {
            match v.parse::<usize>() { Ok(n) => before_context = n, Err(_) => { usage("grep", "invalid context length"); return; } }
        }
        else if let Some(v) = a.strip_prefix("--context=") {
            match v.parse::<usize>() { Ok(n) => { before_context = n; after_context = n; }, Err(_) => { usage("grep", "invalid context length"); return; } }
        }
        else if ["-A", "-B", "-C"].iter().any(|p| a.starts_with(p) && a.len() > p.len()) {
            let (which, val) = if a.starts_with("-A") { ('A', &a[2..]) } else if a.starts_with("-B") { ('B', &a[2..]) } else { ('C', &a[2..]) };
            let Ok(n) = val.parse::<usize>() else { usage("grep", "invalid context length"); return; };
            if which == 'A' { after_context = n; } else if which == 'B' { before_context = n; } else { before_context = n; after_context = n; }
        }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() { match c {
                'i'=>ignore_case=true,'v'=>invert=true,'n'=>number=true,'c'=>count=true,
                'l'=>files_only=true,'L'=>no_files=true,'q'=>quiet=true,'F'=>fixed=true,
                'x'=>whole=true,'w'=>word=true,'E'=>extended=true,
                _=>{usage("grep",&format!("invalid option -- '{}'",c));return;}
            }}
        } else if a.starts_with('-') && a != "-" { usage("grep", &format!("unrecognized option '{}'", a)); return; }
        else if patterns.is_empty() { patterns.push(a.clone()); }
        else { files.push(a.clone()); }
        i += 1;
    }
    if patterns.is_empty() { usage("grep", "missing pattern"); return; }
    if files.is_empty() { files.push("-".to_string()); }
    let multi = files.len() > 1;
    for path in &files {
        let Some(data) = read_file("grep", path) else { continue; };
        let ranges = line_ranges(&data);
        let mut found = 0usize;
        let mut selected = alloc::vec![false; ranges.len()];
        for (idx, &(s, e)) in ranges.iter().enumerate() {
            let end = if e > s && data[e - 1] == b'\n' { e - 1 } else { e };
            let line = &data[s..end];
            let mut hay = line.to_vec();
            if ignore_case { hay.make_ascii_lowercase(); }
            let matched = patterns.iter().any(|pattern| {
                let mut pat = pattern.as_bytes().to_vec();
                if ignore_case { pat.make_ascii_lowercase(); }
                grep_match(&hay, &pat, fixed, whole, word, extended)
            }) ^ invert;
            if !matched { continue; }
            found += 1;
            selected[idx] = true;
        }
        if quiet && found > 0 { break; }
        if files_only && found > 0 { kprintln!("{}", path); }
        if no_files && found == 0 { kprintln!("{}", path); }
        if count {
            if multi { kprint!("{}:", path); }
            kprintln!("{}", found);
            continue;
        }
        if quiet || files_only || no_files || found == 0 { continue; }
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for (idx, matched) in selected.iter().enumerate() {
            if !matched { continue; }
            let start = idx.saturating_sub(before_context);
            let end = (idx + after_context + 1).min(ranges.len());
            if let Some(last) = groups.last_mut() {
                if start <= last.1 { last.1 = last.1.max(end); continue; }
            }
            groups.push((start, end));
        }
        for (group_idx, (start, end)) in groups.iter().enumerate() {
            if group_idx > 0 && group_separator { kprintln!("--"); }
            for idx in *start..*end {
                let (s, e) = ranges[idx];
                let line_end = if e > s && data[e - 1] == b'\n' { e - 1 } else { e };
                if multi { kprint!("{}{}", path, if selected[idx] { ":" } else { "-" }); }
                if number { kprint!("{}{}", idx + 1, if selected[idx] { ":" } else { "-" }); }
                print_bytes(&data[s..line_end]);
                kprintln!();
            }
        }
    }
}

fn expand_tr_set(set: &str) -> Vec<u8> {
    let b = set.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if i + 3 < b.len() && b[i] == b'[' && b[i + 1] == b':' {
            if let Some(end_rel) = set[i + 2..].find(":]") {
                let name = &set[i + 2..i + 2 + end_rel];
                let class: Vec<u8> = match name {
                    "alnum" => (0u16..=255).filter(|&v| (v as u8).is_ascii_alphanumeric()).map(|v| v as u8).collect(),
                    "alpha" => (0u16..=255).filter(|&v| (v as u8).is_ascii_alphabetic()).map(|v| v as u8).collect(),
                    "blank" => alloc::vec![b' ', b'\t'],
                    "cntrl" => (0u8..=31).chain(core::iter::once(127)).collect(),
                    "digit" => (b'0'..=b'9').collect(),
                    "graph" => (33u8..=126).collect(),
                    "lower" => (b'a'..=b'z').collect(),
                    "print" => (32u8..=126).collect(),
                    "punct" => (33u8..=126).filter(|v| !v.is_ascii_alphanumeric()).collect(),
                    "space" => alloc::vec![b' ', b'\t', b'\n', b'\r', 0x0b, 0x0c],
                    "upper" => (b'A'..=b'Z').collect(),
                    "xdigit" => (b'0'..=b'9').chain(b'A'..=b'F').chain(b'a'..=b'f').collect(),
                    _ => Vec::new(),
                };
                if !class.is_empty() {
                    out.extend(class);
                    i += end_rel + 4;
                    continue;
                }
            }
        }
        let c = if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            let ch = match b[i] {
                b'n' => { i += 1; b'\n' }, b't' => { i += 1; b'\t' }, b'r' => { i += 1; b'\r' }, b'\\' => { i += 1; b'\\' },
                b'0'..=b'7' => {
                    let mut value = 0u16;
                    let mut count = 0;
                    while i < b.len() && count < 3 && (b'0'..=b'7').contains(&b[i]) { value = value * 8 + (b[i] - b'0') as u16; i += 1; count += 1; }
                    value as u8
                }
                x => { i += 1; x }
            };
            ch
        } else { let ch=b[i];i+=1;ch };
        if i + 1 < b.len() && b[i] == b'-' && b[i + 1] >= c {
            let end=b[i+1]; for v in c..=end { out.push(v); } i+=2;
        } else { out.push(c); }
    }
    out
}

pub fn cmd_tr(rest: &str) {
    let args=split_args(rest);let mut delete=false;let mut squeeze=false;let mut complement=false;let mut truncate=false;let mut sets=Vec::new();
    for a in args {if a.starts_with('-')&&a.len()>1&&!a.starts_with("--"){for c in a[1..].chars(){match c{'d'=>delete=true,'s'=>squeeze=true,'c'|'C'=>complement=true,'t'=>truncate=true,_=>{usage("tr",&format!("unsupported option '{}'",a));return;}}}}else{match a.as_str(){"--delete"=>delete=true,"--squeeze-repeats"=>squeeze=true,"--complement"=>complement=true,"--truncate-set1"=>truncate=true,_ if a.starts_with('-')&&a!="-"=>{usage("tr",&format!("unsupported option '{}'",a));return;},_=>sets.push(a)}}}
    if sets.is_empty()||(!delete&&!squeeze&&sets.len()<2)||sets.len()>2||(sets.len()<2&&!delete&&!squeeze){usage("tr","usage: tr [-cds] SET1 [SET2]");return;}
    let mut set1=expand_tr_set(&sets[0]);let set2=sets.get(1).map(|s|expand_tr_set(s)).unwrap_or_default();
    if truncate && !set2.is_empty() {
        if complement {
            let excluded = set1.clone();
            set1 = (0u16..=255).map(|v| v as u8).filter(|b| !excluded.contains(b)).take(set2.len()).collect();
            complement = false;
        } else {
            set1.truncate(set2.len());
        }
    }
    let Some(input)=read_file("tr","-") else{return;};let mut out=Vec::with_capacity(input.len());let mut last=None;
    for b in input {let in_set=set1.contains(&b);let selected=if complement{!in_set}else{in_set};if delete&&selected{continue;}let mapped=if !delete&&selected&&!set2.is_empty(){let pos=set1.iter().position(|x|*x==b);if complement&&pos.is_none(){*set2.last().unwrap()}else{set2[pos.unwrap_or(0).min(set2.len()-1)]}}else{b};
        let squeeze_target=if !squeeze{false}else if delete{set2.contains(&b)}else if set2.is_empty(){selected}else{set2.contains(&mapped)};
        if squeeze_target&&last==Some(mapped){continue;}out.push(mapped);last=Some(mapped);
    }print_bytes(&out);
}

pub fn cmd_tee(rest: &str) {
    let args=split_args(rest);let mut append=false;let mut files=Vec::new();
    for a in args {if a=="-a"||a=="--append"{append=true;}else if a=="-i"||a=="--ignore-interrupts"{}else if a.starts_with('-')&&a!="-"{usage("tee",&format!("invalid option '{}'",a));return;}else{files.push(a)}}
    let Some(data)=read_file("tee","-") else{return;};
    for path in files {let bytes=if append{let mut old=rsfs::read_vec(&path).unwrap_or_default();old.extend_from_slice(&data);old}else{data.clone()};if !write_file("tee",&path,&bytes){return;}}
    print_bytes(&data);
}

pub fn cmd_fold(rest: &str) {
    let args=split_args(rest);let mut width=80usize;let mut spaces=false;let mut files=Vec::new();let mut i=0;
    while i<args.len(){let a=&args[i];if a=="-s"||a=="--spaces"{spaces=true;}else if a=="-b"||a=="--bytes"||a=="-w"||a=="--width"{if a=="-w"||a=="--width"{i+=1;if i>=args.len(){usage("fold","option requires an argument -- 'w'");return;}width=args[i].parse().unwrap_or(0);}}else if let Some(v)=a.strip_prefix("--width="){width=v.parse().unwrap_or(0);}else if a.starts_with("-w")&&a.len()>2{width=a[2..].parse().unwrap_or(0);}else if a.starts_with('-')&&a!="-"{usage("fold",&format!("invalid option '{}'",a));return;}else{files.push(a.clone());}i+=1;}
    if width==0{usage("fold","width must be greater than zero");return;}if files.is_empty(){files.push("-".to_string());}
    for file in files{let Some(data)=read_file("fold",&file)else{continue;};for (s,e) in line_ranges(&data){let has_nl=e>s&&data[e-1]==b'\n';let end=if has_nl{e-1}else{e};let mut at=s;while end-at>width{let mut cut=at+width;if spaces{if let Some(rel)=data[at..cut].iter().rposition(|b|b.is_ascii_whitespace()){if rel>0{cut=at+rel+1;}}}print_bytes(&data[at..cut]);kprintln!();at=cut;}print_bytes(&data[at..end]);if has_nl{kprintln!();}}}
}

pub fn cmd_cmp(rest: &str) {
    let args=split_args(rest);let mut silent=false;let mut list=false;let mut files=Vec::new();
    for a in args{if a=="-s"||a=="--silent"||a=="--quiet"{silent=true;}else if a=="-l"||a=="--verbose"{list=true;}else if a.starts_with('-')&&a!="-"{usage("cmp",&format!("invalid option '{}'",a));return;}else{files.push(a)}}
    if files.len()!=2{usage("cmp","missing operand or extra operand");return;}let Some(a)=read_file("cmp",&files[0])else{return;};let Some(b)=read_file("cmp",&files[1])else{return;};
    let mut different=false;for i in 0..a.len().max(b.len()){let x=a.get(i).copied();let y=b.get(i).copied();if x!=y{different=true;if !silent{if list{kprintln!("{} {:03o} {:03o}",i+1,x.unwrap_or(0),y.unwrap_or(0));}else{let line=1+a[..i.min(a.len())].iter().filter(|&&v|v==b'\n').count();kprintln!("{} {} differ: byte {}, line {}",files[0],files[1],i+1,line);break;}}if !list{break;}}}let _=different;
}

fn join_fields(line: &[u8], delim: Option<u8>) -> Vec<&[u8]> {
    if let Some(d) = delim { return line.split(|&b| b == d).collect(); }
    let mut fields = Vec::new();
    let mut i = 0;
    while i < line.len() {
        while i < line.len() && (line[i] == b' ' || line[i] == b'\t') { i += 1; }
        let start = i;
        while i < line.len() && line[i] != b' ' && line[i] != b'\t' { i += 1; }
        if start < i { fields.push(&line[start..i]); }
    }
    fields
}

pub fn cmd_join(rest: &str) {
    let args=split_args(rest);let mut f1=0usize;let mut f2=0usize;let mut delim=None;let mut unpaired=0u8;let mut only_unpaired=0u8;let mut files=Vec::new();let mut i=0;
    while i<args.len(){let a=&args[i];if a=="-1"||a=="-2"||a=="-a"||a=="-v"||a=="-t"{i+=1;if i>=args.len(){usage("join","option requires an argument");return;}let v=&args[i];match a.as_str(){"-1"=>f1=v.parse::<usize>().ok().and_then(|n|n.checked_sub(1)).unwrap_or(usize::MAX),"-2"=>f2=v.parse::<usize>().ok().and_then(|n|n.checked_sub(1)).unwrap_or(usize::MAX),"-a"=>unpaired|=if v=="1"{1}else if v=="2"{2}else{0},"-v"=>only_unpaired|=if v=="1"{1}else if v=="2"{2}else{0},"-t"=>delim=v.as_bytes().first().copied(),_=>{}}}else if let Some(v)=a.strip_prefix("-t"){delim=v.as_bytes().first().copied();}else if a=="--"{files.extend_from_slice(&args[i+1..]);break;}else if a.starts_with('-')&&a!="-"{usage("join",&format!("invalid option '{}'",a));return;}else{files.push(a.clone());}i+=1;}
    if files.len()!=2||f1==usize::MAX||f2==usize::MAX{usage("join","usage: join [-1 FIELD] [-2 FIELD] [-t CHAR] [-a 1|2] [-v 1|2] FILE1 FILE2");return;}
    let Some(d1)=read_file("join",&files[0])else{return;};let Some(d2)=read_file("join",&files[1])else{return;};
    let rows1:Vec<&[u8]>=split_lines(&d1);let rows2:Vec<&[u8]>=split_lines(&d2);let mut used=alloc::vec![false;rows2.len()];let mut out=Vec::new();
    let emit_row=|out:&mut Vec<u8>,key:&[u8],a:Option<&[u8]>,b:Option<&[u8]>|{let mut first=true;let mut put=|v:&[u8]|{if !first{out.push(delim.unwrap_or(b' '));}out.extend_from_slice(v);first=false;};put(key);if let Some(row)=a{for (idx,v) in join_fields(row,delim).iter().enumerate(){if idx!=f1{put(v);}}}if let Some(row)=b{for (idx,v) in join_fields(row,delim).iter().enumerate(){if idx!=f2{put(v);}}}out.push(b'\n');};
    for row1 in &rows1{let fields1=join_fields(row1,delim);let Some(key1)=fields1.get(f1)else{continue;};let mut matched=false;for (j,row2) in rows2.iter().enumerate(){let fields2=join_fields(row2,delim);let Some(key2)=fields2.get(f2)else{continue;};if key1==key2{matched=true;used[j]=true;if only_unpaired==0{emit_row(&mut out,key1,Some(row1),Some(row2));}}}if !matched&&(unpaired&1!=0||only_unpaired&1!=0){emit_row(&mut out,key1,Some(row1),None);}}
    if only_unpaired&2!=0||unpaired&2!=0{for (j,row2) in rows2.iter().enumerate(){if !used[j]{let fields=join_fields(row2,delim);if let Some(key)=fields.get(f2){emit_row(&mut out,key,None,Some(row2));}}}}
    print_bytes(&out);
}

pub fn cmd_split(rest: &str) {
    let args = split_args(rest);
    let mut lines = Some(1000usize);
    let mut bytes = None;
    let mut line_bytes = None;
    let mut width = 2usize;
    let mut numeric = false;
    let mut hex = false;
    let mut numeric_start = 0usize;
    let mut additional = String::new();
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "-l" || a == "--lines" || a == "-b" || a == "--bytes" || a == "-C" || a == "--line-bytes" || a == "-a" || a == "--suffix-length" || a == "--additional-suffix" {
            i += 1;
            if i >= args.len() { usage("split", "option requires an argument"); return; }
            if a == "--additional-suffix" { additional = args[i].clone(); }
            else if a == "-a" || a == "--suffix-length" { width = args[i].parse().unwrap_or(0); }
            else if a == "-l" || a == "--lines" { lines = Some(args[i].parse().unwrap_or(0)); bytes = None; line_bytes = None; }
            else if a == "-C" || a == "--line-bytes" { line_bytes = parse_size(&args[i]).and_then(|v| usize::try_from(v).ok()); lines = None; bytes = None; }
            else { bytes = parse_size(&args[i]).and_then(|v| usize::try_from(v).ok()); lines = None; line_bytes = None; }
        } else if a == "-d" || a == "--numeric-suffixes" { numeric = true; hex = false; }
        else if let Some(v) = a.strip_prefix("--numeric-suffixes=") { numeric = true; numeric_start = v.parse().unwrap_or(usize::MAX); }
        else if a == "-x" || a == "--hex-suffixes" { hex = true; numeric = false; }
        else if let Some(v) = a.strip_prefix("--hex-suffixes=") { hex = true; numeric = false; numeric_start = usize::from_str_radix(v, 16).unwrap_or(usize::MAX); }
        else if let Some(v) = a.strip_prefix("--lines=") { lines = Some(v.parse().unwrap_or(0)); bytes = None; line_bytes = None; }
        else if let Some(v) = a.strip_prefix("--bytes=") { bytes = parse_size(v).and_then(|n| usize::try_from(n).ok()); lines = None; line_bytes = None; }
        else if let Some(v) = a.strip_prefix("--line-bytes=") { line_bytes = parse_size(v).and_then(|n| usize::try_from(n).ok()); lines = None; bytes = None; }
        else if let Some(v) = a.strip_prefix("--suffix-length=") { width = v.parse().unwrap_or(0); }
        else if let Some(v) = a.strip_prefix("--additional-suffix=") { additional = v.to_string(); }
        else if a.starts_with('-') && a != "-" { usage("split", &format!("invalid option '{}'", a)); return; }
        else { operands.push(a.clone()); }
        i += 1;
    }
    if operands.is_empty() || operands.len() > 2 || width == 0 || lines == Some(0) || bytes == Some(0) || line_bytes == Some(0) {
        usage("split", "usage: split [-l LINES|-b SIZE|-C SIZE] [-a WIDTH] [-d|-x] FILE [PREFIX]"); return;
    }
    let Some(data) = read_file("split", &operands[0]) else { return; };
    let prefix = operands.get(1).map(|s| s.as_str()).unwrap_or("x");
    let ranges = line_ranges(&data);
    let chunks: Vec<&[u8]> = if let Some(size) = bytes {
        data.chunks(size).collect()
    } else if let Some(size) = line_bytes {
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut end = 0usize;
        for &(s, e) in &ranges {
            if end > start && e - start > size { out.push(&data[start..end]); start = s; }
            end = e;
        }
        if end > start { out.push(&data[start..end]); }
        out
    } else {
        let count = lines.unwrap_or(1000);
        let mut out = Vec::new();
        for chunk in ranges.chunks(count) {
            if let (Some((s, _)), Some((_, e))) = (chunk.first(), chunk.last()) { out.push(&data[*s..*e]); }
        }
        out
    };
    let radix = if hex { 16usize } else if numeric { 10usize } else { 26usize };
    for (idx, chunk) in chunks.iter().enumerate() {
        let value = numeric_start.saturating_add(idx);
        let mut n = value;
        let mut suffix = alloc::vec![if numeric { b'0' } else if hex { b'0' } else { b'a' }; width];
        for pos in (0..width).rev() {
            let digit = n % radix;
            suffix[pos] = if numeric { b'0' + digit as u8 } else if hex { b"0123456789abcdef"[digit] } else { b'a' + digit as u8 };
            n /= radix;
        }
        if n > 0 { usage("split", "too many output files for suffix width"); return; }
        let name = alloc::format!("{}{}{}", prefix, core::str::from_utf8(&suffix).unwrap_or(""), additional);
        if !write_file("split", &name, chunk) { return; }
    }
}

fn print_od_addr(n: usize, radix: u8) {
    match radix {
        b'n' => {}
        b'd' => kprint!("{:07}", n),
        b'x' => kprint!("{:07x}", n),
        _ => kprint!("{:07o}", n),
    }
}
