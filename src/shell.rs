//! A tiny line-based kernel shell with command history and Tab completion.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use crate::interrupts::TIMER_HZ;
use crate::keyboard::{KEY_DOWN, KEY_UP};
use crate::{kprint, kprintln};
use spin::Mutex;

/// Print the shell prompt, including the current RSFS directory.
fn print_prompt_now() {
    match crate::rsfs::cwd_path() {
        Ok(p) if p != "/" => kprint!("{}@rustos:{}$ ", crate::users::current_name(), p),
        _ => kprint!("{}@rustos:/$ ", crate::users::current_name()),
    }
}

/// Read an interactive password without echoing its contents to the console.
pub(crate) fn read_secret(prompt: &str) -> Option<String> {
    kprint!("{}", prompt);
    let mut secret = String::new();
    loop {
        let poll_ticks = crate::interrupts::TICKS.load(Ordering::Relaxed);
        crate::input::poll();
        if let Some(c) = crate::keyboard::pop().or_else(crate::serial::try_read) {
            match c {
                b'\r' | b'\n' => {
                    kprintln!("");
                    return Some(secret);
                }
                3 | 0x1B => {
                    kprintln!("^C");
                    return None;
                }
                8 | 0x7F => {
                    if secret.pop().is_some() {
                        kprint!("\x08 \x08");
                    }
                }
                0x15 => {
                    for _ in 0..secret.len() {
                        kprint!("\x08 \x08");
                    }
                    secret.clear();
                }
                b if (0x20..0x7F).contains(&b) && secret.len() < 64 => {
                    secret.push(b as char);
                    kprint!("*");
                }
                _ => {}
            }
        } else if crate::interrupts::TICKS.load(Ordering::Relaxed) == poll_ticks {
            x86_64::instructions::interrupts::enable_and_hlt();
        }
    }
}
const LINE_MAX: usize = 512;
const HISTORY_MAX: usize = 16;
const TAB_WIDTH: usize = 4;
const ALIAS_MAX: usize = 64;
const ALIAS_NAME_MAX: usize = 32;
const ALIAS_VALUE_MAX: usize = 256;

/// A named command abbreviation persisted in `/config/<user>/aliases`.
#[derive(Clone)]
pub struct AliasEntry {
    pub name: String,
    pub value: String,
}

static ALIASES: Mutex<Vec<AliasEntry>> = Mutex::new(Vec::new());

fn valid_alias_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    match bytes.next() {
        Some(b) if b.is_ascii_alphabetic() || b == b'_' => {}
        _ => return false,
    }
    name.len() <= ALIAS_NAME_MAX
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// Current aliases in definition order (used by Tab completion and Settings).
pub fn alias_list() -> Vec<AliasEntry> {
    ALIASES.lock().clone()
}

/// Reload aliases from the active user's `/config/<username>/aliases`.
pub fn reload_aliases() {
    let loaded = crate::config::load_aliases()
        .into_iter()
        .filter(|(name, value)| valid_alias_name(name) && value.len() <= ALIAS_VALUE_MAX)
        .map(|(name, value)| AliasEntry { name, value })
        .collect();
    *ALIASES.lock() = loaded;
}

fn alias_lookup(name: &str) -> Option<String> {
    ALIASES
        .lock()
        .iter()
        .find(|e| e.name == name)
        .map(|e| e.value.clone())
}

fn persist_aliases(list: &[AliasEntry]) -> bool {
    let pairs: Vec<(String, String)> = list
        .iter()
        .map(|e| (e.name.clone(), e.value.clone()))
        .collect();
    crate::config::save_aliases(&pairs)
}

/// Define or replace an alias and persist it in the current user's config.
pub fn alias_set(name: &str, value: &str) -> Result<(), &'static str> {
    let name = name.trim();
    let value = value.trim();
    if !valid_alias_name(name) {
        return Err("invalid alias name (start with a letter or _, then letters, digits, _ - .)");
    }
    if value.is_empty() {
        return Err("alias value cannot be empty");
    }
    if value.len() > ALIAS_VALUE_MAX {
        return Err("alias value is too long (maximum 256 bytes)");
    }
    if value.bytes().any(|b| b == b'\n' || b == b'\r') {
        return Err("alias value must fit on one line");
    }
    let mut list = ALIASES.lock();
    let previous = list.clone();
    if let Some(entry) = list.iter_mut().find(|e| e.name == name) {
        entry.value = String::from(value);
    } else if list.len() >= ALIAS_MAX {
        return Err("too many aliases (maximum 64)");
    } else {
        list.push(AliasEntry {
            name: String::from(name),
            value: String::from(value),
        });
    }
    if !persist_aliases(&list) {
        *list = previous;
        return Err("cannot save /config/<user>/aliases");
    }
    Ok(())
}

/// Remove one alias and persist the updated list.
pub fn alias_remove(name: &str) -> Result<(), &'static str> {
    let mut list = ALIASES.lock();
    let Some(pos) = list.iter().position(|e| e.name == name) else {
        return Err("not found");
    };
    let previous = list.clone();
    list.remove(pos);
    if !persist_aliases(&list) {
        *list = previous;
        return Err("cannot save /config/<user>/aliases");
    }
    Ok(())
}

/// Remove every alias for the active user.
pub fn alias_clear() -> Result<(), &'static str> {
    let mut list = ALIASES.lock();
    if list.is_empty() {
        return Ok(());
    }
    let previous = list.clone();
    list.clear();
    if !persist_aliases(&list) {
        *list = previous;
        return Err("cannot save /config/<user>/aliases");
    }
    Ok(())
}

fn is_alias_token_end(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b';' | b'|' | b'<' | b'>')
}

fn split_first_token(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && !is_alias_token_end(bytes[i]) {
        i += 1;
    }
    (&s[..i], &s[i..])
}

/// Resolve an alias word, following chained aliases while guarding against loops.
fn expand_alias_word(name: &str) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut value = alias_lookup(name)?;
    seen.push(String::from(name));
    for _ in 0..15 {
        let (head, tail) = split_first_token(value.trim_start());
        if head.is_empty() || seen.iter().any(|seen_name| seen_name == head) {
            break;
        }
        let Some(next) = alias_lookup(head) else { break; };
        seen.push(String::from(head));
        let mut merged = next;
        merged.push_str(tail);
        value = merged;
    }
    Some(value)
}

/// Expand aliases at command positions (start of line and after `;` or `|`).
/// Quoted text, redirection targets, and arguments are left untouched.
fn expand_aliases(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 16);
    let mut i = 0usize;
    let mut quote = 0u8;
    let mut expect_command = true;
    while i < bytes.len() {
        let c = bytes[i];
        if quote != 0 {
            if c == b'\\' && quote == b'"' && i + 1 < bytes.len() {
                out.push(c as char);
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            out.push(c as char);
            i += 1;
            if c == quote {
                quote = 0;
            }
            continue;
        }
        if expect_command {
            if c == b' ' || c == b'\t' {
                out.push(c as char);
                i += 1;
                continue;
            }
            if c == b';' || c == b'|' {
                out.push(c as char);
                i += 1;
                continue;
            }
            if c != b'<' && c != b'>' && c != b'\'' && c != b'"' && c != b'\\' {
                let start = i;
                while i < bytes.len() && !is_alias_token_end(bytes[i]) {
                    i += 1;
                }
                let word = &line[start..i];
                if let Some(expanded) = expand_alias_word(word) {
                    out.push_str(&expanded);
                } else {
                    out.push_str(word);
                }
                expect_command = false;
                continue;
            }
            expect_command = false;
        }
        match c {
            b'\'' | b'"' => {
                quote = c;
                out.push(c as char);
                i += 1;
            }
            b'\\' => {
                out.push(c as char);
                i += 1;
                if i < bytes.len() {
                    out.push(bytes[i] as char);
                    i += 1;
                }
            }
            b';' | b'|' => {
                out.push(c as char);
                i += 1;
                expect_command = true;
            }
            _ => {
                out.push(c as char);
                i += 1;
            }
        }
    }
    out
}

