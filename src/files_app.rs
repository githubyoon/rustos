//! Files app: a GUI file manager for the RSFS filesystem.
//!
//! All mutations go through the public `rsfs` API so the terminal shell and
//! the Files window always see the same filesystem state.

use alloc::string::String;
use alloc::vec::Vec;

use crate::canvas::Canvas;
use crate::keyboard::{KEY_DOWN, KEY_LEFT, KEY_RIGHT, KEY_UP};

use super::{
    dlg_rect_hit, draw_btn_at, draw_ellipsis, name_char_ok, sort_entries, TextBuf, APP_BUF, APP_H,
    APP_W, C_ACCENT, C_APP_BG, C_CARD_BORDER, C_GREEN, C_INPUT, C_MUTED, C_RED, C_SELECT, C_TEXT,
};

const F_BTN_Y: i32 = 88;
const F_BTN_H: i32 = 32;
const F_BTN_X: [i32; 9] = [20, 80, 172, 360, 484, 576, 652, 760, 884];
const F_BTN_W: [i32; 9] = [52, 84, 180, 116, 84, 68, 100, 116, 132];
const F_BTN_LABELS: [&str; 9] = [
    "Up",
    "Root",
    "New Folder",
    "Rename",
    "Copy",
    "Cut",
    "Paste",
    "Delete",
    "Refresh",
];
const F_LIST_X: i32 = 20;
const F_LIST_Y: i32 = 130;
const F_LIST_W: i32 = 1040;
const F_LIST_ROWS: usize = 10;
const F_ROW_H: i32 = 26;
const F_MSG_MAX: usize = 96;

const F_MODE_BROWSE: u8 = 0;
const F_MODE_NEW: u8 = 1;
const F_MODE_RENAME: u8 = 2;

/// GUI file manager state. Every change is written through to RSFS at once.
pub struct FilesState {
    folder_id: u32,
    entries: Vec<crate::rsfs::FileInfo>,
    page: usize,
    sel: Option<usize>,
    drag_source: Option<usize>,
    drag_start: (i32, i32),
    drag_moved: bool,
    drag_open_on_release: bool,
    mode: u8,
    input: [u8; 32],
    input_len: usize,
    clip_path: [u8; 128],
    clip_len: usize,
    clip_name: [u8; 32],
    clip_name_len: usize,
    clip_cut: bool,
    message: [u8; F_MSG_MAX],
    message_len: usize,
    message_err: bool,
    started: bool,
}

fn files_join(dir: &str, name: &str) -> String {
    let mut s = String::new();
    s.push_str(dir);
    if !s.ends_with('/') {
        s.push('/');
    }
    s.push_str(name);
    s
}

impl FilesState {
    pub fn new() -> Self {
        FilesState {
            folder_id: 0,
            entries: Vec::new(),
            page: 0,
            sel: None,
            drag_source: None,
            drag_start: (0, 0),
            drag_moved: false,
            drag_open_on_release: false,
            mode: F_MODE_BROWSE,
            input: [0; 32],
            input_len: 0,
            clip_path: [0; 128],
            clip_len: 0,
            clip_name: [0; 32],
            clip_name_len: 0,
            clip_cut: false,
            message: [0; F_MSG_MAX],
            message_len: 0,
            message_err: false,
            started: false,
        }
    }

    fn set_message(&mut self, msg: &str, err: bool) {
        let bytes = msg.as_bytes();
        let n = bytes.len().min(F_MSG_MAX);
        self.message[..n].copy_from_slice(&bytes[..n]);
        self.message_len = n;
        self.message_err = err;
    }

    fn clear_message(&mut self) {
        self.message_len = 0;
        self.message_err = false;
    }

    fn message_str(&self) -> &str {
        core::str::from_utf8(&self.message[..self.message_len]).unwrap_or("")
    }

    fn per_page(&self) -> usize {
        if self.folder_id != 0 {
            F_LIST_ROWS - 1
        } else {
            F_LIST_ROWS
        }
    }

    fn page_count(&self) -> usize {
        let per = self.per_page().max(1);
        let n = self.entries.len();
        if n == 0 {
            1
        } else {
            (n + per - 1) / per
        }
    }

