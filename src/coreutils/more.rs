//! More GNU coreutils-compatible text commands: `csplit`, `fmt`, `pr`, `ptx`
//! and `tsort`.  Implemented in Rust for the RustOS shell.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::*;
use crate::rsfs;
use crate::{kprint, kprintln};

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn split_lines_keep(data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for i in 0..data.len() {
        if data[i] == b'\n' {
            out.push(data[start..=i].to_vec());
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(data[start..].to_vec());
    }
    out
}

fn strip_newline(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    if end > 0 && line[end - 1] == b'\n' {
        end -= 1;
    }
    &line[..end]
}

fn bytes_to_string(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Read all files named in `paths` (or standard input if empty) into one
/// vector, printing a diagnostic for unreadable files.
fn read_inputs(cmd: &str, paths: &[String]) -> Option<Vec<u8>> {
    if paths.is_empty() {
        return read_file(cmd, "-");
    }
    let mut out = Vec::new();
    let mut ok = true;
    for p in paths {
        match read_file(cmd, p) {
            Some(mut d) => out.append(&mut d),
            None => ok = false,
        }
    }
    if ok { Some(out) } else { Some(out) }
}

// ---------------------------------------------------------------------------
// csplit
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum CsplitPat {
    Line(i64),
    Regex { pat: String, skip: bool, offset: i64 },
    Repeat(Option<usize>),
}

fn parse_offset(s: &str) -> Option<i64> {
    if s.is_empty() {
        return Some(0);
    }
    if !s.starts_with('+') && !s.starts_with('-') {
        return None;
    }
    s.parse::<i64>().ok()
}

fn parse_csplit_pat(tok: &str) -> Option<CsplitPat> {
    if tok.starts_with('{') && tok.ends_with('}') && tok.len() >= 3 {
        let inner = &tok[1..tok.len() - 1];
        if inner == "*" {
            return Some(CsplitPat::Repeat(None));
        }
        return inner.parse::<usize>().ok().map(|n| CsplitPat::Repeat(Some(n)));
    }
    if tok.len() >= 2 {
        let b = tok.as_bytes();
        if b[0] == b'/' || b[0] == b'%' {
            let delim = b[0] as char;
            let body = &tok[1..];
            let mut pat = String::new();
            let mut chars = body.chars().peekable();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(&n) = chars.peek() {
                        if n == delim {
                            chars.next();
                            pat.push(delim);
                            continue;
                        }
                    }
                    pat.push('\\');
                } else if c == delim {
                    closed = true;
                    break;
                } else {
                    pat.push(c);
                }
            }
            if !closed {
                return None;
            }
            let rest: String = chars.collect();
            let offset = parse_offset(&rest)?;
            return Some(CsplitPat::Regex { pat, skip: delim == '%', offset });
        }
    }
    tok.parse::<i64>().ok().map(CsplitPat::Line)
}

#[derive(Clone)]
enum Atom {
    Lit(u8),
    Any,
    Class(Vec<(u8, u8)>, bool), // ranges, negated
    Start,
    End,
}

fn parse_atom(pat: &[u8], i: usize) -> Option<(Atom, usize)> {
    if i >= pat.len() {
        return None;
    }
    match pat[i] {
        b'.' => Some((Atom::Any, i + 1)),
        b'^' => Some((Atom::Start, i + 1)),
        b'$' => Some((Atom::End, i + 1)),
        b'\\' => {
            if i + 1 < pat.len() {
                Some((Atom::Lit(pat[i + 1]), i + 2))
            } else {
                Some((Atom::Lit(b'\\'), i + 1))
            }
        }
        b'[' => {
            let mut j = i + 1;
            let mut neg = false;
            let mut ranges = Vec::new();
            if j < pat.len() && pat[j] == b'^' {
                neg = true;
                j += 1;
            }
            let mut first = true;
            while j < pat.len() && (pat[j] != b']' || first) {
                first = false;
                let lo = if pat[j] == b'\\' && j + 1 < pat.len() {
                    j += 1;
                    let v = pat[j];
                    j += 1;
                    v
                } else {
                    let v = pat[j];
                    j += 1;
                    v
                };
                if j + 1 < pat.len() && pat[j] == b'-' && pat[j + 1] != b']' {
                    j += 1;
                    let hi = if pat[j] == b'\\' && j + 1 < pat.len() {
                        j += 1;
                        let v = pat[j];
                        j += 1;
                        v
                    } else {
                        let v = pat[j];
                        j += 1;
                        v
                    };
                    ranges.push((lo, hi));
                } else {
                    ranges.push((lo, lo));
                }
            }
            if j < pat.len() && pat[j] == b']' {
                j += 1;
                Some((Atom::Class(ranges, neg), j))
            } else {
                Some((Atom::Lit(b'['), i + 1))
            }
        }
        c => Some((Atom::Lit(c), i + 1)),
    }
}

fn atom_matches(a: &Atom, line: &[u8], pos: usize) -> bool {
    match a {
        Atom::Lit(c) => pos < line.len() && line[pos] == *c,
        Atom::Any => pos < line.len() && line[pos] != b'\n',
        Atom::Class(ranges, neg) => {
            if pos >= line.len() {
                return false;
            }
            let c = line[pos];
            let mut found = false;
            for &(lo, hi) in ranges {
                if c >= lo && c <= hi {
                    found = true;
                    break;
                }
            }
            if *neg { !found } else { found }
        }
        Atom::Start => pos == 0,
        Atom::End => pos == line.len(),
    }
}

fn regex_match_here(line: &[u8], pat: &[u8], pi: usize, li: usize) -> Option<usize> {
    if pi >= pat.len() {
        return Some(li);
    }
    // End-of-line anchor must occur at the end of the pattern to be useful.
    if pat[pi] == b'$' && pi + 1 == pat.len() {
        return if li == line.len() { Some(li) } else { None };
    }
    let (atom, next) = parse_atom(pat, pi)?;
    if matches!(atom, Atom::Start | Atom::End) {
        if atom_matches(&atom, line, li) {
            return regex_match_here(line, pat, next, li);
        }
        return None;
    }
    if next < pat.len() && pat[next] == b'*' {
        let after = next + 1;
        // Greedy is irrelevant: we only need to know whether a match exists.
        if let Some(end) = regex_match_here(line, pat, after, li) {
            return Some(end);
        }
        let mut p = li;
        while atom_matches(&atom, line, p) {
            p += 1;
            if let Some(end) = regex_match_here(line, pat, after, p) {
                return Some(end);
            }
        }
        None
    } else if atom_matches(&atom, line, li) {
        regex_match_here(line, pat, next, li + 1)
    } else {
        None
    }
}