fn clean_alias_value(s: &str) -> &str {
    let t = s.trim();
    let b = t.as_bytes();
    if b.len() >= 2
        && ((b[0] == b'\'' && b[b.len() - 1] == b'\'')
            || (b[0] == b'"' && b[b.len() - 1] == b'"'))
    {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

/// Command names in alphabetical order (used for Tab completion).
const COMMANDS: [&str; 42] = [
    "alias",
    "append",
    "cat",
    "cd",
    "clear",
    "cp",
    "cpu",
    "crash",
    "date",
    "df",
    "disk",
    "echo",
    "format",
    "fsck",
    "halt",
    "help",
    "history",
    "info",
    "ls",
    "mem",
    "memmap",
    "mkdir",
    "mkfs",
    "mv",
    "pwd",
    "reboot",
    "res",
    "resolution",
    "rm",
    "rmdir",
    "save",
    "scale",
    "settime",
    "shutdown",
    "sleep",
    "stat",
    "storage",
    "ticks",
    "time",
    "touch",
    "unalias",
    "uptime",
];

/// A `save` waiting for the user to confirm overwriting an existing file.
struct PendingSave {
    name: [u8; 128],
    name_len: usize,
    data: [u8; LINE_MAX],
    data_len: usize,
}

static PENDING_SAVE: Mutex<Option<PendingSave>> = Mutex::new(None);
static SUDO_AUTH_VALID: AtomicBool = AtomicBool::new(false);
static SUDO_AUTH_UID: AtomicU32 = AtomicU32::new(u32::MAX);
static SUDO_AUTH_TICK: AtomicU64 = AtomicU64::new(0);
const SUDO_AUTH_WINDOW_TICKS: u64 = 15 * 60 * TIMER_HZ;

fn pending_save() -> bool {
    PENDING_SAVE.lock().is_some()
}

pub static TOTAL_RAM: AtomicU64 = AtomicU64::new(0);
pub static USABLE_RAM: AtomicU64 = AtomicU64::new(0);
pub static MAP_ENTRIES: AtomicU64 = AtomicU64::new(0);

struct History {
    entries: [[u8; LINE_MAX]; HISTORY_MAX],
    lens: [usize; HISTORY_MAX],
    count: usize,
}

impl History {
    const fn new() -> Self {
        History {
            entries: [[0; LINE_MAX]; HISTORY_MAX],
            lens: [0; HISTORY_MAX],
            count: 0,
        }
    }

    fn push(&mut self, line: &[u8]) -> bool {
        if line.is_empty() {
            return false;
        }
        // Skip consecutive duplicates.
        if self.count > 0 {
            let last = self.count - 1;
            if &self.entries[last][..self.lens[last]] == line {
                return false;
            }
        }
        if self.count == HISTORY_MAX {
            for i in 1..HISTORY_MAX {
                self.entries[i - 1] = self.entries[i];
                self.lens[i - 1] = self.lens[i];
            }
            self.count -= 1;
        }
        let n = line.len().min(LINE_MAX);
        self.entries[self.count][..n].copy_from_slice(&line[..n]);
        self.lens[self.count] = n;
        self.count += 1;
        true
    }

    fn get(&self, i: usize) -> &[u8] {
        &self.entries[i][..self.lens[i]]
    }

    fn clear(&mut self) {
        self.count = 0;
    }

    fn serialize(&self) -> alloc::vec::Vec<u8> {
        let mut out = alloc::vec::Vec::new();
        for i in 0..self.count {
            out.extend_from_slice(self.get(i));
            out.push(b'\n');
        }
        out
    }

    fn load_bytes(&mut self, data: &[u8]) {
        self.clear();
        for line in data.split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if !line.is_empty() {
                let _ = self.push(line);
            }
        }
    }
}

/// Interactive shell line editor state. Driven byte-by-byte by the GUI event
/// loop (`feed`) or by dock buttons (`submit`).
pub struct Shell {
    buf: [u8; LINE_MAX],
    len: usize,
    history: History,
    hist_pos: usize, // history.count means "editing a fresh line"
    draft: [u8; LINE_MAX],
    draft_len: usize,
    esc_state: u8, // 0: none, 1: got ESC, 2: got ESC [
}

impl Shell {
    pub const fn new() -> Self {
        Shell {
            buf: [0; LINE_MAX],
            len: 0,
            history: History::new(),
            hist_pos: 0,
            draft: [0; LINE_MAX],
            draft_len: 0,
            esc_state: 0,
        }
    }

    pub fn print_prompt(&self) {
        print_prompt_now();
    }

    fn reset_line(&mut self) {
        self.len = 0;
        self.draft_len = 0;
        self.hist_pos = self.history.count;
    }

    fn load_history(&mut self) {
        if let Some(bytes) = crate::config::load_history() {
            self.history.load_bytes(&bytes);
        } else {
            self.history.clear();
        }
        self.hist_pos = self.history.count;
    }

    fn save_history(&self) {
        crate::config::save_history(&self.history.serialize());
    }

    fn reload_user_config(&mut self) {
        crate::config::ensure_current();
        self.load_history();
        crate::fb::load_clipboard();
        reload_aliases();
        crate::config::apply_saved_wallpaper();
        crate::config::apply_saved_scale();
        crate::config::apply_saved_res();
    }

    /// Feed one byte from the PS/2 keyboard or serial console.
    pub fn feed(&mut self, mut c: u8) {
        crate::fb::scroll_to_bottom();
        // Interpret ESC [ A / ESC [ B from serial terminals as Up / Down.
        if self.esc_state != 0 {
            if self.esc_state == 1 {
                if c == b'[' {
                    self.esc_state = 2;
                    return;
                }
                self.esc_state = 0;
            } else {
                self.esc_state = 0;
                c = match c {
                    b'A' => KEY_UP,
                    b'B' => KEY_DOWN,
                    _ => return,
                };
            }
        }
        if c == 0x1B {
            self.esc_state = 1;
            return;
        }

        match c {
            b'\r' | b'\n' => {
                kprint!("\n");
                let mut line = [0u8; LINE_MAX];
                let n = self.len;
                line[..n].copy_from_slice(&self.buf[..n]);
                self.reset_line();
                if let Ok(s) = core::str::from_utf8(&line[..n]) {
                    if !s.trim().is_empty() && !pending_save() {
                        if self.history.push(s.as_bytes()) {
                            self.save_history();
                        }
                    }
                    execute(s, &self.history);
                    if crate::config::take_reload_request() {
                        self.reload_user_config();
                    }
                }
                if !pending_save() {
                    self.print_prompt();
                }
            }
            // Backspace / DEL
            0x08 | 0x7F => {
                if self.len > 0 {
                    self.len -= 1;
                    kprint!("\x08 \x08");
                }
            }
            // Ctrl+C: discard the current line and any pending overwrite.
            0x03 => {
                *PENDING_SAVE.lock() = None;
                self.reset_line();
                kprint!("^C\n");
                self.print_prompt();
            }
            KEY_UP => {
                history_up(
                    &self.history,
                    &mut self.hist_pos,
                    &mut self.buf,
                    &mut self.len,
                    &mut self.draft,
                    &mut self.draft_len,
                );
            }
            KEY_DOWN => {
                history_down(
                    &self.history,
                    &mut self.hist_pos,
                    &mut self.buf,
                    &mut self.len,
                    &self.draft,
                    self.draft_len,
                );
            }
            b'\t' => handle_tab(&mut self.buf, &mut self.len),
            b if (0x20..0x7F).contains(&b) => {
                if self.len < LINE_MAX {
                    self.buf[self.len] = b;
                    self.len += 1;
                    kprint!("{}", b as char);
                }
            }
            _ => {}
        }
    }

    /// Run a complete command line as if it had been typed and submitted
    /// (used by GUI buttons). The prompt is already on screen, so erase any
    /// partially typed input and type the command after it.
    pub fn submit(&mut self, line: &str) {
        for _ in 0..self.len {
            kprint!("\x08 \x08");
        }
        self.reset_line();
        kprint!("{}\n", line);
        if !line.trim().is_empty() && !pending_save() {
            if self.history.push(line.as_bytes()) {
                self.save_history();
            }
        }
        execute(line, &self.history);
        if crate::config::take_reload_request() {
            self.reload_user_config();
        }
        if !pending_save() {
            self.print_prompt();
        }
    }
}

pub fn run() -> ! {
    let mut shell = Shell::new();
    shell.reload_user_config();
    shell.print_prompt();
    crate::gui::run(&mut shell)
}

/// Replace the current line on screen with `new_line` (cursor redraw).
fn replace_line(buf: &mut [u8; LINE_MAX], len: &mut usize, new_line: &[u8]) {
    for _ in 0..*len {
        kprint!("\x08 \x08");
    }
    let n = new_line.len().min(LINE_MAX);
    buf[..n].copy_from_slice(&new_line[..n]);
    *len = n;
    if let Ok(s) = core::str::from_utf8(&buf[..n]) {
        kprint!("{}", s);
    }
}

fn history_up(
    history: &History,
    hist_pos: &mut usize,
    buf: &mut [u8; LINE_MAX],
    len: &mut usize,
    draft: &mut [u8; LINE_MAX],
    draft_len: &mut usize,
) {
    if *hist_pos == 0 {
        return;
    }
    if *hist_pos == history.count {
        // Save the line being edited so Down can bring it back.
        *draft_len = *len;
        draft[..*len].copy_from_slice(&buf[..*len]);
    }
    *hist_pos -= 1;
    replace_line(buf, len, history.get(*hist_pos));
}

fn history_down(
    history: &History,
    hist_pos: &mut usize,
    buf: &mut [u8; LINE_MAX],
    len: &mut usize,
    draft: &[u8; LINE_MAX],
    draft_len: usize,
) {
    if *hist_pos >= history.count {
        return;
    }
    *hist_pos += 1;
    if *hist_pos == history.count {
        replace_line(buf, len, &draft[..draft_len]);
    } else {
        replace_line(buf, len, history.get(*hist_pos));
    }
}

fn append_bytes(buf: &mut [u8; LINE_MAX], len: &mut usize, bytes: &[u8]) {
    for &b in bytes {
        if *len >= LINE_MAX {
            break;
        }
        buf[*len] = b;
        *len += 1;
        kprint!("{}", b as char);
    }
}

/// Plain Tab behaviour: insert spaces to the next tab stop.
fn insert_tab(buf: &mut [u8; LINE_MAX], len: &mut usize) {
    let mut added = 0;
    while added < TAB_WIDTH && *len < LINE_MAX {
        buf[*len] = b' ';
        *len += 1;
        added += 1;
        kprint!(" ");
    }
}

fn handle_tab(buf: &mut [u8; LINE_MAX], len: &mut usize) {
    // Empty line (or already past the command name): plain tab.
    if *len == 0 {
        insert_tab(buf, len);
        return;
    }
    let prefix = match core::str::from_utf8(&buf[..*len]) {
        Ok(s) => s,
        Err(_) => return,
    };
    if prefix.bytes().any(|b| b.is_ascii_whitespace()) {
        insert_tab(buf, len);
        return;
    }

    // Complete without allocating or sorting on each Tab press.
    let mut first = None;
    let mut n = 0usize;
    let mut lcp = usize::MAX;
    for &cmd in crate::coreutils::COMMAND_NAMES {
        if cmd.starts_with(prefix) {
            record_completion(cmd, &mut first, &mut n, &mut lcp);
        }
    }
    for &cmd in COMMANDS.iter() {
        if cmd.starts_with(prefix) && !crate::coreutils::COMMAND_NAMES.contains(&cmd) {
            record_completion(cmd, &mut first, &mut n, &mut lcp);
        }
    }
    let aliases = alias_list();
    for entry in &aliases {
        let name = entry.name.as_str();
        if name.starts_with(prefix)
            && !crate::coreutils::COMMAND_NAMES.contains(&name)
            && !COMMANDS.contains(&name)
        {
            record_completion(name, &mut first, &mut n, &mut lcp);
        }
    }
    let Some(first) = first else {
        return;
    };

    if n == 1 {
        // Unique match: complete the name and append a separating space.
        let cmd = first.as_bytes();
        append_bytes(buf, len, &cmd[*len..]);
        append_bytes(buf, len, b" ");
        return;
    }

    // Several matches: extend to the longest common prefix.
    if lcp > *len {
        append_bytes(buf, len, &first.as_bytes()[*len..lcp]);
        return;
    }

    // Ambiguous: list the candidates on a new line, then redraw the prompt.
    kprint!("\n");
    let mut printed = 0usize;
    for &cmd in crate::coreutils::COMMAND_NAMES {
        if cmd.starts_with(prefix) {
            print_completion_candidate(cmd, &mut printed);
        }
    }
    for &cmd in COMMANDS.iter() {
        if cmd.starts_with(prefix) && !crate::coreutils::COMMAND_NAMES.contains(&cmd) {
            print_completion_candidate(cmd, &mut printed);
        }
    }
    for entry in &aliases {
        let name = entry.name.as_str();
        if name.starts_with(prefix)
            && !crate::coreutils::COMMAND_NAMES.contains(&name)
            && !COMMANDS.contains(&name)
        {
            print_completion_candidate(name, &mut printed);
        }
    }
    kprint!("\n");
    print_prompt_now();
    kprint!("{}", prefix);
}

fn record_completion<'a>(
    candidate: &'a str,
    first: &mut Option<&'a str>,
    count: &mut usize,
    common_len: &mut usize,
) {
    if let Some(existing) = *first {
        *count += 1;
        let a = existing.as_bytes();
        let b = candidate.as_bytes();
        let limit = (*common_len).min(a.len()).min(b.len());
        let mut i = 0;
        while i < limit && a[i] == b[i] {
            i += 1;
        }
        *common_len = i;
    } else {
        *first = Some(candidate);
        *count = 1;
        *common_len = candidate.len();
    }
}