    fn refresh(&mut self) {
        let id = self.folder_id;
        self.entries.clear();
        let res = {
            let entries = &mut self.entries;
            crate::rsfs::list_dir_id(id, |e| entries.push(*e))
        };
        if res.is_err() && id != 0 {
            self.folder_id = 0;
            self.entries.clear();
            let entries = &mut self.entries;
            let _ = crate::rsfs::list_dir_id(0, |e| entries.push(*e));
        }
        sort_entries(&mut self.entries);
        let pages = self.page_count();
        if self.page >= pages {
            self.page = pages.saturating_sub(1);
        }
        if let Some(i) = self.sel {
            if i >= self.entries.len() {
                self.sel = None;
            }
        }
    }

    fn set_folder(&mut self, id: u32) {
        self.folder_id = id;
        self.page = 0;
        self.sel = None;
        self.refresh();
        self.clear_message();
    }

    fn go_parent(&mut self) {
        if self.folder_id == 0 {
            return;
        }
        match crate::rsfs::parent_dir(self.folder_id) {
            Ok(p) => self.set_folder(p),
            Err(e) => self.set_message(e.message(), true),
        }
    }

    fn entry_path(&self, idx: usize) -> Option<String> {
        let e = self.entries.get(idx)?;
        let dir = crate::rsfs::dir_path(self.folder_id).ok()?;
        let name = core::str::from_utf8(&e.name[..e.name_len]).ok()?;
        Some(files_join(&dir, name))
    }

    fn clear_clipboard(&mut self) {
        self.clip_len = 0;
        self.clip_name_len = 0;
        self.clip_cut = false;
    }

    fn move_selection(&mut self, delta: i32) -> bool {
        let len = self.entries.len();
        if len == 0 {
            return false;
        }
        let per = self.per_page().max(1);
        if let Some(mut i) = self.sel {
            if i >= len {
                i = len - 1;
            }
            if delta < 0 {
                if i == 0 {
                    self.sel = Some(0);
                    return false;
                }
                i -= 1;
            } else {
                if i + 1 >= len {
                    self.sel = Some(len - 1);
                    return false;
                }
                i += 1;
            }
            self.sel = Some(i);
            self.page = i / per;
        } else {
            let start = (self.page * per).min(len - 1);
            let end = ((self.page + 1) * per).min(len);
            self.sel = if delta < 0 {
                Some(end.saturating_sub(1))
            } else {
                Some(start)
            };
        }
        self.clear_message();
        true
    }

    fn open_selected(&mut self) -> bool {
        let Some(idx) = self.sel else {
            return false;
        };
        let Some(e) = self.entries.get(idx).copied() else {
            return false;
        };
        if e.is_dir {
            self.set_folder(e.id);
            true
        } else {
            false
        }
    }

    fn start_new_folder(&mut self) {
        self.mode = F_MODE_NEW;
        self.input_len = 0;
        self.clear_message();
    }

    fn start_rename(&mut self) {
        let Some(idx) = self.sel else {
            self.set_message("select an item first", true);
            return;
        };
        let Some(e) = self.entries.get(idx).copied() else {
            self.set_message("select an item first", true);
            return;
        };
        let n = e.name_len.min(32);
        self.input[..n].copy_from_slice(&e.name[..n]);
        self.input_len = n;
        self.mode = F_MODE_RENAME;
        self.clear_message();
    }