/// Find the first line at or after `from` matching basic regex `pat`.
fn find_regex_line(lines: &[Vec<u8>], pat: &[u8], from: usize) -> Option<usize> {
    let anchored = pat.first() == Some(&b'^');
    let body: &[u8] = if anchored { &pat[1..] } else { pat };
    for i in from..lines.len() {
        let line = strip_newline(&lines[i]);
        if anchored {
            if regex_match_here(line, body, 0, 0).is_some() {
                return Some(i);
            }
        } else {
            for start in 0..=line.len() {
                if regex_match_here(line, body, 0, start).is_some() {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn csplit_file_name(prefix: &str, fmt: Option<&str>, digits: usize, idx: usize) -> String {
    if let Some(f) = fmt {
        let bytes = f.as_bytes();
        let mut out = String::new();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'%' {
                    out.push('%');
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                let mut zero = false;
                let mut width = 0usize;
                while j < bytes.len() && (bytes[j] == b'-' || bytes[j] == b'+' || bytes[j] == b'^' || bytes[j] == b'#' || bytes[j] == b' ') {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'0' {
                    zero = true;
                    j += 1;
                }
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    width = width * 10 + (bytes[j] - b'0') as usize;
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'd' || bytes[j] == b'i' || bytes[j] == b'u') {
                    let num = format!("{}", idx);
                    if width > num.len() {
                        let pad = if zero { '0' } else { ' ' };
                        for _ in 0..(width - num.len()) {
                            out.push(pad);
                        }
                    }
                    out.push_str(&num);
                    i = j + 1;
                    continue;
                }
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        return format!("{}{}", prefix, out);
    }
    let w = if digits == 0 { 2 } else { digits };
    format!("{}{:0width$}", prefix, idx, width = w)
}

pub fn cmd_csplit(rest: &str) -> () {
    let args = split_args(rest);
    let mut prefix = String::from("xx");
    let mut fmt: Option<String> = None;
    let mut digits: usize = 2;
    let mut silent = false;
    let mut keep = false;
    let mut elide_empty = false;
    let mut suppress = false;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        if no_more || !a.starts_with('-') || a == "-" {
            operands.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" { no_more = true; i += 1; continue; }
        if a == "--help" {
            kprintln!("Usage: csplit [OPTION]... FILE PATTERN...");
            kprintln!("Output pieces of FILE separated by PATTERN(s) to files 'xx00', 'xx01', ...,");
            kprintln!("and output byte counts of each piece to standard output.");
            return;
        }
        if a == "--version" { kprintln!("csplit (RustOS coreutils) 0.3"); return; }
        if a == "-s" || a == "-q" || a == "--quiet" || a == "--silent" { silent = true; }
        else if a == "-k" || a == "--keep-files" { keep = true; }
        else if a == "-z" || a == "--elide-empty-files" { elide_empty = true; }
        else if a == "--suppress-matched" { suppress = true; }
        else if a == "-f" || a == "--prefix" {
            i += 1;
            if i >= args.len() { usage("csplit", "option requires an argument -- 'f'"); return; }
            prefix = args[i].clone();
        } else if let Some(v) = a.strip_prefix("--prefix=") {
            prefix = v.to_string();
        } else if let Some(v) = a.strip_prefix("-f") {
            if v.is_empty() { usage("csplit", "option requires an argument -- 'f'"); return; }
            prefix = v.to_string();
        } else if a == "-b" || a == "--suffix-format" {
            i += 1;
            if i >= args.len() { usage("csplit", "option requires an argument -- 'b'"); return; }
            fmt = Some(args[i].clone());
        } else if let Some(v) = a.strip_prefix("--suffix-format=") {
            fmt = Some(v.to_string());
        } else if let Some(v) = a.strip_prefix("-b") {
            if v.is_empty() { usage("csplit", "option requires an argument -- 'b'"); return; }
            fmt = Some(v.to_string());
        } else if a == "-n" || a == "--digits" {
            i += 1;
            if i >= args.len() { usage("csplit", "option requires an argument -- 'n'"); return; }
            match args[i].parse::<usize>() {
                Ok(n) if n > 0 => digits = n,
                _ => { kprintln!("csplit: '{}': invalid number", args[i]); return; }
            }
        } else if let Some(v) = a.strip_prefix("--digits=") {
            match v.parse::<usize>() {
                Ok(n) if n > 0 => digits = n,
                _ => { kprintln!("csplit: '{}': invalid number", v); return; }
            }
        } else if a.starts_with("-n") {
            match a[2..].parse::<usize>() {
                Ok(n) if n > 0 => digits = n,
                _ => { kprintln!("csplit: '{}': invalid number", &a[2..]); return; }
            }
        } else {
            // A negative line-number pattern.
            if a.parse::<i64>().is_ok() {
                operands.push(a.clone());
                i += 1;
                continue;
            }
            usage("csplit", &format!("invalid option -- '{}'", &a[1..]));
            return;
        }
        i += 1;
    }
    if operands.is_empty() {
        usage("csplit", "missing operand");
        return;
    }
    let file = operands.remove(0);
    if operands.is_empty() {
        usage("csplit", &format!("missing operand after '{}'", file));
        return;
    }
    let mut pats: Vec<CsplitPat> = Vec::new();
    for tok in &operands {
        match parse_csplit_pat(tok) {
            Some(p) => pats.push(p),
            None => {
                kprintln!("csplit: '{}': invalid pattern", tok);
                return;
            }
        }
    }
    let Some(data) = read_file("csplit", &file) else { return; };
    let lines = split_lines_keep(&data);
    let nlines = lines.len() as i64;

    let mut created: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut failed = false;
    let mut idx = 0usize;
    let mut cur: usize = 0;

    #[derive(Clone)]
    enum Last {
        None,
        Line(i64, i64), // step, last target
        Regex { pat: String, offset: i64, matched: usize },
    }
    let mut last = Last::None;

    let write_piece = |idx: &mut usize,
                       prefix: &str,
                       fmt: Option<&str>,
                       digits: usize,
                       silent: bool,
                       elide_empty: bool,
                       created: &mut Vec<String>,
                       slice: &[Vec<u8>]|
     -> bool {
        let total: usize = slice.iter().map(|l| l.len()).sum();
        if elide_empty && total == 0 {
            return true;
        }
        let mut bytes = Vec::with_capacity(total);
        for l in slice { bytes.extend_from_slice(l); }
        let name = csplit_file_name(prefix, fmt, digits, *idx);
        if let Err(e) = rsfs::write_file(&name, &bytes) {
            kprintln!("csplit: {}: {}", name, errno_message(e));
            return false;
        }
        created.push(name);
        if !silent {
            kprintln!("{}", total);
        }
        *idx += 1;
        true
    };

    // `do_regex` returns Ok(Some((match_idx, target))) or Ok(None) if no match.
    let do_regex = |pat: &str,
                    offset: i64,
                    from: usize,
                    lines: &[Vec<u8>]|
     -> Result<Option<(usize, i64)>, ()> {
        let Some(m) = find_regex_line(lines, pat.as_bytes(), from) else { return Ok(None); };
        let target = m as i64 + offset;
        if target < 0 || target > nlines {
            return Err(());
        }
        Ok(Some((m, target)))
    };

    for pat in &pats {
        match pat {
            CsplitPat::Repeat(count) => {
                match last.clone() {
                    Last::None => {
                        errors.push("csplit: '{}': invalid pattern".to_string());
                        failed = true;
                        break;
                    }
                    Last::Line(step, prev_target) => {
                        let n = count.unwrap_or(usize::MAX);
                        let mut base = prev_target;
                        let mut rep = 0usize;
                        loop {
                            if rep >= n { break; }
                            rep += 1;
                            let target = base + step;
                            if target < cur as i64 || target < 0 || target >= nlines {
                                failed = true;
                                errors.push(format!(
                                    "csplit: '{}': line number out of range on repetition {}",
                                    step, rep
                                ));
                                break;
                            }
                            let t = target as usize;
                            let ok = write_piece(&mut idx, &prefix, fmt.as_deref(), digits, silent,
                                elide_empty, &mut created, &lines[cur..t]);
                            if !ok { failed = true; break; }
                            cur = t;
                            base = target;
                            last = Last::Line(step, base);
                            if count.is_none() && base + step >= nlines {
                                failed = true;
                                errors.push(format!(
                                    "csplit: '{}': line number out of range on repetition {}",
                                    step, rep + 1
                                ));
                                break;
                            }
                        }
                    }
                    Last::Regex { pat: rpat, offset, matched } => {
                        let n = count.unwrap_or(usize::MAX);
                        let mut rep = 0usize;
                        let mut from = matched + 1;
                        loop {
                            if rep >= n { break; }
                            rep += 1;
                            let found = match do_regex(&rpat, offset, from, &lines) {
                                Ok(v) => v,
                                Err(_) => {
                                    failed = true;
                                    errors.push(format!("csplit: '{}': match not found", rpat));
                                    break;
                                }
                            };
                            let Some((m, target)) = found else {
                                if count.is_some() {
                                    failed = true;
                                    errors.push(format!(
                                        "csplit: '{}': match not found on repetition {}",
                                        rpat, rep
                                    ));
                                }
                                break;
                            };
                            let t = if target < 0 { 0 } else if target as usize > lines.len() { lines.len() } else { target as usize };
                            if t < cur {
                                failed = true;
                                errors.push(format!("csplit: '{}': line number out of range", rpat));
                                break;
                            }
                            let end = if suppress && offset == 0 { m } else { t };
                            let end = end.max(cur);
                            let ok = write_piece(&mut idx, &prefix, fmt.as_deref(), digits, silent,
                                elide_empty, &mut created, &lines[cur..end]);
                            if !ok { failed = true; break; }
                            cur = if suppress && offset == 0 { (end + 1).min(lines.len()) } else { t };
                            from = m + 1;
                            last = Last::Regex { pat: rpat.clone(), offset, matched: m };
                        }
                    }
                }
            }
            CsplitPat::Line(n) => {
                let target = if *n < 0 { nlines + *n } else { *n - 1 };
                if target < cur as i64 || target < 0 || target >= nlines {
                    failed = true;
                    errors.push(format!("csplit: '{}': line number out of range", n));
                    break;
                }
                let t = target as usize;
                if !write_piece(&mut idx, &prefix, fmt.as_deref(), digits, silent, elide_empty,
                    &mut created, &lines[cur..t]) {
                    failed = true;
                    break;
                }
                cur = t;
                last = Last::Line(*n, target);
            }
            CsplitPat::Regex { pat: rpat, skip, offset } => {
                let found = match do_regex(rpat, *offset, cur, &lines) {
                    Ok(v) => v,
                    Err(_) => {
                        failed = true;
                        errors.push(format!("csplit: '{}': line number out of range", rpat));
                        break;
                    }
                };
                let Some((m, target)) = found else {
                    failed = true;
                    errors.push(format!("csplit: '{}': match not found", rpat));
                    break;
                };
                if target < 0 || target as usize > lines.len() {
                    failed = true;
                    errors.push(format!("csplit: '{}': line number out of range", rpat));
                    break;
                }
                let t = target as usize;
                if t < cur {
                    failed = true;
                    errors.push(format!("csplit: '{}': line number out of range", rpat));
                    break;
                }
                if *skip {
                    cur = t;
                } else {
                    let end = if suppress && *offset == 0 { m } else { t };
                    let end = end.max(cur);
                    if !write_piece(&mut idx, &prefix, fmt.as_deref(), digits, silent, elide_empty,
                        &mut created, &lines[cur..end]) {
                        failed = true;
                        break;
                    }
                    cur = if suppress && *offset == 0 { (end + 1).min(lines.len()) } else { t };
                }
                last = Last::Regex { pat: rpat.clone(), offset: *offset, matched: m };
            }
        }
        if failed { break; }
    }

    if !failed {
        if cur < lines.len() || (!elide_empty) {
            if !write_piece(&mut idx, &prefix, fmt.as_deref(), digits, silent, elide_empty,
                &mut created, &lines[cur..]) {
                failed = true;
            }
        }
    } else if keep && cur <= lines.len() {
        let _ = write_piece(&mut idx, &prefix, fmt.as_deref(), digits, silent, elide_empty,
            &mut created, &lines[cur..]);
    }

    for e in &errors {
        kprintln!("{}", e);
    }
    if failed && !keep {
        for name in &created {
            let _ = rsfs::delete(name);
        }
    }
}

// ---------------------------------------------------------------------------
// fmt
// ---------------------------------------------------------------------------

struct FmtOpts {
    width: usize,
    goal: usize,
    prefix: String,
    split_only: bool,
    uniform: bool,
    crown: bool,
    tagged: bool,
}

fn leading_ws(s: &str) -> &str {
    let idx = s.find(|c: char| !c.is_whitespace()).unwrap_or(s.len());
    &s[..idx]
}

/// Split a line body into (gap_before, word) pairs, preserving the exact
/// whitespace runs when `uniform` is false.
fn split_words(s: &str, uniform: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut gap = String::new();
    while i < bytes.len() {
        let c = s[i..].chars().next().unwrap();
        if c.is_whitespace() {
            if uniform {
                if !out.is_empty() {
                    gap.push(' ');
                }
                while i < bytes.len() {
                    let ch = s[i..].chars().next().unwrap();
                    if !ch.is_whitespace() { break; }
                    i += ch.len_utf8();
                }
                continue;
            }
            let start = i;
            while i < bytes.len() {
                let ch = s[i..].chars().next().unwrap();
                if !ch.is_whitespace() { break; }
                i += ch.len_utf8();
            }
            gap.push_str(&s[start..i]);
            continue;
        }
        let start = i;
        while i < bytes.len() {
            let ch = s[i..].chars().next().unwrap();
            if ch.is_whitespace() { break; }
            i += ch.len_utf8();
        }
        let word = s[start..i].to_string();
        let g = if out.is_empty() { String::new() } else { core::mem::take(&mut gap) };
        if out.is_empty() { gap.clear(); }
        out.push((g, word));
    }
    out
}

/// Join consecutive lines into one logical paragraph and wrap it.
fn wrap_paragraph(lines_in: &[String], o: &FmtOpts, first_indent: &str, cont_indent: &str,
                  prefix_mode: bool) -> Vec<String> {
    // Build word stream.
    let mut tokens: Vec<(String, String)> = Vec::new(); // (gap, word)
    for (li, raw) in lines_in.iter().enumerate() {
        let content = if prefix_mode {
            raw.strip_prefix(&o.prefix).unwrap_or(raw)
        } else if li == 0 {
            raw.strip_prefix(first_indent).unwrap_or(raw)
        } else {
            raw.strip_prefix(cont_indent).unwrap_or(raw)
        };
        let parts = split_words(content.trim_end(), o.uniform);
        for (pi, (gap, word)) in parts.into_iter().enumerate() {
            if tokens.is_empty() {
                tokens.push((String::new(), word));
            } else if pi == 0 {
                // Joining lines: one space between the previous word and this one.
                tokens.push((if o.uniform { " ".to_string() } else { " ".to_string() }, word));
            } else {
                let mut g = gap;
                if o.uniform { g = " ".to_string(); }
                tokens.push((g, word));
            }
        }
    }
    if tokens.is_empty() {
        return vec![String::new()];
    }
    let eff_width = if prefix_mode {
        o.width.saturating_sub(o.prefix.len()).max(1)
    } else {
        // Indentation is part of the line width like GNU fmt.
        o.width.max(1)
    };
    let eff_goal = if o.goal == 0 { eff_width } else { o.goal };
    let first_pfx = if prefix_mode { o.prefix.clone() } else { first_indent.to_string() };
    let cont_pfx = if prefix_mode { o.prefix.clone() } else { cont_indent.to_string() };
    let mut out: Vec<String> = Vec::new();
    let mut cur = first_pfx.clone();
    let mut cur_content_len = 0usize;
    let mut first_on_line = true;
    for (gap, word) in tokens.iter() {
        let gap_use = if first_on_line { 0 } else { gap.chars().count() };
        let candidate_len = cur.chars().count() + gap_use + word.chars().count();
        let limit = if prefix_mode { o.width.max(1) } else { eff_width };
        if !first_on_line && candidate_len > limit {
            out.push(cur.clone());
            cur = cont_pfx.clone();
            cur.push_str(word);
            cur_content_len = cont_pfx.chars().count() + word.chars().count();
            first_on_line = false;
            continue;
        }
        if !first_on_line {
            cur.push_str(gap);
            cur_content_len += gap.chars().count();
        }
        cur.push_str(word);
        cur_content_len += word.chars().count();
        first_on_line = false;
        let total = cur.chars().count();
        let g = if prefix_mode { o.goal + o.prefix.len() } else { eff_goal };
        if total >= g && !word.is_empty() {
            // Break after reaching the goal unless this is the last word.
            out.push(cur.clone());
            // Mark that a new line must start, lazily handled below.
            cur = cont_pfx.clone();
            first_on_line = true;
            cur_content_len = 0;
        }
    }
    if first_on_line && out.is_empty() {
        out.push(cur);
    } else if !first_on_line {
        // `cur` has content on the current line.
        out.push(cur);
    } else if cur.chars().count() > cont_pfx.chars().count() {
        out.push(cur);
    }
    let _ = cur_content_len;
    out
}

pub fn cmd_fmt(rest: &str) -> () {
    let args = split_args(rest);
    let mut o = FmtOpts {
        width: 75,
        goal: 0,
        prefix: String::new(),
        split_only: false,
        uniform: false,
        crown: false,
        tagged: false,
    };
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        if no_more || !a.starts_with('-') || a == "-" {
            files.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" { no_more = true; i += 1; continue; }
        if a == "--help" {
            kprintln!("Usage: fmt [-WIDTH] [OPTION]... [FILE]...");
            kprintln!("Reformat each paragraph in the FILE(s), writing to standard output.");
            kprintln!("The option -WIDTH is an abbreviated form of --width=DIGITS.");
            return;
        }
        if a == "--version" { kprintln!("fmt (RustOS coreutils) 0.3"); return; }
        if a == "-s" || a == "--split-only" { o.split_only = true; }
        else if a == "-u" || a == "--uniform-spacing" { o.uniform = true; }
        else if a == "-c" || a == "--crown-margin" { o.crown = true; }
        else if a == "-t" || a == "--tagged-paragraph" { o.tagged = true; }
        else if a == "--prefix" || a == "-p" {
            i += 1;
            if i >= args.len() { usage("fmt", "option requires an argument -- 'p'"); return; }
            o.prefix = args[i].clone();
        } else if let Some(v) = a.strip_prefix("--prefix=") {
            o.prefix = v.to_string();
        } else if let Some(v) = a.strip_prefix("-p") {
            if v.is_empty() { usage("fmt", "option requires an argument -- 'p'"); return; }
            o.prefix = v.to_string();
        } else if a == "--width" || a == "-w" {
            i += 1;
            if i >= args.len() { usage("fmt", "option requires an argument -- 'w'"); return; }
            match args[i].parse::<usize>() {
                Ok(n) if n > 0 => o.width = n,
                _ => { kprintln!("fmt: invalid width: '{}'", args[i]); return; }
            }
        } else if let Some(v) = a.strip_prefix("--width=") {
            match v.parse::<usize>() {
                Ok(n) if n > 0 => o.width = n,
                _ => { kprintln!("fmt: invalid width: '{}'", v); return; }
            }
        } else if let Some(v) = a.strip_prefix("-w") {
            match v.parse::<usize>() {
                Ok(n) if n > 0 => o.width = n,
                _ => { kprintln!("fmt: invalid width: '{}'", v); return; }
            }
        } else if a == "--goal" || a == "-g" {
            i += 1;
            if i >= args.len() { usage("fmt", "option requires an argument -- 'g'"); return; }
            match args[i].parse::<usize>() {
                Ok(n) if n > 0 => o.goal = n,
                _ => { kprintln!("fmt: invalid goal: '{}'", args[i]); return; }
            }
        } else if let Some(v) = a.strip_prefix("--goal=") {
            match v.parse::<usize>() {
                Ok(n) if n > 0 => o.goal = n,
                _ => { kprintln!("fmt: invalid goal: '{}'", v); return; }
            }
        } else if let Some(v) = a.strip_prefix("-g") {
            match v.parse::<usize>() {
                Ok(n) if n > 0 => o.goal = n,
                _ => { kprintln!("fmt: invalid goal: '{}'", v); return; }
            }
        } else if a.starts_with('-') && a[1..].chars().all(|c| c.is_ascii_digit()) {
            match a[1..].parse::<usize>() {
                Ok(n) if n > 0 => o.width = n,
                _ => { kprintln!("fmt: invalid width: '{}'", &a[1..]); return; }
            }
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    's' => o.split_only = true,
                    'u' => o.uniform = true,
                    'c' => o.crown = true,
                    't' => o.tagged = true,
                    _ => { usage("fmt", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else {
            usage("fmt", &format!("unrecognized option '{}'", a));
            return;
        }
        i += 1;
    }
    if files.len() > 1 {
        usage("fmt", &format!("extra operand '{}'", files[1]));
        return;
    }
    if o.goal == 0 {
        o.goal = (o.width * 93 + 50) / 100;
        if o.goal == 0 { o.goal = 1; }
    }
    if o.goal > o.width { o.goal = o.width; }
    let Some(data) = read_inputs("fmt", &files) else { return; };
    let text = bytes_to_string(&data);
    let raw_lines: Vec<&str> = text.split('\n').collect();
    // Drop the empty element after a final newline (but keep interior blanks).
    let mut lines: Vec<&str> = raw_lines;
    if text.ends_with('\n') {
        lines.pop();
    }
    let mut out: Vec<String> = Vec::new();
    let mut idx = 0usize;
    while idx < lines.len() {
        let line = lines[idx];
        if line.trim().is_empty() {
            out.push(String::new());
            idx += 1;
            continue;
        }
        if !o.prefix.is_empty() && !line.starts_with(&o.prefix) {
            out.push(line.to_string());
            idx += 1;
            continue;
        }
        if o.split_only {
            let (indent, content) = if !o.prefix.is_empty() {
                (o.prefix.clone(), line.strip_prefix(&o.prefix).unwrap_or(line).to_string())
            } else {
                let ind = leading_ws(line).to_string();
                let c = line[ind.len()..].to_string();
                (ind, c)
            };
            let mut s = FmtOpts { width: o.width, goal: o.goal, prefix: o.prefix.clone(), split_only: false,
                uniform: o.uniform, crown: o.crown, tagged: o.tagged };
            s.goal = o.goal;
            let wrapped = wrap_paragraph(&[format!("{}{}", indent, content)], &s, &indent, &indent, !o.prefix.is_empty());
            out.extend(wrapped);
            idx += 1;
            continue;
        }
        // Collect a paragraph.
        let mut para: Vec<String> = Vec::new();
        let first_indent = if !o.prefix.is_empty() {
            o.prefix.clone()
        } else if o.crown || o.tagged {
            leading_ws(line).to_string()
        } else {
            leading_ws(line).to_string()
        };
        let base_indent = first_indent.clone();
        para.push(line.to_string());
        idx += 1;
        while idx < lines.len() {
            let l = lines[idx];
            if l.trim().is_empty() { break; }
            if !o.prefix.is_empty() {
                if !l.starts_with(&o.prefix) { break; }
            } else {
                let ind = leading_ws(l);
                if o.crown || o.tagged {
                    if para.len() >= 2 && ind != leading_ws(&para[1]) { break; }
                    if para.len() == 1 && ind.is_empty() && !leading_ws(&para[0]).is_empty() {
                        // Second line has a different indent: crown margin starts a new paragraph only on further change.
                    }
                } else if ind != base_indent {
                    break;
                }
            }
            para.push(l.to_string());
            idx += 1;
        }
        let cont_indent = if (o.crown || o.tagged) && para.len() >= 2 {
            leading_ws(&para[1]).to_string()
        } else {
            base_indent.clone()
        };
        let wrapped = wrap_paragraph(&para, &o, &base_indent, &cont_indent, !o.prefix.is_empty());
        out.extend(wrapped);
    }
    for l in &out {
        kprintln!("{}", l);
    }
}

// ---------------------------------------------------------------------------
// pr
// ---------------------------------------------------------------------------

pub fn cmd_pr(rest: &str) -> () {
    let args = split_args(rest);
    let mut omit_header = false;
    let mut header = String::new();
    let mut page_len: usize = 66;
    let mut width: usize = 72;
    let mut number: Option<String> = None;
    let mut indent: usize = 0;
    let mut double = false;
    let mut form_feed = false;
    let mut first_line: usize = 1;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        if no_more || !a.starts_with('-') || a == "-" {
            files.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" { no_more = true; i += 1; continue; }
        if a.starts_with("--") {
            let (name, eqval) = match a.find('=') {
                Some(p) => (&a[..p], Some(a[p + 1..].to_string())),
                None => (a.as_str(), None),
            };
            let mut take_value = |need: &str| -> Option<String> {
                if let Some(v) = eqval.clone() { return Some(v); }
                i += 1;
                if i < args.len() { Some(args[i].clone()) } else {
                    usage("pr", &format!("option '{}' requires an argument", need));
                    None
                }
            };
            let ok = match name {
                "--help" => {
                    kprintln!("Usage: pr [OPTION]... [FILE]...");
                    kprintln!("Paginate or columnate FILE(s) for printing.");
                    return;
                }
                "--version" => { kprintln!("pr (RustOS coreutils) 0.3"); return; }
                "--omit-header" => { omit_header = true; true }
                "--form-feed" => { form_feed = true; true }
                "--double-space" => { double = true; true }
                "--join-lines" | "--merge" | "--across" | "--no-file-warnings"
                | "--show-nonprinting" | "--show-control-chars" | "--omit-pagination" => true,
                "--separator" | "--sep-string" | "--date-format" | "--expand-tabs"
                | "--output-tabs" | "--columns" => true,
                "--number-lines" => { number = Some(eqval.clone().unwrap_or_else(|| "\t".to_string())); true }
                "--header" => match take_value(name) { Some(v) => { header = v; true } None => false },
                "--length" => match take_value(name) {
                    Some(v) => match v.parse::<usize>() { Ok(n) => { page_len = n; true } Err(_) => { kprintln!("pr: invalid page length '{}'", v); false } }
                    None => false,
                },
                "--width" => match take_value(name) {
                    Some(v) => match v.parse::<usize>() { Ok(n) if n > 0 => { width = n; true } _ => { kprintln!("pr: invalid page width '{}'", v); false } }
                    None => false,
                },
                "--indent" => match take_value(name) {
                    Some(v) => match v.parse::<usize>() { Ok(n) => { indent = n; true } Err(_) => { kprintln!("pr: invalid indent '{}'", v); false } }
                    None => false,
                },
                "--first-line-number" => match take_value(name) {
                    Some(v) => match v.parse::<usize>() { Ok(n) => { first_line = n; true } Err(_) => { kprintln!("pr: invalid line number '{}'", v); false } }
                    None => false,
                },
                other => { usage("pr", &format!("unrecognized option '{}'", other)); false }
            };
            if !ok { return; }
            i += 1;
            continue;
        }
        // Short option cluster.
        if a[1..].chars().all(|c| c.is_ascii_digit()) {
            // -COLUMN: accepted, rendered as a single column.
            i += 1;
            continue;
        }
        let chars: Vec<char> = a[1..].chars().collect();
        let mut j = 0usize;
        let mut bad = false;
        while j < chars.len() {
            let c = chars[j];
            match c {
                't' => { omit_header = true; j += 1; }
                'F' => { form_feed = true; j += 1; }
                'd' => { double = true; j += 1; }
                'J' | 'v' | 'r' | 'a' | 'm' => { j += 1; }
                'n' => {
                    let rest: String = chars[j + 1..].iter().collect();
                    number = Some(if rest.is_empty() { "\t".to_string() } else { rest });
                    j = chars.len();
                }
                'h' | 'l' | 'w' | 'o' | 'N' => {
                    let rest: String = chars[j + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            usage("pr", &format!("option requires an argument -- '{}'", c));
                            return;
                        }
                        args[i].clone()
                    };
                    match c {
                        'h' => header = val,
                        'l' => match val.parse::<usize>() { Ok(n) => page_len = n, Err(_) => { kprintln!("pr: invalid page length '{}'", val); return; } },
                        'w' => match val.parse::<usize>() { Ok(n) if n > 0 => width = n, _ => { kprintln!("pr: invalid page width '{}'", val); return; } },
                        'o' => match val.parse::<usize>() { Ok(n) => indent = n, Err(_) => { kprintln!("pr: invalid indent '{}'", val); return; } },
                        'N' => match val.parse::<usize>() { Ok(n) => first_line = n, Err(_) => { kprintln!("pr: invalid line number '{}'", val); return; } },
                        _ => {}
                    }
                    j = chars.len();
                }
                's' | 'S' | 'D' | 'e' | 'i' | 'c' | 'T' => { j = chars.len(); }
                _ => {
                    usage("pr", &format!("invalid option -- '{}'", c));
                    bad = true;
                    break;
                }
            }
        }
        if bad { return; }
        i += 1;
    }
    let Some(data) = read_inputs("pr", &files) else { return; };
    if data.is_empty() {
        return;
    }
    let mut rows: Vec<String> = Vec::new();
    let mut line_no = first_line;
    let mut start = 0usize;
    let mut processed_any = false;
    for idx in 0..=data.len() {
        let end = idx == data.len();
        if !end && data[idx] != b'\n' {
            continue;
        }
        if end && start == data.len() && processed_any {
            break;
        }
        let raw = if end && start == data.len() {
            &data[data.len()..]
        } else {
            strip_newline(&data[start..idx])
        };
        let mut line = String::new();
        for _ in 0..indent {
            line.push(' ');
        }
        if let Some(sep) = &number {
            line.push_str(&format!("{:>5}{}", line_no, sep));
            line_no += 1;
        }
        line.push_str(&bytes_to_string(raw));
        rows.push(line);
        if double {
            rows.push(String::new());
        }
        processed_any = true;
        start = idx + 1;
        if end {
            break;
        }
    }
    if rows.is_empty() {
        return;
    }
    let headers = !omit_header && page_len > 10;
    if !headers {
        for r in &rows {
            kprintln!("{}", r);
        }
        return;
    }
    let body_cap = page_len - 10;
    let t = crate::rtc::now();
    let date = match t {
        Some(t) => format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute),
        None => "1970-01-01 00:00".to_string(),
    };
    let mut page: usize = 1;
    let mut pos = 0usize;
    while pos < rows.len() {
        let end = (pos + body_cap).min(rows.len());
        // Header (5 lines).
        kprintln!();
        kprintln!();
        let right = format!("Page {}", page);
        let left = &date;
        let mut line3 = String::new();
        if width > left.chars().count() + right.chars().count() {
            let mid = width - left.chars().count() - right.chars().count();
            line3.push_str(left);
            if !header.is_empty() && header.chars().count() <= mid {
                let before = (mid - header.chars().count()) / 2;
                for _ in 0..before { line3.push(' '); }
                line3.push_str(&header);
                for _ in 0..(mid - before - header.chars().count()) { line3.push(' '); }
            } else {
                for _ in 0..mid { line3.push(' '); }
            }
            line3.push_str(&right);
        } else {
            line3.push_str(left);
            line3.push(' ');
            line3.push_str(&right);
        }
        kprintln!("{}", line3);
        kprintln!();
        kprintln!();
        // Body.
        for r in &rows[pos..end] {
            kprintln!("{}", r);
        }
        for _ in (end - pos)..body_cap {
            kprintln!();
        }
        if form_feed {
            kprint!("\x0c");
        } else {
            for _ in 0..5 { kprintln!(); }
        }
        page += 1;
        pos = end;
    }
}

// ---------------------------------------------------------------------------
// ptx
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum PtxFormat {
    Plain,
    Roff,
    Tex,
}

pub fn cmd_ptx(rest: &str) -> () {
    let args = split_args(rest);
    let mut format = PtxFormat::Plain;
    let mut auto_ref = false;
    let mut right_refs = false;
    let mut ignore_case = false;
    let mut width: usize = 72;
    let mut macro_name = String::from("xx");
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut no_more = false;
    while i < args.len() {
        let a = &args[i];
        if no_more || !a.starts_with('-') || a == "-" {
            files.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" { no_more = true; i += 1; continue; }
        if a == "--help" {
            kprintln!("Usage: ptx [OPTION]... [INPUT]...");
            kprintln!("Output a permuted index, including context, of the words in INPUT.");
            return;
        }
        if a == "--version" { kprintln!("ptx (RustOS coreutils) 0.3"); return; }
        if a == "-G" || a == "--traditional" || a == "-O" || a == "--format=roff" { format = PtxFormat::Roff; }
        else if a == "-T" || a == "--format=tex" { format = PtxFormat::Tex; }
        else if a == "-A" || a == "--auto-reference" { auto_ref = true; }
        else if a == "-R" || a == "--right-side-refs" { right_refs = true; }
        else if a == "-r" || a == "--references" { }
        else if a == "-i" || a == "--ignore-case" { ignore_case = true; }
        else if a == "-t" || a == "--typeset-mode" { }
        else if a == "-w" || a == "--width" {
            i += 1;
            if i >= args.len() { usage("ptx", "option requires an argument -- 'w'"); return; }
            match args[i].parse::<usize>() { Ok(n) if n > 0 => width = n, _ => { kprintln!("ptx: invalid width: '{}'", args[i]); return; } }
        } else if let Some(v) = a.strip_prefix("--width=") {
            match v.parse::<usize>() { Ok(n) if n > 0 => width = n, _ => { kprintln!("ptx: invalid width: '{}'", v); return; } }
        } else if a.starts_with("-w") && a.len() > 2 {
            match a[2..].parse::<usize>() { Ok(n) if n > 0 => width = n, _ => { kprintln!("ptx: invalid width: '{}'", &a[2..]); return; } }
        } else if a == "-F" || a == "--flag-truncation" || a == "-M" || a == "--macro-name" || a == "-S" || a == "--sentence-regexp"
            || a == "-b" || a == "--break-file" || a == "-f" || a == "--ignore-file" || a == "-o" || a == "--only-file" {
            i += 1;
            if i >= args.len() { usage("ptx", "option requires an argument"); return; }
            if a == "-M" || a == "--macro-name" { macro_name = args[i].clone(); }
        } else if let Some(v) = a.strip_prefix("--macro-name=") {
            macro_name = v.to_string();
        } else if a == "--format=plain" { format = PtxFormat::Plain; }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'G' | 'O' => format = PtxFormat::Roff,
                    'T' => format = PtxFormat::Tex,
                    'A' => auto_ref = true,
                    'R' => right_refs = true,
                    'r' => {}
                    'i' => ignore_case = true,
                    't' => {}
                    _ => { usage("ptx", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else {
            usage("ptx", &format!("unrecognized option '{}'", a));
            return;
        }
        i += 1;
    }
    if files.len() > 1 {
        usage("ptx", &format!("extra operand '{}'", files[1]));
        return;
    }
    let display_file = files.first().cloned().unwrap_or_else(|| "-".to_string());
    let Some(data) = read_inputs("ptx", &files) else { return; };
    let text = bytes_to_string(&data);
    struct Rotation {
        key: String,
        left: String,
        keyword: String,
        right: String,
        line_no: usize,
        pos: usize,
    }
    let mut rotations: Vec<Rotation> = Vec::new();
    for (li, line) in text.lines().enumerate() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.is_empty() { continue; }
        for (pos, word) in words.iter().enumerate() {
            let left = words[..pos].join(" ");
            let right = words[pos + 1..].join(" ");
            let key = if ignore_case { word.to_lowercase() } else { word.to_string() };
            rotations.push(Rotation { key, left, keyword: word.to_string(), right, line_no: li + 1, pos });
        }
    }
    rotations.sort_by(|a, b| {
        a.key.cmp(&b.key).then(a.line_no.cmp(&b.line_no)).then(a.pos.cmp(&b.pos))
    });
    let _ = right_refs;
    if rotations.is_empty() {
        return;
    }
    match format {
        PtxFormat::Plain => {
            let half = (width / 2).max(8);
            for r in &rotations {
                let mut left_field = String::new();
                if !r.left.is_empty() {
                    left_field.push_str(&r.left);
                    left_field.push(' ');
                }
                left_field.push_str(&r.keyword);
                // Right-align left_field in its half, truncating from the left
                // if it does not fit.
                let lf_chars: Vec<char> = left_field.chars().collect();
                let shown = if lf_chars.len() > half { &lf_chars[lf_chars.len() - half..] } else { &lf_chars[..] };
                let pad = half.saturating_sub(shown.len());
                let mut line = String::new();
                if auto_ref {
                    line.push_str(&format!("{}:{}:", display_file, r.line_no));
                }
                for _ in 0..pad { line.push(' '); }
                for c in shown { line.push(*c); }
                line.push_str("  ");
                let right_avail = width.saturating_sub(half + 2).max(4);
                let rc: Vec<char> = r.right.chars().collect();
                let rshown = if rc.len() > right_avail { &rc[..right_avail] } else { &rc[..] };
                for c in rshown { line.push(*c); }
                kprintln!("{}", line);
            }
        }
        PtxFormat::Roff => {
            for r in &rotations {
                kprintln!(".{} \"{}\" \"{}\" \"{}\" \"\"", macro_name, r.left, r.keyword, r.right);
            }
        }
        PtxFormat::Tex => {
            for r in &rotations {
                kprintln!("\\{} {{{}}}{{{}}}{{{}}}{{}}", macro_name, r.left, r.keyword, r.right);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// tsort
// ---------------------------------------------------------------------------

struct TsNode {
    name: String,
    count: usize,
    printed: bool,
    succ: Vec<usize>,
}

fn ts_find_or_add(nodes: &mut Vec<TsNode>, map: &mut Vec<(String, usize)>, name: &str) -> usize {
    for (n, idx) in map.iter() {
        if n == name {
            return *idx;
        }
    }
    let idx = nodes.len();
    nodes.push(TsNode { name: name.to_string(), count: 0, printed: false, succ: Vec::new() });
    map.push((name.to_string(), idx));
    idx
}

pub fn cmd_tsort(rest: &str) -> () {
    let args = split_args(rest);
    let mut files: Vec<String> = Vec::new();
    for a in &args {
        if a == "--help" {
            kprintln!("Usage: tsort [OPTION] [FILE]");
            kprintln!("Write totally ordered list consistent with the partial ordering in FILE.");
            return;
        } else if a == "--version" { kprintln!("tsort (RustOS coreutils) 0.3"); return; }
        else if a == "--" { continue; }
        else if a.starts_with('-') && a != "-" {
            usage("tsort", &format!("invalid option -- '{}'", &a[1..]));
            return;
        } else {
            files.push(a.clone());
        }
    }
    if files.len() > 1 {
        usage("tsort", &format!("extra operand '{}'", files[1]));
        return;
    }
    let display = files.first().cloned().unwrap_or_else(|| "-".to_string());
    let Some(data) = read_inputs("tsort", &files) else { return; };
    let text = bytes_to_string(&data);
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.len() % 2 != 0 {
        kprintln!("tsort: {}: input contains an odd number of tokens", display);
        return;
    }
    let mut nodes: Vec<TsNode> = Vec::new();
    let mut map: Vec<(String, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 1 < tokens.len() {
        let a = tokens[i];
        let b = tokens[i + 1];
        i += 2;
        if a == b {
            continue;
        }
        let j = ts_find_or_add(&mut nodes, &mut map, a);
        let k = ts_find_or_add(&mut nodes, &mut map, b);
        nodes[k].count += 1;
        // GNU tsort prepends each successor to the predecessor's list.
        nodes[j].succ.insert(0, k);
    }
    let n = nodes.len();
    let mut remaining = n;
    let mut sorted_idx: Vec<usize> = (0..n).collect();
    sorted_idx.sort_by(|&a, &b| nodes[a].name.cmp(&nodes[b].name));
    let mut queue: VecDeque<usize> = VecDeque::new();
    loop {
        for &idx in &sorted_idx {
            if !nodes[idx].printed && nodes[idx].count == 0 {
                queue.push_back(idx);
            }
        }
        while let Some(id) = queue.pop_front() {
            if nodes[id].printed {
                continue;
            }
            nodes[id].printed = true;
            remaining -= 1;
            kprintln!("{}", nodes[id].name);
            let succs = nodes[id].succ.clone();
            for s in succs {
                if nodes[s].count > 0 {
                    nodes[s].count -= 1;
                }
                if nodes[s].count == 0 && !nodes[s].printed {
                    queue.push_back(s);
                }
            }
        }
        if remaining == 0 {
            return;
        }
        // Break a cycle: report it, then remove one relation from it.
        let start = sorted_idx.iter().copied().find(|&x| !nodes[x].printed).unwrap_or(0);
        // Walk successors (preferring those with remaining predecessors) to
        // locate a cycle.
        let mut path: Vec<usize> = Vec::new();
        let mut cur = start;
        let cycle: Vec<usize>;
        loop {
            if let Some(p) = path.iter().position(|&x| x == cur) {
                cycle = path[p..].to_vec();
                break;
            }
            path.push(cur);
            let next = nodes[cur].succ.iter().copied().find(|&s| !nodes[s].printed);
            match next {
                Some(s) => cur = s,
                None => {
                    cycle = vec![cur];
                    break;
                }
            }
        }
        kprintln!("tsort: {}: input contains a loop:", display);
        for &c in &cycle {
            kprintln!("tsort: {}", nodes[c].name);
        }
        let mut broke = false;
        if cycle.len() > 1 {
            let from = cycle[cycle.len() - 1];
            let to = cycle[0];
            if let Some(pos) = nodes[from].succ.iter().position(|&s| s == to) {
                nodes[from].succ.remove(pos);
                nodes[to].count = nodes[to].count.saturating_sub(1);
                broke = true;
            }
        }
        if !broke {
            // Fall back to removing any relation between two unprinted nodes.
            'outer: for u in 0..n {
                if nodes[u].printed { continue; }
                for pos in 0..nodes[u].succ.len() {
                    let v = nodes[u].succ[pos];
                    if !nodes[v].printed {
                        nodes[u].succ.remove(pos);
                        nodes[v].count = nodes[v].count.saturating_sub(1);
                        broke = true;
                        break 'outer;
                    }
                }
            }
        }
        if !broke {
            // Should be unreachable; avoid an infinite loop by printing the rest.
            for &idx in &sorted_idx {
                if !nodes[idx].printed {
                    nodes[idx].printed = true;
                    kprintln!("{}", nodes[idx].name);
                }
            }
            return;
        }
    }
}