fn print_completion_candidate(candidate: &str, printed: &mut usize) {
    if *printed > 0 {
        kprint!("  ");
    }
    kprint!("{}", candidate);
    *printed += 1;
}

fn help_command(topic: &str) {
    match topic.trim() {
        "" | "all" => {
            kprintln!("RustOS shell help");
            kprintln!("  help [all|shell|files|text|system|users|COMMAND]");
            kprintln!("  Type a command with no arguments for its usage where available.");
            kprintln!("  Commands marked coreutils are built into the kernel; support follows");
            kprintln!("  RustOS facilities, so process and device features may be unavailable.");
            kprintln!("");
            print_builtin_help();
            for group in ["files", "text", "system", "users", "other"] {
                print_coreutils_group(group);
            }
            kprintln!("Shell features:");
            kprintln!("  alias [NAME[=VALUE]]      list, show, or define a persistent alias");
            kprintln!("  unalias NAME... | -a      remove alias(es); saved in /config/<user>/aliases");
            kprintln!("  command1 | command2       pipe command output");
            kprintln!("  command > FILE            replace an RSFS file");
            kprintln!("  command >> FILE           append to an RSFS file");
            kprintln!("  command < FILE            use an RSFS file as input");
            kprintln!("  Up/Down                   browse history; Tab completes command names");
            kprintln!("  Terminal: drag over text to select it");
            kprintln!("    Ctrl+Shift+C copies selected text to RustOS's internal clipboard");
            kprintln!("    Ctrl+Shift+V types clipboard text into the shell input");
            kprintln!("Desktop: click dock icons to open apps; mouse wheel or Page Up/Down scrolls the terminal.");
            kprintln!("Try: help grep, help chmod, help pipes");
        }
        "shell" => {
            print_builtin_help();
            kprintln!("  alias [NAME[=VALUE]]   list, show, or define an alias");
            kprintln!("  unalias NAME... | -a   remove aliases (saved in /config/<user>/aliases)");
            kprintln!("  pipes   command output flows into the next command");
            kprintln!("  >, >>   write or append command output to an RSFS file");
            kprintln!("  <       read command input from an RSFS file");
            kprintln!("  Tab     complete command names");
            kprintln!("  Up/Down browse command history");
            kprintln!("  Terminal mouse drag selects text");
            kprintln!("  Ctrl+Shift+C copies selected text to RustOS's internal clipboard");
            kprintln!("  Ctrl+Shift+V inserts clipboard text into the shell input");
        }
        "pipes" => {
            kprintln!("Pipeline syntax: COMMAND | COMMAND [| COMMAND ...]");
            kprintln!("Example: cat notes.txt | grep TODO | sort");
            kprintln!("Pipeline output is captured in memory and passed as the next command's input.");
        }
        "redirect" => {
            kprintln!("RSFS redirection:");
            kprintln!("  COMMAND > FILE    create or replace FILE");
            kprintln!("  COMMAND >> FILE   append to FILE");
            kprintln!("  COMMAND < FILE    provide FILE contents as command input");
            kprintln!("Redirection can be used in a pipeline, for example: cat < notes.txt | wc -l");
        }
        "files" | "text" | "system" | "users" | "other" => print_coreutils_group(topic.trim()),
        command => print_one_command(command),
    }
}

fn print_builtin_help() {
    kprintln!("Shell and system commands:");
    kprintln!("  cd PATH, pwd, ls [PATH], cat FILE, mkdir [-p] PATH, rm FILE, rmdir DIR");
    kprintln!("  cp SRC DST, mv SRC DST, touch FILE, stat FILE, df, fsck");
    kprintln!("  save FILE TEXT..., append FILE TEXT..., clear, echo TEXT, history");
    kprintln!("  alias [NAME[=VALUE]], unalias NAME... | -a, settings (GUI dock)");
    kprintln!("  info, cpu, mem, memmap, disk/storage, date, settime, time, res [WxH], scale [PCT|auto]");
    kprintln!("  uptime, ticks, sleep SECONDS, format, mkfs, reboot, shutdown, halt");
}

fn coreutils_group(command: &str) -> &'static str {
    if matches!(command, "cat" | "cp" | "df" | "dir" | "dirname" | "du" | "install" | "ls" | "mkdir" | "mktemp" | "mv" | "pwd" | "readlink" | "realpath" | "rm" | "rmdir" | "stat" | "touch" | "truncate" | "unlink" | "vdir") {
        "files"
    } else if matches!(command, "basename" | "base32" | "base64" | "basenc" | "b2sum" | "cksum" | "cmp" | "comm" | "csplit" | "cut" | "expand" | "fold" | "fmt" | "grep" | "head" | "join" | "md5sum" | "nl" | "od" | "paste" | "pr" | "ptx" | "sha1sum" | "sha224sum" | "sha256sum" | "sha384sum" | "sha512sum" | "sort" | "split" | "sum" | "tac" | "tail" | "tee" | "tr" | "unexpand" | "uniq" | "wc") {
        "text"
    } else if matches!(command, "arch" | "date" | "env" | "expr" | "factor" | "false" | "hostid" | "hostname" | "nproc" | "numfmt" | "printf" | "seq" | "shuf" | "sleep" | "sync" | "time" | "true" | "tty" | "uname" | "uptime" | "yes") {
        "system"
    } else if matches!(command, "groups" | "id" | "logname" | "passwd" | "pinky" | "printenv" | "su" | "sudo" | "useradd" | "users" | "who" | "whoami") {
        "users"
    } else {
        "other"
    }
}

fn print_coreutils_group(group: &str) {
    let title = match group {
        "files" => "File and directory commands",
        "text" => "Text processing and checksums",
        "system" => "System and numeric commands",
        "users" => "User and environment commands",
        _ => "Other coreutils commands",
    };
    kprintln!("{}:", title);
    let mut column = 0usize;
    for &command in crate::coreutils::COMMAND_NAMES {
        if coreutils_group(command) != group {
            continue;
        }
        kprint!("  {:<12}", command);
        column += 1;
        if column == 6 {
            kprintln!("");
            column = 0;
        }
    }
    if column != 0 {
        kprintln!("");
    }
}