    fn apply_input(&mut self) {
        if self.input_len == 0 {
            let msg = if self.mode == F_MODE_NEW {
                "enter a folder name"
            } else {
                "enter a new name"
            };
            self.set_message(msg, true);
            return;
        }
        let mut ib = [0u8; 32];
        let n = self.input_len;
        ib[..n].copy_from_slice(&self.input[..n]);
        let name = match core::str::from_utf8(&ib[..n]) {
            Ok(s) => s,
            Err(_) => {
                self.set_message("invalid name", true);
                return;
            }
        };
        if self.mode == F_MODE_NEW {
            match crate::rsfs::mkdir_in(self.folder_id, name) {
                Ok(_) => {
                    self.mode = F_MODE_BROWSE;
                    self.input_len = 0;
                    self.sel = None;
                    self.refresh();
                    self.set_message("Folder created", false);
                }
                Err(e) => self.set_message(e.message(), true),
            }
            return;
        }
        let Some(idx) = self.sel else {
            self.mode = F_MODE_BROWSE;
            self.input_len = 0;
            self.set_message("selection lost", true);
            return;
        };
        let Some(e) = self.entries.get(idx).copied() else {
            self.mode = F_MODE_BROWSE;
            self.input_len = 0;
            self.set_message("selection lost", true);
            return;
        };
        let old_len = e.name_len.min(32);
        let same = old_len == n && e.name[..old_len] == ib[..n];
        if !same {
            let conflict = self
                .entries
                .iter()
                .any(|x| x.name[..x.name_len] == ib[..n]);
            if conflict {
                self.set_message("already exists", true);
                return;
            }
        }
        let dir_path = match crate::rsfs::dir_path(self.folder_id) {
            Ok(p) => p,
            Err(e) => {
                self.set_message(e.message(), true);
                return;
            }
        };
        let old_name = match core::str::from_utf8(&e.name[..old_len]) {
            Ok(s) => s,
            Err(_) => {
                self.set_message("invalid old name", true);
                return;
            }
        };
        let old_path = files_join(&dir_path, old_name);
        let new_path = files_join(&dir_path, name);
        if same {
            self.mode = F_MODE_BROWSE;
            self.input_len = 0;
            self.sel = None;
            self.clear_message();
            return;
        }
        match crate::rsfs::rename(&old_path, &new_path) {
            Ok(()) => {
                self.mode = F_MODE_BROWSE;
                self.input_len = 0;
                self.sel = None;
                self.refresh();
                let mut tb = TextBuf::new();
                let _ = core::fmt::write(&mut tb, format_args!("Renamed to {}", name));
                self.set_message(tb.as_str(), false);
            }
            Err(e) => self.set_message(e.message(), true),
        }
    }

    fn copy_selected(&mut self, cut: bool) {
        let Some(idx) = self.sel else {
            self.set_message("select an item first", true);
            return;
        };
        let Some(e) = self.entries.get(idx).copied() else {
            self.set_message("select an item first", true);
            return;
        };
        if !cut && e.is_dir {
            self.set_message("only files can be copied; use Cut for folders", true);
            return;
        }
        let Some(path) = self.entry_path(idx) else {
            self.set_message("cannot resolve path", true);
            return;
        };
        let bytes = path.as_bytes();
        if bytes.len() > 127 || bytes.len() >= self.clip_path.len() {
            self.set_message("path too long", true);
            return;
        }
        self.clip_path[..bytes.len()].copy_from_slice(bytes);
        self.clip_len = bytes.len();
        let n = e.name_len.min(32);
        self.clip_name[..n].copy_from_slice(&e.name[..n]);
        self.clip_name_len = n;
        self.clip_cut = cut;
        let mut tb = TextBuf::new();
        let _ = core::fmt::write(
            &mut tb,
            format_args!("{} {}", if cut { "Cut" } else { "Copied" }, e.name_str()),
        );
        self.set_message(tb.as_str(), false);
    }

    fn paste(&mut self) {
        if self.clip_len == 0 {
            self.set_message("clipboard is empty", true);
            return;
        }
        let clip_path = match core::str::from_utf8(&self.clip_path[..self.clip_len]) {
            Ok(s) => String::from(s),
            Err(_) => {
                self.set_message("invalid clipboard path", true);
                return;
            }
        };
        let clip_name = match core::str::from_utf8(&self.clip_name[..self.clip_name_len]) {
            Ok(s) => String::from(s),
            Err(_) => {
                self.set_message("invalid clipboard name", true);
                return;
            }
        };
        let folder_path = match crate::rsfs::dir_path(self.folder_id) {
            Ok(p) => p,
            Err(e) => {
                self.set_message(e.message(), true);
                return;
            }
        };
        let dest_path = files_join(&folder_path, &clip_name);
        if dest_path == clip_path {
            self.set_message("Already in this folder", true);
            return;
        }
        if self.entries.iter().any(|x| x.name_str() == clip_name) {
            self.set_message("already exists", true);
            return;
        }
        let cut = self.clip_cut;
        let res = if cut {
            crate::rsfs::rename(&clip_path, &folder_path)
        } else {
            crate::rsfs::copy_file(&clip_path, &folder_path)
        };
        match res {
            Ok(()) => {
                if cut {
                    self.clear_clipboard();
                }
                self.sel = None;
                self.refresh();
                let mut tb = TextBuf::new();
                let _ = core::fmt::write(
                    &mut tb,
                    format_args!("{} {}", if cut { "Moved" } else { "Copied" }, clip_name),
                );
                self.set_message(tb.as_str(), false);
            }
            Err(e) => self.set_message(e.message(), true),
        }
    }