fn print_one_command(command: &str) {
    match command {
        "grep" => {
            kprintln!("grep [OPTIONS] PATTERN [FILE...]");
            kprintln!("  Search input or RSFS files. Common options: -i ignore case,");
            kprintln!("  -n show line numbers, -v invert matches, -c count matches.");
            kprintln!("  Example: cat notes.txt | grep -in todo");
            return;
        }
        "ls" => {
            kprintln!("ls [-aAlhR] [PATH...]");
            kprintln!("  List RSFS entries. -a includes hidden names, -l shows details.");
            return;
        }
        "cat" => {
            kprintln!("cat [FILE...]");
            kprintln!("  Print RSFS files; with no file, print piped or redirected input.");
            return;
        }
        "cp" => {
            kprintln!("cp [-r] SOURCE... DEST");
            kprintln!("  Copy files or directories within RSFS.");
            return;
        }
        "mv" => {
            kprintln!("mv SOURCE... DEST");
            kprintln!("  Move or rename RSFS files and directories.");
            return;
        }
        "rm" => {
            kprintln!("rm [-r] [-f] FILE...");
            kprintln!("  Remove RSFS files; -r removes directories recursively.");
            return;
        }
        "mkdir" => {
            kprintln!("mkdir [-p] DIRECTORY...");
            kprintln!("  Create RSFS directories; -p also creates missing parents.");
            return;
        }
        "chmod" => {
            kprintln!("chmod MODE FILE...");
            kprintln!("  Set stored RSFS permission bits (octal modes such as 755 or 644).");
            return;
        }
        "chown" | "chgrp" => {
            kprintln!("{} OWNER FILE...", command);
            kprintln!("  Set RSFS owner metadata; only root may change ownership.");
            return;
        }
        "useradd" => {
            kprintln!("useradd [-m] [-u UID] [-g GID] USER");
            kprintln!("  Add a local account; -m creates its home directory.");
            return;
        }
        "passwd" => {
            kprintln!("passwd [USER]");
            kprintln!("  Change your password; root may change any account password.");
            return;
        }
        "su" => {
            kprintln!("su [USER]");
            kprintln!("  Switch accounts; use 'sudo su root' to enter the root session.");
            return;
        }
        "sudo" => {
            kprintln!("sudo COMMAND [ARGS...]");
            kprintln!("  Authenticate with the root password and run one command as root.");
            kprintln!("  Cache authentication for this account for 15 minutes.");
            kprintln!("  'sudo su root' enters a persistent root shell session.");
            return;
        }
        "id" => {
            kprintln!("id [USER]");
            kprintln!("  Show the current account IDs, or look up a local account.");
            return;
        }
        "wc" => {
            kprintln!("wc [-l] [-w] [-c] [FILE...]");
            kprintln!("  Count lines, words, and bytes from files or piped input.");
            return;
        }
        _ => {}
    }
    if crate::coreutils::COMMAND_NAMES.contains(&command) {
        kprintln!("{}: built-in coreutils command", command);
        kprintln!("  Runs inside the RustOS kernel against RSFS and shell input/output.");
        kprintln!("  GNU-style options are supported where implemented; process, device,");
        kprintln!("  and host operating-system features are unavailable in this kernel.");
        kprintln!("  Try '{} --help' for command-specific usage when supported.", command);
        return;
    }
    match command {
        "help" => kprintln!("help [all|shell|files|text|system|users|COMMAND]  show command help"),
        "terminal" => {
            kprintln!("Terminal text selection and clipboard:");
            kprintln!("  Drag the mouse over terminal text to select characters.");
            kprintln!("  Ctrl+Shift+C copies the selection to RustOS's internal clipboard.");
            kprintln!("  Ctrl+Shift+V inserts clipboard text into the shell input.");
        }
        "clear" => kprintln!("clear  clear the terminal screen"),
        "echo" => kprintln!("echo TEXT...  print text to the terminal or pipeline"),
        "info" => kprintln!("info  show RustOS, display, CPU, and memory information"),
        "cpu" => kprintln!("cpu  show CPUID vendor, brand, and supported features"),
        "mem" => kprintln!("mem  summarize the UEFI memory map"),
        "memmap" => kprintln!("memmap  list UEFI memory map entries"),
        "disk" => kprintln!("disk  show detected block devices, backend/bus, capacity, and RSFS selection"),
        "storage" => {
            kprintln!("storage [list | rescan | select N]  inspect or choose a block device");
            kprintln!("  list    show detected devices and why any were skipped (default)");
            kprintln!("  rescan  re-enumerate storage (after removable media changes) and remount");
            kprintln!("  select N  explicitly choose device N, then mount its existing RSFS partition");
        }
        "history" => kprintln!("history  show recent shell commands; Up/Down recalls them"),
        "ticks" => kprintln!("ticks  show timer ticks since boot"),
        "uptime" => kprintln!("uptime  show time elapsed since boot"),
        "sleep" => kprintln!("sleep SECONDS  wait using the system timer (0..60)"),
        "cd" => kprintln!("cd PATH  change directory; supports ., .., and absolute paths"),
        "date" | "time" => kprintln!("date [set YYYY-MM-DD HH:MM:SS]  show or set the RTC clock"),
        "settime" => kprintln!("settime YYYY-MM-DD HH:MM:SS  set the displayed system clock"),
        "res" | "resolution" => kprintln!("res [auto | WIDTHxHEIGHT]  show or change display resolution"),
        "scale" => kprintln!("scale [auto | 50..400 | 0.5..4.0]  show or set UI scale (saved in /config/<user>/scale)"),
        "alias" => {
            kprintln!("alias [NAME[=VALUE]]  list, show, or define a shell alias");
            kprintln!("  Example: alias ll='ls -l'   then run: ll /home");
            kprintln!("  Aliases expand the first word of each command and are saved in");
            kprintln!("  /config/<user>/aliases; arguments after the alias name are kept.");
        }
        "unalias" => kprintln!("unalias NAME... | -a  remove one or more aliases, or clear all aliases"),
        "save" => kprintln!("save FILE TEXT...  create a file; asks before replacing an existing file"),
        "append" => kprintln!("append FILE TEXT...  append text to an RSFS file"),
        "format" | "mkfs" => kprintln!("{}  initialize/erase the selected RSFS partition (root only)", command),
        "reboot" | "shutdown" | "halt" => kprintln!("{}  control or stop the machine", command),
        "crash" => kprintln!("crash  trigger a kernel panic (debug demonstration)"),
        "pipes" | "redirect" => help_command(command),
        _ => kprintln!("help: no command named '{}'", command),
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

/// Parse `YYYY-MM-DD HH:MM:SS` or `HH:MM:SS` (keeping the current date).
fn parse_time_spec(spec: &str) -> Option<crate::rtc::DateTime> {
    let mut it = spec.split_whitespace();
    let first = it.next()?;
    let second = it.next();
    if it.next().is_some() {
        return None;
    }
    if let Some(ts) = second {
        let (year, month, day) = parse_ymd(first)?;
        let (hour, minute, second) = parse_hms(ts)?;
        let t = crate::rtc::DateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        };
        if crate::rtc::valid(&t) {
            Some(t)
        } else {
            None
        }
    } else {
        let (hour, minute, second) = parse_hms(first)?;
        let now = crate::rtc::now()?;
        Some(crate::rtc::DateTime {
            year: now.year,
            month: now.month,
            day: now.day,
            hour,
            minute,
            second,
        })
    }
}

fn set_clock_command(spec: &str) {
    let spec = spec.trim();
    if spec.is_empty() {
        kprintln!("usage: settime YYYY-MM-DD HH:MM:SS | HH:MM:SS");
        return;
    }
    let Some(t) = parse_time_spec(spec) else {
        kprintln!("time: invalid date/time '{}'", spec);
        kprintln!("usage: settime YYYY-MM-DD HH:MM:SS | HH:MM:SS");
        return;
    };
    if crate::rtc::set(t) {
        kprintln!(
            "clock set: {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            t.year,
            t.month,
            t.day,
            t.hour,
            t.minute,
            t.second
        );
    } else {
        kprintln!("time: failed to set the RTC clock");
    }
}

fn split_pipeline(line: &str) -> alloc::vec::Vec<&str> {
    let mut stages = alloc::vec::Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut quote = 0u8;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote != b'\'' && b == b'\\' {
            escaped = true;
        } else if quote == 0 && (b == b'\'' || b == b'"') {
            quote = b;
        } else if quote != 0 && b == quote {
            quote = 0;
        } else if quote == 0 && b == b'|' {
            stages.push(line[start..i].trim());
            start = i + 1;
        }
    }
    stages.push(line[start..].trim());
    stages
}

fn split_commands(line: &str) -> alloc::vec::Vec<&str> {
    let mut commands = alloc::vec::Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut quote = 0u8;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote != b'\'' && b == b'\\' {
            escaped = true;
        } else if quote == 0 && (b == b'\'' || b == b'"') {
            quote = b;
        } else if quote != 0 && b == quote {
            quote = 0;
        } else if quote == 0 && b == b';' {
            commands.push(line[start..i].trim());
            start = i + 1;
        }
    }
    commands.push(line[start..].trim());
    commands
}

struct Redirect {
    input: Option<String>,
    output: Option<String>,
    append: bool,
}