    fn delete_selected(&mut self) {
        let Some(idx) = self.sel else {
            self.set_message("select an item first", true);
            return;
        };
        let Some(e) = self.entries.get(idx).copied() else {
            self.set_message("select an item first", true);
            return;
        };
        let Some(path) = self.entry_path(idx) else {
            self.set_message("cannot resolve path", true);
            return;
        };
        let res = if e.is_dir {
            crate::rsfs::rmdir(&path)
        } else {
            crate::rsfs::delete(&path)
        };
        match res {
            Ok(()) => {
                if self.clip_len > 0
                    && core::str::from_utf8(&self.clip_path[..self.clip_len])
                        .map_or(false, |s| s == path)
                {
                    self.clear_clipboard();
                }
                self.sel = None;
                self.refresh();
                let mut tb = TextBuf::new();
                let _ = core::fmt::write(&mut tb, format_args!("Deleted {}", e.name_str()));
                self.set_message(tb.as_str(), false);
            }
            Err(err) => self.set_message(err.message(), true),
        }
    }
}

/// Initialise/resync the Files app when its window is opened or switched to.
pub fn files_attach(state: &mut FilesState) {
    if !state.started {
        state.folder_id = crate::rsfs::cwd_id().unwrap_or(0);
        state.started = true;
    }
    state.mode = F_MODE_BROWSE;
    state.input_len = 0;
    state.sel = None;
    state.drag_source = None;
    state.drag_moved = false;
    state.drag_open_on_release = false;
    state.refresh();
    state.clear_message();
}

/// Handle a mouse press inside the Files app canvas. Returns true when the
/// app view needs a full redraw.
pub fn files_press(state: &mut FilesState, lx: i32, ly: i32) -> bool {
    state.drag_source = None;
    state.drag_moved = false;
    state.drag_open_on_release = false;
    if state.mode != F_MODE_BROWSE {
        return false;
    }
    // Paging buttons.
    if dlg_rect_hit(lx, ly, 20, 448, 80, 32) {
        if state.page > 0 {
            state.page -= 1;
            state.sel = None;
            state.clear_message();
        }
        return true;
    }
    if dlg_rect_hit(lx, ly, 108, 448, 80, 32) {
        if state.page + 1 < state.page_count() {
            state.page += 1;
            state.sel = None;
            state.clear_message();
        }
        return true;
    }
    for i in 0..F_BTN_X.len() {
        if dlg_rect_hit(lx, ly, F_BTN_X[i], F_BTN_Y, F_BTN_W[i], F_BTN_H) {
            match i {
                0 => {
                    if state.folder_id != 0 {
                        state.go_parent();
                    }
                }
                1 => {
                    if state.folder_id != 0 {
                        state.set_folder(0);
                    }
                }
                2 => state.start_new_folder(),
                3 => state.start_rename(),
                4 => state.copy_selected(false),
                5 => state.copy_selected(true),
                6 => state.paste(),
                7 => state.delete_selected(),
                _ => {
                    state.refresh();
                    state.set_message("Refreshed", false);
                }
            }
            return true;
        }
    }
    if lx >= F_LIST_X
        && lx < F_LIST_X + F_LIST_W
        && ly >= F_LIST_Y
        && ly < F_LIST_Y + (F_LIST_ROWS as i32) * F_ROW_H
    {
        let row = ((ly - F_LIST_Y) / F_ROW_H) as usize;
        let parent_offset = if state.folder_id != 0 { 1 } else { 0 };
        if parent_offset == 1 && row == 0 {
            state.go_parent();
            return true;
        }
        if row >= parent_offset {
            let idx = state.page * state.per_page() + (row - parent_offset);
            if idx < state.entries.len() {
                let e = state.entries[idx];
                state.drag_open_on_release = state.sel == Some(idx) && e.is_dir;
                state.sel = Some(idx);
                state.drag_source = Some(idx);
                state.drag_start = (lx, ly);
                state.clear_message();
            }
        }
        return true;
    }
    false
}