/// Read one (possibly quoted) redirection filename starting at byte `start`.
fn read_redirect_word(s: &str, start: usize) -> Option<(String, usize)> {
    let b = s.as_bytes();
    let mut i = start;
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') { i += 1; }
    if i >= b.len() { return None; }
    let mut out = String::new();
    let mut any = false;
    let mut quote = 0u8;
    while i < b.len() {
        let c = b[i];
        if quote == b'\'' {
            if c == b'\'' { quote = 0; i += 1; }
            else { out.push(c as char); i += 1; }
        } else if quote == b'"' {
            if c == b'"' { quote = 0; i += 1; }
            else if c == b'\\' && i + 1 < b.len() { out.push(b[i + 1] as char); i += 2; }
            else { out.push(c as char); i += 1; }
        } else if c == b'\'' || c == b'"' {
            quote = c; any = true; i += 1;
        } else if c == b'\\' && i + 1 < b.len() {
            out.push(b[i + 1] as char); i += 2; any = true;
        } else if c == b' ' || c == b'\t' || c == b'<' || c == b'>' || c == b'|' {
            break;
        } else {
            out.push(c as char); i += 1; any = true;
        }
    }
    if any { Some((out, i)) } else { None }
}

/// Strip `<`, `>` and `>>` redirections from a pipeline stage.
fn parse_redirects(line: &str) -> Option<(String, Redirect)> {
    let b = line.as_bytes();
    let mut red = Redirect { input: None, output: None, append: false };
    let mut out = String::new();
    let mut seg_start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        if c == b'\'' || c == b'"' {
            let q = c;
            i += 1;
            while i < b.len() {
                let d = b[i];
                i += 1;
                if q == b'"' && d == b'\\' && i < b.len() { i += 1; continue; }
                if d == q { break; }
            }
            continue;
        }
        if c == b'\\' {
            i = (i + 2).min(b.len());
            continue;
        }
        if c == b'<' || c == b'>' {
            out.push_str(&line[seg_start..i]);
            let op = c;
            i += 1;
            let mut append = false;
            if op == b'>' && i < b.len() && b[i] == b'>' {
                append = true;
                i += 1;
            }
            let Some((word, next)) = read_redirect_word(line, i) else {
                kprintln!("shell: syntax error: missing redirection target");
                return None;
            };
            if op == b'<' {
                red.input = Some(word);
            } else {
                red.output = Some(word);
                red.append = append;
            }
            seg_start = next;
            i = next;
            continue;
        }
        i += 1;
    }
    out.push_str(&line[seg_start..]);
    Some((out, red))
}

fn execute_stage(stage: &str, history: &History, pipe_in: Option<alloc::vec::Vec<u8>>, intermediate: bool) -> Option<alloc::vec::Vec<u8>> {
    let Some((cmdline, red)) = parse_redirects(stage) else {
        crate::coreutils::set_pipe_input(None);
        return if intermediate { Some(alloc::vec::Vec::new()) } else { None };
    };
    let input = if let Some(path) = red.input {
        match crate::rsfs::read_vec(&path) {
            Ok(v) => Some(v),
            Err(e) => {
                kprintln!("shell: {}: {}", path, e.message());
                crate::coreutils::set_pipe_input(None);
                return if intermediate { Some(alloc::vec::Vec::new()) } else { None };
            }
        }
    } else {
        pipe_in
    };
    crate::coreutils::set_pipe_input(input);
    let capture = intermediate || red.output.is_some();
    if capture {
        crate::begin_console_capture();
        execute_single(cmdline.trim(), history);
        let captured = crate::end_console_capture();
        crate::coreutils::set_pipe_input(None);
        if let Some(path) = red.output {
            let ok = if red.append {
                let mut data = crate::rsfs::read_vec(&path).unwrap_or_default();
                data.extend_from_slice(&captured);
                crate::rsfs::write_file(&path, &data)
            } else {
                crate::rsfs::write_file(&path, &captured)
            };
            if let Err(e) = ok {
                kprintln!("shell: {}: {}", path, e.message());
            }
            if intermediate { return Some(alloc::vec::Vec::new()); }
            return None;
        }
        return Some(captured);
    }
    execute_single(cmdline.trim(), history);
    crate::coreutils::set_pipe_input(None);
    None
}

/// Authenticate against the root account and run one shell command with UID 0.
/// Only `sudo su root` (or `sudo su`) keeps the root account active afterward.
pub(crate) fn run_sudo(command: &str) {
    let command = command.trim();
    if command.is_empty() || command == "--help" {
        kprintln!("Usage: sudo COMMAND [ARGS...]");
        kprintln!("  Authenticate with the root password and run one command as root.");
        kprintln!("  Successful authentication is cached for this account for 15 minutes.");
        kprintln!("  Use 'sudo su root' for a persistent root shell session.");
        return;
    }
    let original = crate::users::account_by_uid(crate::users::current_uid());
    let caller_uid = crate::users::current_uid();
    if caller_uid != 0 && !sudo_auth_is_valid(caller_uid) {
        let Some(password) = read_secret("[sudo] root password: ") else {
            kprintln!("sudo: authentication cancelled");
            return;
        };
        if !crate::users::authenticate("root", &password) {
            kprintln!("sudo: authentication failure");
            return;
        }
        SUDO_AUTH_UID.store(caller_uid, Ordering::Relaxed);
        SUDO_AUTH_TICK.store(crate::interrupts::TICKS.load(Ordering::Relaxed), Ordering::Relaxed);
        SUDO_AUTH_VALID.store(true, Ordering::Release);
    }
    let Some(root) = crate::users::account_by_uid(0) else {
        kprintln!("sudo: root account is unavailable");
        return;
    };
    let mut words = command.split_whitespace();
    let name = words.next().unwrap_or("");
    let keep_root = name == "su"
        && words.next().map(|s| s == "root").unwrap_or(true)
        && words.next().is_none();
    crate::users::set_current(&root);
    execute_single(command, &History::new());
    if !keep_root {
        if let Some(account) = original.as_ref() {
            crate::users::set_current(account);
        }
    }
}

fn sudo_auth_is_valid(uid: u32) -> bool {
    if !SUDO_AUTH_VALID.load(Ordering::Acquire)
        || SUDO_AUTH_UID.load(Ordering::Relaxed) != uid
    {
        return false;
    }
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    let authenticated_at = SUDO_AUTH_TICK.load(Ordering::Relaxed);
    if now.saturating_sub(authenticated_at) < SUDO_AUTH_WINDOW_TICKS {
        true
    } else {
        SUDO_AUTH_VALID.store(false, Ordering::Release);
        false
    }
}

fn execute(line: &str, history: &History) {
    let expanded = expand_aliases(line.trim());
    for command in split_commands(expanded.trim()) {
        if command.is_empty() {
            continue;
        }
        execute_pipeline(command, history);
        if pending_save() {
            break;
        }
    }
}

fn execute_pipeline(line: &str, history: &History) {
    let stages = split_pipeline(line.trim());
    if stages.len() <= 1 {
        execute_stage(line.trim(), history, None, false);
        return;
    }
    if stages.iter().any(|s| s.is_empty()) {
        kprintln!("shell: empty command in pipeline");
        return;
    }

    let mut input: Option<alloc::vec::Vec<u8>> = None;
    for (i, stage) in stages.iter().enumerate() {
        let intermediate = i + 1 < stages.len();
        input = execute_stage(stage, history, input.take(), intermediate);
    }
    crate::coreutils::set_pipe_input(None);
}

fn execute_single(line: &str, history: &History) {
    let line = line.trim();

    // Answer a pending overwrite confirmation before parsing a command.
    let pending = PENDING_SAVE.lock().take();
    if let Some(p) = pending {
        let name = core::str::from_utf8(&p.name[..p.name_len]).unwrap_or("?");
        let data = &p.data[..p.data_len];
        if line.eq_ignore_ascii_case("y") || line.eq_ignore_ascii_case("yes") {
            match crate::rsfs::write_file(name, data) {
                Ok(()) => kprintln!("saved {} ({} bytes)", name, data.len()),
                Err(e) => kprintln!("save: {}: {}", name, e.message()),
            }
        } else {
            kprintln!("save: cancelled ({} unchanged)", name);
        }
        return;
    }

    if line.is_empty() {
        return;
    }

    let (cmd, rest) = match line.find(char::is_whitespace) {
        Some(i) => (&line[..i], line[i..].trim()),
        None => (line, ""),
    };

    // Route coreutils names before the legacy built-ins so commands already
    // present in coreutils use their GNU-style implementation and options.
    if crate::coreutils::dispatch(cmd, rest) {
        return;
    }

    match cmd {
        "alias" => {
            let arg = rest.trim();
            if arg.is_empty() {
                let list = alias_list();
                if list.is_empty() {
                    kprintln!("(no aliases)");
                } else {
                    for entry in list {
                        kprintln!("alias {}='{}'", entry.name, entry.value);
                    }
                }
            } else if let Some(eq) = arg.find('=') {
                let name = arg[..eq].trim();
                let value = clean_alias_value(&arg[eq + 1..]);
                match alias_set(name, value) {
                    Ok(()) => kprintln!("alias {}='{}'", name, value),
                    Err(e) => kprintln!("alias: {}: {}", name, e),
                }
            } else if let Some(split) = arg.find(char::is_whitespace) {
                let name = arg[..split].trim();
                let value = clean_alias_value(&arg[split..]);
                match alias_set(name, value) {
                    Ok(()) => kprintln!("alias {}='{}'", name, value),
                    Err(e) => kprintln!("alias: {}: {}", name, e),
                }
            } else {
                match alias_list().into_iter().find(|entry| entry.name == arg) {
                    Some(entry) => kprintln!("alias {}='{}'", entry.name, entry.value),
                    None => kprintln!("alias: {}: not found", arg),
                }
            }
        }
        "unalias" => {
            let arg = rest.trim();
            if arg.is_empty() {
                kprintln!("usage: unalias NAME... | -a");
            } else if arg == "-a" {
                match alias_clear() {
                    Ok(()) => kprintln!("unalias: removed all aliases"),
                    Err(e) => kprintln!("unalias: {}", e),
                }
            } else {
                for name in arg.split_whitespace() {
                    match alias_remove(name) {
                        Ok(()) => kprintln!("removed alias {}", name),
                        Err(e) if e == "not found" => kprintln!("unalias: {}: not found", name),
                        Err(e) => kprintln!("unalias: {}: {}", name, e),
                    }
                }
            }
        }
        "help" => {
            help_command(rest);
        }
        "clear" => crate::fb::clear(),
        "echo" => kprintln!("{}", rest),
        "info" => {
            kprintln!("RustOS v0.3  (x86_64, UEFI -> kernel)");
            kprintln!("language    : Rust (nightly, no_std) + inline asm I/O");
            if let Some(i) = crate::fb::info() {
                kprintln!(
                    "framebuffer : {}x{} stride {} {} ({}x{} chars)",
                    i.width, i.height, i.stride, i.format, i.cols, i.rows
                );
            }
            kprintln!(
                "display     : {} runtime modes ({})",
                crate::display::backend_name(),
                if crate::block::boot_services_alive() {
                    "UEFI Boot Services retained"
                } else {
                    "UEFI Boot Services exited"
                }
            );
            let c = crate::cpu::probe();
            kprintln!("cpu         : {} {}", c.vendor_str(), c.brand_str());
            kprintln!("timer       : PIT {} Hz, {} ticks", TIMER_HZ, ticks());
            kprintln!("interrupts  : {}", if x86_64::instructions::interrupts::are_enabled() { "enabled" } else { "disabled" });
            kprintln!("kb irqs     : {}", crate::interrupts::KB_IRQS.load(Ordering::Relaxed));
            kprintln!(
                "mouse       : {} irqs, {} packets, buttons {:#05b}",
                crate::mouse::MOUSE_IRQS.load(Ordering::Relaxed),
                crate::mouse::MOUSE_PACKETS.load(Ordering::Relaxed),
                crate::mouse::BUTTONS.load(Ordering::Relaxed)
            );
            if crate::vmmouse::enabled() {
                kprintln!(
                    "mouse mode  : vmmouse absolute ({} packets), IRQ12 + backdoor 0x5658",
                    crate::vmmouse::VMMOUSE_PACKETS.load(Ordering::Relaxed)
                );
            } else {
                kprintln!("mouse mode  : PS/2 relative 3-byte packets (IRQ12)");
            }
            if crate::input::active() {
                kprintln!(
                    "usb input   : {} keyboard(s), {} mouse(s) via UEFI UsbIo sync polling",
                    crate::input::keyboard_count(),
                    crate::input::mouse_count()
                );
                kprintln!(
                    "usb kbd     : {} reports, {} key event(s)",
                    crate::input::USB_KB_REPORTS.load(Ordering::Relaxed),
                    crate::input::USB_KB_KEYS.load(Ordering::Relaxed)
                );
                kprintln!(
                    "usb mouse   : {} reports, {} move report(s)",
                    crate::input::USB_MOUSE_REPORTS.load(Ordering::Relaxed),
                    crate::input::USB_MOUSE_MOVES.load(Ordering::Relaxed)
                );
            } else {
                kprintln!("usb input   : inactive (PS/2 or serial only)");
            }
            if let Some((cx, cy)) = crate::fb::cursor_pos() {
                kprintln!("cursor      : ({}, {})", cx, cy);
            }
            kprintln!("heap        : {} KiB", crate::allocator::HEAP_SIZE / 1024);
        }
        "mem" => {
            let usable = USABLE_RAM.load(Ordering::Relaxed);
            let top = TOTAL_RAM.load(Ordering::Relaxed);
            kprintln!("memory map entries : {}", MAP_ENTRIES.load(Ordering::Relaxed));
            kprintln!("conventional RAM   : {} MiB ({} bytes)", usable / (1024 * 1024), usable);
            kprintln!("total RAM regions  : {} MiB", top / (1024 * 1024));
            kprintln!("kernel heap        : {} KiB", crate::allocator::HEAP_SIZE / 1024);
        }
        "memmap" => {
            let total = MAP_ENTRIES.load(Ordering::Relaxed);
            kprintln!("UEFI memory map ({} entries captured at ExitBootServices):", total);
            kprintln!("  #  base                pages       size                type");
            let mut shown = 0u64;
            crate::memmap_for_each(|i, e| {
                shown += 1;
                let size = e.pages.saturating_mul(4096);
                kprintln!(
                    " {:2}  {:#018x}  {:10}  {:#018x}  {} ({})",
                    i,
                    e.base,
                    e.pages,
                    size,
                    e.ty,
                    crate::mem_type_name(e.ty)
                );
            });
            if total > shown {
                kprintln!("  ... ({} more entries truncated)", total - shown);
            }
        }
        "cpu" => {
            let c = crate::cpu::probe();
            kprintln!("vendor      : {}", c.vendor_str());
            let brand = c.brand_str();
            kprintln!("brand       : {}", if brand.is_empty() { "(not reported)" } else { brand });
            kprintln!("family/model/stepping : {} / {} / {}", c.family, c.model, c.stepping);
            kprintln!("cpuid leaves : base {:#x}, ext {:#x}", c.max_leaf, c.max_ext_leaf);
            kprintln!("features    : long-mode={} sse={} sse2={} sse3={}",
                on_off(c.long_mode), on_off(c.sse), on_off(c.sse2), on_off(c.sse3));
            kprintln!("              ssse3={} sse4.1={} sse4.2={} avx={}",
                on_off(c.ssse3), on_off(c.sse41), on_off(c.sse42), on_off(c.avx));
            if c.hypervisor {
                kprintln!("hypervisor  : {} (signature {:#010x})", c.hv_vendor_str(), c.hv_signature);
            } else {
                kprintln!("hypervisor  : none (bare metal)");
            }
        }
        "disk" => crate::block::print_report(),
        "storage" => cmd_storage(rest),
        "date" | "time" => {
            let arg = rest.trim();
            if arg.is_empty() {
                match crate::rtc::now() {
                    Some(t) => kprintln!(
                        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC (CMOS RTC)",
                        t.year, t.month, t.day, t.hour, t.minute, t.second
                    ),
                    None => kprintln!("date: RTC read failed"),
                }
            } else if arg == "set" || arg.starts_with("set ") {
                set_clock_command(arg[3..].trim());
            } else {
                kprintln!("usage: date [set YYYY-MM-DD HH:MM:SS]");
            }
        }
        "settime" => set_clock_command(rest),
        "res" | "resolution" => {
            if rest.is_empty() {
                let (w, h) = crate::fb::screen_size();
                let saved = crate::config::load_res();
                kprintln!(
                    "current resolution: {}x{} ({}, {})",
                    w,
                    h,
                    crate::display::backend_name(),
                    if saved.is_some() { "manual" } else { "auto" }
                );
                if let Some((aw, ah, src)) = crate::display::auto_mode() {
                    kprintln!("preferred mode: {}x{} ({})", aw, ah, src);
                }
                let diag = crate::display::diagnostics();
                if let Some(gpu) = diag.gpu {
                    kprintln!(
                        "gpu: {} {:04x}:{:04x} (PCI {:02x}:{:02x}.{}, {} GOP handle{})",
                        gpu.vendor_name(),
                        gpu.vendor_id,
                        gpu.device_id,
                        gpu.bus,
                        gpu.dev,
                        gpu.func,
                        diag.gop_handles,
                        if diag.gop_handles == 1 { "" } else { "s" }
                    );
                }
                if let Some(edid) = diag.edid {
                    let name = edid.name_str().unwrap_or("unknown");
                    if let Some(mfg) = edid.manufacturer_str() {
                        kprintln!("monitor: {} ({} {:#06x})", name, mfg, edid.product_code);
                    } else {
                        kprintln!("monitor: {}", name);
                    }
                } else {
                    kprintln!("monitor: EDID unavailable (using firmware GOP)");
                }
                kprintln!("available modes:");
                let modes = crate::display::available_modes();
                if modes.is_empty() {
                    kprintln!("  (none reported)");
                } else {
                    use core::fmt::Write as _;
                    let mut line = alloc::string::String::new();
                    for (i, &(mw, mh)) in modes.iter().enumerate() {
                        let _ = write!(line, "{:>5}x{:<5}", mw, mh);
                        if (i + 1) % 4 == 0 || i + 1 == modes.len() {
                            kprintln!("  {}", line);
                            line.clear();
                        } else {
                            line.push_str("  ");
                        }
                    }
                }
                kprintln!("{}", crate::display::custom_mode_hint());
                kprintln!("use 'res auto' to follow the monitor/driver preferred mode");
            } else if rest.eq_ignore_ascii_case("auto") || rest.eq_ignore_ascii_case("reset") {
                crate::config::clear_res();
                if let Some((aw, ah, src)) = crate::display::auto_mode() {
                    let (cw, ch) = crate::fb::screen_size();
                    if (cw as u32, ch as u32) == (aw, ah) {
                        kprintln!("res: auto mode active ({}x{}, {})", aw, ah, src);
                    } else {
                        crate::display::request_auto();
                        kprintln!("res: switching to auto {}x{} ({})...", aw, ah, src);
                    }
                } else {
                    kprintln!("res: auto mode saved (no preferred mode recorded)");
                }
            } else if let Some((w, h)) = crate::display::parse_mode(rest) {
                match crate::display::check_mode(w, h) {
                    Ok(()) => {
                        let (cw, ch) = crate::fb::screen_size();
                        if (cw as u32, ch as u32) == (w, h) {
                            kprintln!("res: already {}x{}", w, h);
                        } else {
                            crate::display::request(w, h);
                            kprintln!("res: switching to {}x{}...", w, h);
                        }
                    }
                    Err(e) => kprintln!("res: {}x{}: {}", w, h, e),
                }
            } else {
                kprintln!("usage: res [auto | WxH]  e.g. res auto, res 1920x1080, res 1360x768");
            }
        }
        "scale" => {
            if rest.is_empty() {
                let (w, h) = crate::fb::screen_size();
                let s = crate::fb::ui_scale_milli(w, h);
                let (fs, cs) = crate::fb::current_scales();
                let mode = if crate::fb::scale_override().is_some() { "manual" } else { "auto" };
                kprintln!(
                    "current scale: {}% ({}, {}x{}, font {}x, cursor {}x)",
                    s / 10,
                    mode,
                    w,
                    h,
                    fs,
                    cs
                );
                kprintln!("usage: scale [auto | 50..400 | 0.5..4.0]  (e.g. scale 150, scale 1.5, scale 200%, scale auto)");
            } else {
                match crate::config::parse_scale(rest) {
                    Ok(desired) => {
                        crate::fb::set_scale_override(desired);
                        crate::config::save_scale(desired);
                        crate::fb::request_relayout();
                        match desired {
                            None => kprintln!("scale: switching to auto..."),
                            Some(m) => kprintln!("scale: switching to {}%...", m / 10),
                        }
                    }
                    Err(e) => {
                        kprintln!("scale: {}", e);
                        kprintln!("usage: scale [auto | 50..400 | 0.5..4.0]");
                    }
                }
            }
        }
        "ls" => {
            let mut print_entry = |e: &crate::rsfs::FileInfo| {
                if e.is_dir {
                    kprintln!(
                        "{:>8}  {:04}-{:02}-{:02} {:02}:{:02}  {}/",
                        "<DIR>", e.year, e.month, e.day, e.hour, e.minute, e.name_str()
                    );
                } else {
                    kprintln!(
                        "{:8}  {:04}-{:02}-{:02} {:02}:{:02}  {}",
                        e.size, e.year, e.month, e.day, e.hour, e.minute, e.name_str()
                    );
                }
            };
            let res = if rest.is_empty() {
                crate::rsfs::list(&mut print_entry)
            } else {
                crate::rsfs::list_path(rest, &mut print_entry)
            };
            match res {
                Ok(0) => kprintln!("(empty folder)"),
                Ok(_) => {}
                Err(e) => kprintln!("ls: {}: {}", rest, e.message()),
            }
        }
        "cd" => {
            let target = if rest.is_empty() { "/" } else { rest };
            match crate::rsfs::cd(target) {
                Ok(()) => match crate::rsfs::cwd_path() {
                    Ok(p) => kprintln!("{}", p),
                    Err(_) => {}
                },
                Err(e) => kprintln!("cd: {}: {}", target, e.message()),
            }
        }
        "pwd" => match crate::rsfs::cwd_path() {
            Ok(p) => kprintln!("{}", p),
            Err(e) => kprintln!("pwd: {}", e.message()),
        },
        "mkdir" => {
            if rest.is_empty() {
                kprintln!("usage: mkdir [-p] PATH");
                return;
            }
            let (parents, path) = if let Some(p) = rest.strip_prefix("-p ") {
                (true, p.trim())
            } else {
                (false, rest)
            };
            if path.is_empty() {
                kprintln!("usage: mkdir [-p] PATH");
                return;
            }
            let res = if parents {
                crate::rsfs::mkdir_all(path).map(|_| ())
            } else {
                crate::rsfs::mkdir(path).map(|_| ())
            };
            match res {
                Ok(()) => kprintln!("created folder {}", path),
                Err(e) => kprintln!("mkdir: {}: {}", path, e.message()),
            }
        }
        "rmdir" => {
            if rest.is_empty() {
                kprintln!("usage: rmdir PATH");
                return;
            }
            match crate::rsfs::rmdir(rest) {
                Ok(()) => kprintln!("removed folder {}", rest),
                Err(e) => kprintln!("rmdir: {}: {}", rest, e.message()),
            }
        }
        "cat" => {
            if rest.is_empty() {
                kprintln!("usage: cat NAME");
                return;
            }
            let mut last = b'\n';
            match crate::rsfs::read_with(rest, |chunk| {
                if let Some(&b) = chunk.last() {
                    last = b;
                }
                match core::str::from_utf8(chunk) {
                    Ok(s) => kprint!("{}", s),
                    Err(_) => {
                        for &b in chunk {
                            if (0x20..0x7F).contains(&b) || b == b'\n' || b == b'\r' || b == b'\t' {
                                kprint!("{}", b as char);
                            } else {
                                kprint!("?");
                            }
                        }
                    }
                }
            }) {
                Ok(size) => {
                    if size > 0 && last != b'\n' {
                        kprintln!();
                    }
                }
                Err(e) => kprintln!("cat: {}: {}", rest, e.message()),
            }
        }
        "save" => {
            if rest.is_empty() {
                kprintln!("usage: save PATH [TEXT...]");
                return;
            }
            let (name, content) = match rest.find(char::is_whitespace) {
                Some(i) => (&rest[..i], &rest[i + 1..]),
                None => (rest, ""),
            };
            match crate::rsfs::stat(name) {
                Ok((info, _)) => {
                    if info.is_dir {
                        kprintln!("save: {}: is a directory", name);
                        return;
                    }
                    let nb = name.as_bytes();
                    let cb = content.as_bytes();
                    if nb.len() > 127 || cb.len() >= LINE_MAX {
                        kprintln!("save: {}: path or content too long", name);
                        return;
                    }
                    let mut p = PendingSave {
                        name: [0; 128],
                        name_len: nb.len(),
                        data: [0; LINE_MAX],
                        data_len: cb.len(),
                    };
                    p.name[..nb.len()].copy_from_slice(nb);
                    p.data[..cb.len()].copy_from_slice(cb);
                    *PENDING_SAVE.lock() = Some(p);
                    kprint!("save: {} already exists. Overwrite? [y/N] ", name);
                }
                Err(crate::rsfs::FsError::NotFound) => {
                    match crate::rsfs::write_file(name, content.as_bytes()) {
                        Ok(()) => kprintln!("saved {} ({} bytes)", name, content.len()),
                        Err(e) => kprintln!("save: {}: {}", name, e.message()),
                    }
                }
                Err(e) => kprintln!("save: {}: {}", name, e.message()),
            }
        }
        "append" => {
            if rest.is_empty() {
                kprintln!("usage: append NAME TEXT...");
                return;
            }
            let (name, content) = match rest.find(char::is_whitespace) {
                Some(i) => (&rest[..i], &rest[i + 1..]),
                None => (rest, ""),
            };
            let mut data = match crate::rsfs::read_vec(name) {
                Ok(v) => v,
                Err(crate::rsfs::FsError::NotFound) => alloc::vec::Vec::new(),
                Err(e) => {
                    kprintln!("append: {}: {}", name, e.message());
                    return;
                }
            };
            data.extend_from_slice(content.as_bytes());
            match crate::rsfs::write_file(name, &data) {
                Ok(()) => kprintln!("appended {} ({} bytes total)", name, data.len()),
                Err(e) => kprintln!("append: {}: {}", name, e.message()),
            }
        }
        "rm" => {
            if rest.is_empty() {
                kprintln!("usage: rm NAME");
                return;
            }
            match crate::rsfs::delete(rest) {
                Ok(()) => kprintln!("removed {}", rest),
                Err(e) => kprintln!("rm: {}: {}", rest, e.message()),
            }
        }
        "touch" => {
            if rest.is_empty() {
                kprintln!("usage: touch NAME");
                return;
            }
            if rest.contains(char::is_whitespace) {
                kprintln!("usage: touch NAME");
                return;
            }
            match crate::rsfs::stat(rest) {
                Ok(_) => kprintln!("touched {} (already exists)", rest),
                Err(crate::rsfs::FsError::NotFound) => match crate::rsfs::write_file(rest, b"") {
                    Ok(()) => kprintln!("created {} (0 bytes)", rest),
                    Err(e) => kprintln!("touch: {}: {}", rest, e.message()),
                },
                Err(e) => kprintln!("touch: {}: {}", rest, e.message()),
            }
        }
        "cp" => {
            let mut args = rest.split_whitespace();
            let (src, dst) = match (args.next(), args.next(), args.next()) {
                (Some(s), Some(d), None) => (s, d),
                _ => {
                    kprintln!("usage: cp SRC DST");
                    return;
                }
            };
            let src_info = crate::rsfs::stat(src);
            match crate::rsfs::copy_file(src, dst) {
                Ok(()) => match src_info {
                    Ok((i, b)) => kprintln!(
                        "copied {} -> {} ({} bytes, {} blocks)",
                        src, dst, i.size, b
                    ),
                    Err(_) => kprintln!("copied {} -> {}", src, dst),
                },
                Err(e) => kprintln!("cp: {} -> {}: {}", src, dst, e.message()),
            }
        }
        "mv" => {
            let mut args = rest.split_whitespace();
            let (src, dst) = match (args.next(), args.next(), args.next()) {
                (Some(s), Some(d), None) => (s, d),
                _ => {
                    kprintln!("usage: mv SRC DST");
                    return;
                }
            };
            match crate::rsfs::rename(src, dst) {
                Ok(()) => kprintln!("moved {} -> {}", src, dst),
                Err(e) => kprintln!("mv: {} -> {}: {}", src, dst, e.message()),
            }
        }
        "stat" => {
            if rest.is_empty() {
                kprintln!("usage: stat NAME");
                return;
            }
            match crate::rsfs::stat(rest) {
                Ok((i, blocks)) => {
                    kprintln!("name    : {}", i.name_str());
                    kprintln!("type    : {}", if i.is_dir { "directory" } else { "file" });
                    kprintln!(
                        "size    : {} bytes ({} block{})",
                        i.size,
                        blocks,
                        if blocks == 1 { "" } else { "s" }
                    );
                    kprintln!("first   : block {}", i.first_block);
                    kprintln!(
                        "time    : {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                        i.year, i.month, i.day, i.hour, i.minute, i.second
                    );
                }
                Err(e) => kprintln!("stat: {}: {}", rest, e.message()),
            }
        }
        "fsck" => match crate::rsfs::check() {
            Ok(c) => {
                kprintln!("RSFS check:");
                kprintln!("  files          : {}", c.files);
                kprintln!("  folders        : {}", c.dirs);
                kprintln!(
                    "  blocks         : {} used, {} referenced, {} leaked",
                    c.used_blocks, c.referenced_blocks, c.leaked_blocks
                );
                kprintln!("  bad chains     : {}", c.bad_chains);
                kprintln!("  cross-linked   : {}", c.cross_linked);
                kprintln!("  size mismatches: {}", c.size_mismatches);
                kprintln!("  bad entries    : {}", c.bad_entries);
                if c.clean() {
                    kprintln!("result         : clean");
                } else {
                    kprintln!("result         : ISSUES FOUND");
                }
            }
            Err(e) => kprintln!("fsck: {}", e.message()),
        },
        "df" => match crate::rsfs::stats() {
            Ok(s) => {
                kprintln!("RSFS v1  (RustOS filesystem)");
                kprintln!(
                    "  files : {} files, {} folders ({} / {} directory slots)",
                    s.files,
                    s.dirs,
                    s.files + s.dirs,
                    s.dir_entries
                );
                kprintln!(
                    "  data  : {} / {} blocks used ({} KiB used, {} KiB free)",
                    s.used_blocks,
                    s.data_blocks,
                    s.used_blocks / 2,
                    s.free_blocks / 2
                );
                kprintln!(
                    "  total : {} KiB ({} MiB) RSFS partition",
                    s.total_blocks / 2,
                    s.total_blocks / 2048
                );
            }
            Err(e) => kprintln!("df: {}", e.message()),
        },
        "format" => match crate::rsfs::format() {
            Ok(()) => kprintln!("format: formatted RSFS (all files erased)"),
            Err(e) => kprintln!("format: {}", e.message()),
        },
        "mkfs" => match crate::rsfs::format() {
            Ok(()) => kprintln!("mkfs: formatted RSFS (all files erased)"),
            Err(e) => kprintln!("mkfs: {}", e.message()),
        },
        "sleep" => {
            let secs: u64 = match rest.parse() {
                Ok(n) if n <= 60 => n,
                _ => {
                    kprintln!("usage: sleep SECONDS (0..=60)");
                    return;
                }
            };
            let target = ticks().saturating_add(secs * TIMER_HZ);
            kprintln!("sleeping {}s...", secs);
            while ticks() < target {
                x86_64::instructions::interrupts::enable_and_hlt();
            }
            kprintln!("awake");
        }
        "history" => {
            if history.count == 0 {
                kprintln!("(history is empty)");
            } else {
                for i in 0..history.count {
                    if let Ok(s) = core::str::from_utf8(history.get(i)) {
                        kprintln!("{:2}  {}", i + 1, s);
                    }
                }
            }
        }
        "ticks" => kprintln!("{}", ticks()),
        "uptime" => {
            let t = ticks();
            kprintln!("{}.{:02}s ({} ticks at {} Hz)", t / TIMER_HZ, (t % TIMER_HZ) * 100 / TIMER_HZ, t, TIMER_HZ);
        }
        "reboot" => reboot(),
        "shutdown" => shutdown(),
        "halt" => halt(),
        "crash" => panic!("test panic from shell (crash command)"),
        other => kprintln!("unknown command: '{}' (try 'help')", other),
    }
}