/// Track a held file-list item while the pointer moves. The filesystem update
/// happens on release, after the destination folder is known.
pub fn files_drag(state: &mut FilesState, lx: i32, ly: i32) {
    if state.drag_source.is_some()
        && ((lx - state.drag_start.0).abs() >= 6 || (ly - state.drag_start.1).abs() >= 6)
    {
        state.drag_moved = true;
    }
}

/// Finish a file drag, moving the source into a directory row under the
/// pointer. A click on an already-selected directory still opens it.
pub fn files_release(state: &mut FilesState, lx: i32, ly: i32) -> bool {
    let Some(source_idx) = state.drag_source.take() else {
        return false;
    };
    let Some(source) = state.entries.get(source_idx).copied() else {
        return false;
    };
    let moved = state.drag_moved;
    let open_on_release = state.drag_open_on_release;
    state.drag_moved = false;
    state.drag_open_on_release = false;

    if moved {
        let target = if lx >= F_LIST_X
            && lx < F_LIST_X + F_LIST_W
            && ly >= F_LIST_Y
            && ly < F_LIST_Y + (F_LIST_ROWS as i32) * F_ROW_H
        {
            let row = ((ly - F_LIST_Y) / F_ROW_H) as usize;
            let parent_offset = usize::from(state.folder_id != 0);
            row.checked_sub(parent_offset)
                .and_then(|visible| state.entries.get(state.page * state.per_page() + visible))
                .filter(|entry| entry.is_dir)
                .copied()
        } else {
            None
        };
        let Some(target) = target else {
            state.set_message("drop onto a folder to move", true);
            return true;
        };
        if target.id == source.id {
            state.set_message("cannot drop an item onto itself", true);
            return true;
        }
        let Some(source_path) = state.entry_path(source_idx) else {
            state.set_message("cannot resolve source path", true);
            return true;
        };
        let target_path = match crate::rsfs::dir_path(target.id) {
            Ok(path) => path,
            Err(e) => {
                state.set_message(e.message(), true);
                return true;
            }
        };
        return match crate::rsfs::rename(&source_path, &target_path) {
            Ok(()) => {
                state.refresh();
                state.sel = None;
                let mut tb = TextBuf::new();
                let _ = core::fmt::write(
                    &mut tb,
                    format_args!("Moved {} into {}", source.name_str(), target.name_str()),
                );
                state.set_message(tb.as_str(), false);
                true
            }
            Err(e) => {
                state.set_message(e.message(), true);
                true
            }
        };
    }

    if open_on_release && state.sel == Some(source_idx) {
        return state.open_selected();
    }
    false
}

/// Handle a keyboard byte while the Files app is active. Returns true when
/// the view needs a full redraw.
pub fn files_key(state: &mut FilesState, key: u8) -> bool {
    if state.mode != F_MODE_BROWSE {
        match key {
            0x1B => {
                state.mode = F_MODE_BROWSE;
                state.input_len = 0;
                state.clear_message();
                true
            }
            b'\r' | b'\n' => {
                state.apply_input();
                true
            }
            0x15 => {
                state.input_len = 0;
                state.clear_message();
                true
            }
            8 | 127 => {
                if state.input_len > 0 {
                    state.input_len -= 1;
                }
                state.clear_message();
                true
            }
            c if name_char_ok(c) => {
                if state.input_len < 32 {
                    state.input[state.input_len] = c;
                    state.input_len += 1;
                    state.clear_message();
                } else {
                    state.set_message("name too long (max 32)", true);
                }
                true
            }
            _ => false,
        }
    } else {
        match key {
            KEY_UP => {
                if state.move_selection(-1) {
                    true
                } else {
                    false
                }
            }
            KEY_DOWN => {
                if state.move_selection(1) {
                    true
                } else {
                    false
                }
            }
            KEY_LEFT | 8 | 127 => {
                if state.folder_id != 0 {
                    state.go_parent();
                    true
                } else {
                    false
                }
            }
            KEY_RIGHT | b'\r' | b'\n' => state.open_selected(),
            3 => {
                state.copy_selected(false);
                true
            }
            24 => {
                state.copy_selected(true);
                true
            }
            22 => {
                state.paste();
                true
            }
            18 => {
                state.refresh();
                state.set_message("Refreshed", false);
                true
            }
            _ => false,
        }
    }
}

pub fn files_render(state: &FilesState) {
    let mut c = Canvas::new(&mut APP_BUF.get()[..], APP_W, APP_H);
    c.clear(C_APP_BG);

    c.text(24, 18, "RustOS Files", 2, C_TEXT, None);
    c.text(
        238,
        18,
        "browse, organize and manage RSFS folders",
        2,
        C_MUTED,
        None,
    );

    // Current path bar.
    c.round_rect(20, 48, 1040, 32, 10, C_INPUT);
    c.round_outline(20, 48, 1040, 32, 10, 1, C_CARD_BORDER);
    let path = crate::rsfs::dir_path(state.folder_id).unwrap_or_else(|_| String::from("/"));
    let mut pb = TextBuf::new();
    let _ = core::fmt::write(&mut pb, format_args!("Folder: {}", path));
    draw_ellipsis(&mut c, 30, 56, pb.as_str(), 63, 2, C_ACCENT);

    // Toolbar.
    let has_sel = state.sel.map_or(false, |i| i < state.entries.len());
    let enabled = [
        state.folder_id != 0,
        state.folder_id != 0,
        true,
        has_sel,
        has_sel,
        has_sel,
        state.clip_len > 0,
        has_sel,
        true,
    ];
    for i in 0..F_BTN_LABELS.len() {
        draw_btn_at(
            &mut c,
            F_BTN_X[i],
            F_BTN_Y,
            F_BTN_W[i],
            F_BTN_H,
            F_BTN_LABELS[i],
            i == 2 && state.mode == F_MODE_NEW,
            i == 7,
            enabled[i],
        );
    }

    // Entry list.
    c.round_rect(F_LIST_X, F_LIST_Y, F_LIST_W, 260, 12, C_INPUT);
    c.round_outline(F_LIST_X, F_LIST_Y, F_LIST_W, 260, 12, 1, C_CARD_BORDER);
    let mut row = 0usize;
    if state.folder_id != 0 {
        c.text(32, F_LIST_Y + 5, "[D] ..", 2, C_ACCENT, None);
        row = 1;
    }
    let per = state.per_page();
    let start = state.page * per;
    let parent_offset = row;
    for (i, e) in state
        .entries
        .iter()
        .skip(start)
        .take(F_LIST_ROWS - parent_offset)
        .enumerate()
    {
        let r = row + i;
        let idx = start + i;
        let row_y = F_LIST_Y + r as i32 * F_ROW_H;
        let ty = row_y + 5;
        let selected = state.sel == Some(idx);
        if selected {
            c.round_rect(F_LIST_X + 4, row_y + 1, F_LIST_W - 8, F_ROW_H - 2, 6, C_SELECT);
            c.round_rect(F_LIST_X + 4, row_y + 1, 4, F_ROW_H - 2, 2, C_ACCENT);
        }
        let mut lb = TextBuf::new();
        let name_color = if selected {
            0xFFFFFF
        } else if e.is_dir {
            C_ACCENT
        } else {
            C_TEXT
        };
        if e.is_dir {
            let _ = core::fmt::write(&mut lb, format_args!("[D] {}/", e.name_str()));
        } else {
            let _ = core::fmt::write(&mut lb, format_args!("[F] {}", e.name_str()));
        }
        c.text(32, ty, lb.as_str(), 2, name_color, None);

        let mut rb = TextBuf::new();
        if e.is_dir {
            let _ = core::fmt::write(
                &mut rb,
                format_args!(
                    "{:>9}  {:04}-{:02}-{:02} {:02}:{:02}",
                    "<DIR>", e.year, e.month, e.day, e.hour, e.minute
                ),
            );
        } else {
            let _ = core::fmt::write(
                &mut rb,
                format_args!(
                    "{:>9}  {:04}-{:02}-{:02} {:02}:{:02}",
                    e.size, e.year, e.month, e.day, e.hour, e.minute
                ),
            );
        }
        c.text(620, ty, rb.as_str(), 2, C_MUTED, None);
    }
    if state.entries.is_empty() {
        let r = if state.folder_id != 0 { 1 } else { 0 };
        c.text(
            32,
            F_LIST_Y + r as i32 * F_ROW_H + 5,
            "(empty folder)",
            2,
            C_MUTED,
            None,
        );
    }

    // Input prompt or status line.
    if state.mode == F_MODE_BROWSE {
        if state.message_len > 0 {
            let color = if state.message_err { C_RED } else { C_GREEN };
            draw_ellipsis(&mut c, 24, 410, state.message_str(), 61, 2, color);
        } else if let Some(idx) = state.sel {
            if let Some(e) = state.entries.get(idx) {
                let mut sb = TextBuf::new();
                if e.is_dir {
                    let _ = core::fmt::write(
                        &mut sb,
                        format_args!("Selected: {} (folder)", e.name_str()),
                    );
                } else {
                    let _ = core::fmt::write(
                        &mut sb,
                        format_args!("Selected: {} ({} bytes)", e.name_str(), e.size),
                    );
                }
                draw_ellipsis(&mut c, 24, 410, sb.as_str(), 61, 2, C_TEXT);
            }
        } else if state.clip_len > 0 {
            let mut sb = TextBuf::new();
            let name = core::str::from_utf8(&state.clip_name[..state.clip_name_len]).unwrap_or("");
            let _ = core::fmt::write(
                &mut sb,
                format_args!(
                    "Clipboard: {} ({})",
                    name,
                    if state.clip_cut { "cut" } else { "copy" }
                ),
            );
            draw_ellipsis(&mut c, 24, 410, sb.as_str(), 61, 2, C_ACCENT);
        } else {
            c.text(
                24,
                410,
                "Click select/open | Drag to move | Ctrl+C/X/V | Ctrl+R",
                2,
                C_MUTED,
                None,
            );
        }
    } else {
        let label = if state.mode == F_MODE_NEW {
            "Folder name:"
        } else {
            "Rename to:"
        };
        c.text(24, 410, label, 2, C_TEXT, None);
        c.round_rect(220, 400, 420, 34, 10, C_INPUT);
        c.round_outline(220, 400, 420, 34, 10, 2, C_ACCENT);
        let max_vis = 22usize;
        let start_ch = state.input_len.saturating_sub(max_vis);
        let shown = core::str::from_utf8(&state.input[start_ch..state.input_len]).unwrap_or("");
        c.text(230, 410, shown, 2, C_TEXT, None);
        let cursor_x = 230 + shown.len() as i32 * 16;
        c.fill_rect(cursor_x, 405, 2, 22, C_ACCENT);
        c.text(660, 410, "Enter=OK  Esc=Cancel", 2, C_MUTED, None);
    }

    // Paging + persistent clipboard indicator.
    let pages = state.page_count();
    draw_btn_at(
        &mut c,
        20,
        448,
        80,
        32,
        "Prev",
        false,
        false,
        state.mode == F_MODE_BROWSE && state.page > 0,
    );
    draw_btn_at(
        &mut c,
        108,
        448,
        80,
        32,
        "Next",
        false,
        false,
        state.mode == F_MODE_BROWSE && state.page + 1 < pages,
    );
    let mut pg = TextBuf::new();
    let _ = core::fmt::write(&mut pg, format_args!("Page {}/{}", state.page + 1, pages));
    c.text(200, 456, pg.as_str(), 2, C_MUTED, None);
    if state.clip_len > 0 {
        let mut cb = TextBuf::new();
        let name = core::str::from_utf8(&state.clip_name[..state.clip_name_len]).unwrap_or("");
        let _ = core::fmt::write(
            &mut cb,
            format_args!(
                "Clip[{}]: {}",
                if state.clip_cut { "cut" } else { "copy" },
                name
            ),
        );
        draw_ellipsis(&mut c, 372, 456, cb.as_str(), 42, 2, C_ACCENT);
    }
}