fn cmd_storage(arg: &str) {
    let arg = arg.trim();
    if arg.is_empty() || arg == "list" {
        crate::block::print_report();
        return;
    }
    let mut parts = arg.split_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some("rescan"), None, None) => {
            if let Err(e) = crate::rsfs::unmount() {
                kprintln!("storage: cannot unmount: {}", e.message());
                return;
            }
            crate::block::rescan();
            crate::rsfs::probe_storage();
            match crate::rsfs::mount() {
                Ok(()) => match crate::rsfs::stats() {
                    Ok(s) => kprintln!(
                        "storage: rescan complete, RSFS mounted ({} KiB, {} file(s))",
                        s.data_blocks / 2,
                        s.files
                    ),
                    Err(e) => kprintln!("storage: rescan complete, RSFS: {}", e.message()),
                },
                Err(e) => kprintln!("storage: rescan complete, RSFS: {}", e.message()),
            }
            crate::block::print_report();
        }
        (Some("select"), Some(index), None) => {
            let Ok(index) = index.parse::<usize>() else {
                kprintln!("usage: storage [list | rescan | select N]");
                return;
            };
            let Some(dev) = crate::block::device(index) else {
                kprintln!("storage: no device {}", index);
                return;
            };
            if !dev.usable {
                kprintln!(
                    "storage: device {} cannot be selected: {}",
                    index,
                    dev.skip_reason.as_deref().unwrap_or("unusable")
                );
                return;
            }
            if let Err(e) = crate::rsfs::unmount() {
                kprintln!("storage: cannot unmount current volume: {}", e.message());
                return;
            }
            if let Err(e) = crate::block::select_index(index) {
                kprintln!("storage: select failed: {}", e.message());
                return;
            }
            crate::block::set_device_note(index, String::new());
            match crate::rsfs::mount() {
                Ok(()) => match crate::rsfs::stats() {
                    Ok(s) => kprintln!(
                        "storage: selected [{}] {} ({}), RSFS mounted: {} KiB, {} file(s)",
                        index,
                        dev.backend_name(),
                        dev.bus,
                        s.data_blocks / 2,
                        s.files
                    ),
                    Err(e) => kprintln!("storage: selected [{}], RSFS: {}", index, e.message()),
                },
                Err(e) => {
                    crate::block::set_device_note(
                        index,
                        format!("RSFS mount failed: {}", e.message()),
                    );
                    kprintln!(
                        "storage: selected [{}] {}, RSFS mount failed: {}",
                        index,
                        dev.backend_name(),
                        e.message()
                    );
                }
            }
        }
        (Some(other), _, _) => {
            kprintln!("storage: unknown option '{}'", other);
            kprintln!("usage: storage [list | rescan | select N]");
        }
        _ => kprintln!("usage: storage [list | rescan | select N]"),
    }
}

fn on_off(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn ticks() -> u64 {
    crate::interrupts::TICKS.load(Ordering::Relaxed)
}

fn reboot() -> ! {
    kprintln!("rebooting...");
    let _ = crate::rsfs::unmount();
    x86_64::instructions::interrupts::disable();
    unsafe {
        // ACPI / QEMU reset control register (0xCF9).
        crate::serial::outb(0xCF9, 0x02);
        crate::serial::outb(0xCF9, 0x06);
        // 8042 keyboard controller: pulse the CPU reset line.
        crate::serial::outb(0x64, 0xFE);
    }
    // If the platform did not reset immediately, force a triple fault.
    for _ in 0..100_000 {
        core::hint::spin_loop();
    }
    unsafe {
        // Loading an IDT with limit 0 makes the next exception triple-fault,
        // which resets the machine on real hardware and in QEMU.
        let null_idt = [0u8; 10];
        core::arch::asm!(
            "lidt [{idt}]",
            "int3",
            idt = in(reg) null_idt.as_ptr(),
            options(readonly, nostack, noreturn),
        );
    }
}

fn shutdown() -> ! {
    kprintln!("shutting down...");
    let _ = crate::rsfs::unmount();
    x86_64::instructions::interrupts::disable();
    unsafe {
        // QEMU q35: ACPI PM1a_CNT at 0x604, SLP_TYP=S5(0) | SLP_EN.
        crate::serial::outw(0x604, 0x2000);
        // QEMU i440fx / Bochs fallback.
        crate::serial::outw(0xB004, 0x2000);
    }
    // QEMU handles the poweroff request asynchronously; give it time.
    for _ in 0..10_000_000 {
        core::hint::spin_loop();
    }
    kprintln!("ACPI shutdown did not work. Try 'halt' or close QEMU.");
    halt()
}

fn halt() -> ! {
    kprintln!("system halted. reset the VM to continue.");
    let _ = crate::rsfs::unmount();
    x86_64::instructions::interrupts::disable();
    loop {
        x86_64::instructions::hlt();
    }
}
