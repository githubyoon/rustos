//! RSFS — the RustOS filesystem.
//!
//! On-disk layout (all fields little-endian, 512-byte blocks):
//!
//! ```text
//! block 0                 superblock
//! block 1 .. 1+fat_blocks FAT / block chain table (one u32 per block)
//! block dir_start..       flat root directory (64-byte entries)
//! block data_start..      file data blocks
//! ```
//!
//! Directory entry layout (64 bytes):
//!   0..32   name (ASCII, NUL padded, max 32 bytes)
//!   32..36  file size in bytes
//!   36..40  first data block (0 for an empty file)
//!   40      flags (bit 0 = entry in use)
//!   41      reserved
//!   42..44  year
//!   44..49  month, day, hour, minute, second
//!   49..64  reserved (zero)
//!
//! FAT entries: 0 = free block, 0xFFFFFFFF = end of chain, otherwise the
//! next block in the file.  The partition is located by scanning the GPT for
//! the RSFS partition type GUID, so no hard-coded disk offset is needed.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use spin::Mutex;

use crate::block::{self, BlockError};

const BLOCK_SIZE: usize = 512;
const MAX_BLOCKS: usize = 65536;
const FAT_ENTRIES_PER_BLOCK: usize = BLOCK_SIZE / 4;
const MAX_FAT_BLOCKS: usize = 512;
const DIR_BLOCKS: u32 = 64;
const DIR_BYTES: usize = DIR_BLOCKS as usize * BLOCK_SIZE;
const DIR_ENTRY_SIZE: usize = 64;
/// Data/FAT/directory I/O batch size (sectors). 4 KiB fits easily on the
/// kernel stack and keeps each PIO command short.
const IO_CHUNK: usize = 8;
const DIR_ENTRIES_PER_BLOCK: usize = BLOCK_SIZE / DIR_ENTRY_SIZE;
const MAX_DIR_ENTRIES: usize = DIR_BLOCKS as usize * DIR_ENTRIES_PER_BLOCK;
const EOC: u32 = 0xFFFF_FFFF;
const SB_VERSION: u32 = 1;
const SB_MAGIC: &[u8; 4] = b"RSFS";

/// GPT partition type GUID for the RSFS partition (mixed-endian on disk).
const RSFS_PART_GUID: [u8; 16] = [
    0x53, 0x46, 0x53, 0x52, 0x53, 0x52, 0x53, 0x46, 0x4F, 0x53, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x02,
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    NoDisk,
    NoPartition,
    Io,
    NotMounted,
    Unformatted,
    ReadOnly,
    MediaChanged,
    NoSpace,
    NotFound,
    DirectoryFull,
    InvalidName,
    NameTooLong,
    PathTooLong,
    AlreadyExists,
    NotDirectory,
    IsDirectory,
    DirectoryNotEmpty,
    Busy,
    InvalidMove,
    PermissionDenied,
    Corrupt,
}

impl FsError {
    pub fn message(self) -> &'static str {
        match self {
            FsError::NoDisk => "disk not detected",
            FsError::NoPartition => "RSFS partition not found in GPT",
            FsError::Io => "disk I/O error",
            FsError::NotMounted => "RSFS is not mounted",
            FsError::Unformatted => {
                "RSFS partition is not formatted (run 'format' as root to initialize it)"
            }
            FsError::ReadOnly => "block device is read-only",
            FsError::MediaChanged => "removable media changed; run 'storage rescan'",
            FsError::NoSpace => "not enough free space",
            FsError::NotFound => "file not found",
            FsError::DirectoryFull => "directory is full",
            FsError::InvalidName => "invalid name",
            FsError::NameTooLong => "name too long (max 32)",
            FsError::PathTooLong => "path too long (max 127)",
            FsError::AlreadyExists => "already exists",
            FsError::NotDirectory => "not a directory",
            FsError::IsDirectory => "is a directory",
            FsError::DirectoryNotEmpty => "directory is not empty",
            FsError::Busy => "directory is in use",
            FsError::InvalidMove => "cannot move a folder into itself",
            FsError::PermissionDenied => "permission denied",
            FsError::Corrupt => "filesystem is corrupt",
        }
    }
}

#[derive(Clone, Copy)]
pub struct FileInfo {
    pub name: [u8; 32],
    pub name_len: usize,
    pub size: u32,
    pub first_block: u32,
    pub is_dir: bool,
    /// Directory entry id (entry slot index + 1); 0 for the root directory.
    pub id: u32,
    /// Parent directory id: 0 = root, otherwise directory entry index + 1.
    pub parent: u32,
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// Unix permission bits (e.g. 0o644); 0 means default for the entry type.
    pub mode: u16,
    /// Owner/group IDs (RSFS only distinguishes root=0).
    pub uid: u32,
    pub gid: u32,
}

impl FileInfo {
    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("?")
    }
}

pub struct FsStats {
    pub total_blocks: u32,
    pub data_blocks: u32,
    pub used_blocks: u32,
    pub free_blocks: u32,
    pub files: u32,
    pub dirs: u32,
    pub dir_entries: u32,
}

struct FsState {
    mounted: bool,
    read_only: bool,
    part_start: u64,
    total_blocks: u32,
    fat_start: u32,
    fat_blocks: u32,
    dir_start: u32,
    dir_blocks: u32,
    data_start: u32,
    data_blocks: u32,
    next_hint: u32,
    used_blocks: u32,
    fat: [u32; MAX_BLOCKS],
    dirty: [u64; 8], // bit per FAT sector (up to 512 sectors)
    /// In-memory image of the 64-block root directory (32 KiB).  Loaded once
    /// on mount/format; lookups/listings never touch the disk.
    dir: [u8; DIR_BYTES],
    /// Current working directory id (0 = root, otherwise entry index + 1).
    cwd: u32,
}

impl FsState {
    const fn new() -> Self {
        FsState {
            mounted: false,
            read_only: false,
            part_start: 0,
            total_blocks: 0,
            fat_start: 1,
            fat_blocks: 0,
            dir_start: 0,
            dir_blocks: 0,
            data_start: 0,
            data_blocks: 0,
            next_hint: 0,
            used_blocks: 0,
            fat: [0; MAX_BLOCKS],
            dirty: [0; 8],
            dir: [0; DIR_BYTES],
            cwd: 0,
        }
    }
}

static FS: Mutex<FsState> = Mutex::new(FsState::new());
static LAST_MOUNT_ERROR: Mutex<Option<FsError>> = Mutex::new(None);

fn require_writable(st: &FsState) -> Result<(), FsError> {
    if st.read_only {
        Err(FsError::ReadOnly)
    } else {
        Ok(())
    }
}

fn map_block_error(e: BlockError) -> FsError {
    match e {
        BlockError::NoDevice | BlockError::NoMedia | BlockError::BootServicesExited => {
            FsError::NoDisk
        }
        BlockError::ReadOnly => FsError::ReadOnly,
        BlockError::MediaChanged => FsError::MediaChanged,
        _ => FsError::Io,
    }
}

fn sector_error(e: BlockError) -> FsError {
    map_block_error(e)
}

fn le_u16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn le_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn put_u16(b: &mut [u8], v: u16) {
    b[..2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(b: &mut [u8], v: u32) {
    b[..4].copy_from_slice(&v.to_le_bytes());
}

fn read_raw(lba: u64, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError> {
    block::read_sector(lba, buf).map_err(map_block_error)
}

fn write_raw(lba: u64, buf: &[u8; BLOCK_SIZE]) -> Result<(), FsError> {
    block::write_sector(lba, buf).map_err(map_block_error)
}

fn read_sectors_raw(lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
    block::read_sectors(lba, buf).map_err(map_block_error)
}

fn write_sectors_raw(lba: u64, buf: &[u8]) -> Result<(), FsError> {
    block::write_sectors(lba, buf).map_err(map_block_error)
}

/// Locate the RSFS partition in the GPT of a specific block device.
/// Returns (start in 512-byte abstract sectors, length in 512-byte sectors).
///
/// GPT LBAs are in the device's native logical-block units.  On 4Kn media the
/// header is in logical block 1 (byte offset 4096); RSFS still addresses the
/// partition in 512-byte units through the block layer adapter.
fn gpt_partition_on(device_index: usize) -> Result<(u64, u32), FsError> {
    let dev = block::device(device_index).ok_or(FsError::NoDisk)?;
    if !dev.usable {
        return Err(FsError::NoDisk);
    }
    let bs = dev.block_size as u64;
    let ratio = dev.sectors512_per_block();
    if bs < BLOCK_SIZE as u64 || bs % BLOCK_SIZE as u64 != 0 || ratio == 0 {
        return Err(FsError::Corrupt);
    }
    let mut sec = [0u8; BLOCK_SIZE];
    // Probe the selected device with a read before touching GPT structures so
    // a missing drive is reported as NoDisk rather than NoPartition.
    block::read_sectors_at(device_index, 0, &mut sec)
        .map_err(sector_error)
        .map_err(|e| if e == FsError::Io { FsError::NoDisk } else { e })?;
    let mut header = vec![0u8; bs as usize];
    block::read_sectors_at(device_index, ratio, &mut header).map_err(map_block_error)?;
    if header.len() < 92 || &header[0..8] != b"EFI PART" {
        return Err(FsError::NoPartition);
    }
    let entries_lba = le_u64(&header[72..80]);
    let count = le_u32(&header[80..84]);
    let esize = le_u32(&header[84..88]);
    if esize < 128 || esize as u64 > bs || count == 0 || count > 256 {
        return Err(FsError::NoPartition);
    }
    let mut cached_lba = u64::MAX;
    let mut cached = [0u8; BLOCK_SIZE];
    for i in 0..count {
        let off = entries_lba
            .checked_mul(bs)
            .and_then(|x| x.checked_add(i as u64 * esize as u64))
            .ok_or(FsError::NoPartition)?;
        let lba = off / BLOCK_SIZE as u64;
        let within = (off % BLOCK_SIZE as u64) as usize;
        if lba != cached_lba {
            block::read_sectors_at(device_index, lba, &mut cached)
                .map_err(map_block_error)?;
            cached_lba = lba;
        }
        let mut entry = [0u8; 48];
        let first = (BLOCK_SIZE - within).min(entry.len());
        entry[..first].copy_from_slice(&cached[within..within + first]);
        if first < entry.len() {
            let next = lba.checked_add(1).ok_or(FsError::Corrupt)?;
            block::read_sectors_at(device_index, next, &mut cached)
                .map_err(map_block_error)?;
            cached_lba = next;
            let copy_len = entry.len() - first;
            entry[first..].copy_from_slice(&cached[..copy_len]);
        }
        if entry[..16] == RSFS_PART_GUID {
            let start_native = le_u64(&entry[32..40]);
            let end_native = le_u64(&entry[40..48]);
            if start_native == 0 || end_native < start_native {
                return Err(FsError::Corrupt);
            }
            let start = start_native.checked_mul(ratio).ok_or(FsError::Corrupt)?;
            let native_count = end_native
                .checked_sub(start_native)
                .and_then(|n| n.checked_add(1))
                .ok_or(FsError::Corrupt)?;
            let sectors = native_count
                .checked_mul(ratio)
                .ok_or(FsError::Corrupt)?;
            if sectors > u32::MAX as u64 {
                return Err(FsError::Corrupt);
            }
            return Ok((start, sectors as u32));
        }
    }
    Err(FsError::NoPartition)
}

fn gpt_partition() -> Result<(u64, u32), FsError> {
    let index = block::selected_index().ok_or(FsError::NoDisk)?;
    gpt_partition_on(index)
}

fn build_superblock(total_blocks: u32, fat_start: u32, fat_blocks: u32, data_start: u32) -> [u8; BLOCK_SIZE] {
    let mut sb = [0u8; BLOCK_SIZE];
    sb[0..4].copy_from_slice(SB_MAGIC);
    put_u32(&mut sb[4..8], SB_VERSION);
    put_u32(&mut sb[8..12], BLOCK_SIZE as u32);
    put_u32(&mut sb[12..16], total_blocks);
    put_u32(&mut sb[16..20], fat_start);
    put_u32(&mut sb[20..24], fat_blocks);
    put_u32(&mut sb[24..28], fat_start + fat_blocks);
    put_u32(&mut sb[28..32], DIR_BLOCKS);
    put_u32(&mut sb[32..36], data_start);
    put_u32(&mut sb[36..40], total_blocks - data_start);
    put_u32(&mut sb[40..44], DIR_ENTRY_SIZE as u32);
    put_u32(&mut sb[44..48], 0);
    let label = b"RustOS RSFS";
    sb[48..48 + label.len()].copy_from_slice(label);
    sb
}

fn layout_for(total_blocks: u32) -> Result<(u32, u32, u32, u32), FsError> {
    if total_blocks < 1024 || total_blocks as usize > MAX_BLOCKS {
        return Err(FsError::Corrupt);
    }
    let fat_blocks = (total_blocks as usize * 4 + BLOCK_SIZE - 1) / BLOCK_SIZE;
    if fat_blocks == 0 || fat_blocks > MAX_FAT_BLOCKS {
        return Err(FsError::Corrupt);
    }
    let fat_start = 1u32;
    let dir_start = fat_start + fat_blocks as u32;
    let data_start = dir_start + DIR_BLOCKS;
    if data_start >= total_blocks {
        return Err(FsError::Corrupt);
    }
    Ok((fat_start, fat_blocks as u32, dir_start, data_start))
}

fn parse_superblock(
    sb: &[u8; BLOCK_SIZE],
    total_blocks: u32,
) -> Option<(u32, u32, u32, u32, u32, u32)> {
    if &sb[0..4] != SB_MAGIC {
        return None;
    }
    let version = le_u32(&sb[4..8]);
    let block_size = le_u32(&sb[8..12]);
    let sb_total = le_u32(&sb[12..16]);
    let fat_start = le_u32(&sb[16..20]);
    let fat_blocks = le_u32(&sb[20..24]);
    let dir_start = le_u32(&sb[24..28]);
    let dir_blocks = le_u32(&sb[28..32]);
    let data_start = le_u32(&sb[32..36]);
    let data_blocks = le_u32(&sb[36..40]);
    let entry_size = le_u32(&sb[40..44]);
    let (exp_fat_start, exp_fat_blocks, exp_dir_start, exp_data_start) =
        layout_for(total_blocks).ok()?;
    if version != SB_VERSION
        || block_size != BLOCK_SIZE as u32
        || sb_total != total_blocks
        || fat_start != exp_fat_start
        || fat_blocks != exp_fat_blocks
        || dir_start != exp_dir_start
        || dir_blocks != DIR_BLOCKS
        || data_start != exp_data_start
        || data_blocks != total_blocks.checked_sub(data_start)?
        || entry_size != DIR_ENTRY_SIZE as u32
    {
        return None;
    }
    Some((
        fat_start,
        fat_blocks,
        dir_start,
        dir_blocks,
        data_start,
        data_blocks,
    ))
}

fn format_locked(st: &mut FsState, part_start: u64, total_blocks: u32) -> Result<(), FsError> {
    let (fat_start, fat_blocks, dir_start, data_start) = layout_for(total_blocks)?;
    st.mounted = false;
    st.part_start = part_start;
    st.total_blocks = total_blocks;
    st.fat_start = fat_start;
    st.fat_blocks = fat_blocks;
    st.dir_start = dir_start;
    st.dir_blocks = DIR_BLOCKS;
    st.data_start = data_start;
    st.data_blocks = total_blocks - data_start;
    st.next_hint = data_start;
    st.used_blocks = 0;
    st.fat.fill(0);
    st.dirty.fill(0);
    st.dir.fill(0);
    st.cwd = 0;

    let sb = build_superblock(total_blocks, fat_start, fat_blocks, data_start);
    let sb_lba = part_start.checked_add(0).ok_or(FsError::Corrupt)?;
    write_raw(sb_lba, &sb)?;

    // Clear the FAT and directory regions in multi-sector batches instead of
    // issuing one disk command per 512-byte block.
    let zero = [0u8; IO_CHUNK * BLOCK_SIZE];
    let mut b = 1u32;
    while b < data_start {
        let n = ((data_start - b) as usize).min(IO_CHUNK);
        let lba = part_start.checked_add(b as u64).ok_or(FsError::Corrupt)?;
        write_sectors_raw(lba, &zero[..n * BLOCK_SIZE])?;
        b += n as u32;
    }
    st.mounted = true;
    st.read_only = false;
    Ok(())
}

fn block_lba(st: &FsState, block: u32) -> Result<u64, FsError> {
    if block >= st.total_blocks {
        return Err(FsError::Corrupt);
    }
    st.part_start
        .checked_add(block as u64)
        .ok_or(FsError::Corrupt)
}

fn mount_inner() -> Result<(), FsError> {
    let mut st = FS.lock();
    if st.mounted {
        return Ok(());
    }
    let (part_start, total_blocks) = gpt_partition()?;
    let mut sb = [0u8; BLOCK_SIZE];
    let sb_lba = part_start.checked_add(0).ok_or(FsError::Corrupt)?;
    read_raw(sb_lba, &mut sb)?;

    if &sb[0..4] != SB_MAGIC {
        // Never auto-format a physical/unknown volume.  Initializing a blank
        // RSFS partition requires the explicit root `format`/`mkfs` command
        // (the QEMU development image is pre-formatted by scripts/mkimg.py).
        return Err(FsError::Unformatted);
    }

    let (fat_start, fat_blocks, dir_start, dir_blocks, data_start, data_blocks) =
        parse_superblock(&sb, total_blocks).ok_or(FsError::Corrupt)?;

    st.part_start = part_start;
    st.total_blocks = total_blocks;
    st.fat_start = fat_start;
    st.fat_blocks = fat_blocks;
    st.dir_start = dir_start;
    st.dir_blocks = dir_blocks;
    st.data_start = data_start;
    st.data_blocks = data_blocks;
    st.next_hint = data_start;
    st.used_blocks = 0;
    st.fat.fill(0);
    st.dirty.fill(0);
    st.cwd = 0;

    st.read_only = block::selected_device().is_some_and(|d| d.read_only);

    // Load the FAT in contiguous multi-sector chunks.
    let mut buf = [0u8; IO_CHUNK * BLOCK_SIZE];
    let mut i = 0u32;
    while i < fat_blocks {
        let n = ((fat_blocks - i) as usize).min(IO_CHUNK);
        let lba = block_lba(&st, fat_start + i)?;
        read_sectors_raw(lba, &mut buf[..n * BLOCK_SIZE])?;
        for s in 0..n {
            let base = s * BLOCK_SIZE;
            let sector_idx = i as usize + s;
            for j in 0..FAT_ENTRIES_PER_BLOCK {
                let idx = sector_idx * FAT_ENTRIES_PER_BLOCK + j;
                if idx < MAX_BLOCKS {
                    st.fat[idx] = le_u32(&buf[base + j * 4..base + j * 4 + 4]);
                }
            }
        }
        i += n as u32;
    }
    // Load the whole root directory into its cache (one multi-sector read).
    let dir_lba = block_lba(&st, dir_start)?;
    let dir_len = dir_blocks as usize * BLOCK_SIZE;
    if dir_len > DIR_BYTES {
        return Err(FsError::Corrupt);
    }
    read_sectors_raw(dir_lba, &mut st.dir[..dir_len])?;
    for b in data_start..total_blocks {
        if st.fat[b as usize] != 0 {
            st.used_blocks += 1;
        }
    }
    st.next_hint = data_start;
    st.mounted = true;
    Ok(())
}

fn update_selected_note() {
    let info = {
        let st = FS.lock();
        if st.mounted {
            Some((st.part_start, st.total_blocks))
        } else {
            None
        }
    };
    if let (Some((start, total)), Some(index)) = (info, block::selected_index()) {
        block::set_device_note(
            index,
            format!(
                "RSFS v1 superblock at sector {} ({} sectors)",
                start, total
            ),
        );
    }
}

/// Mount the selected RSFS partition.  A blank or unrecognized partition is
/// reported as `Unformatted` and is never rewritten automatically.
pub fn mount() -> Result<(), FsError> {
    let result = mount_inner();
    {
        let mut last = LAST_MOUNT_ERROR.lock();
        *last = match result {
            Ok(()) => None,
            Err(e) => Some(e),
        };
    }
    if result.is_ok() {
        update_selected_note();
    }
    result
}

/// True when an RSFS volume is currently mounted.
pub fn is_mounted() -> bool {
    FS.lock().mounted
}

/// Boot-time helper: mount if possible, ignore errors (the shell reports
/// them when a filesystem command is used).
pub fn init() {
    let _ = mount();
}

/// Flush and detach the currently mounted RSFS volume (used before storage
/// rescanning or selecting another device).
pub fn unmount() -> Result<(), FsError> {
    {
        let mut st = FS.lock();
        if !st.mounted {
            return Ok(());
        }
        if !st.read_only {
            flush_fat(&mut st)?;
            block::flush().map_err(map_block_error)?;
        }
        st.mounted = false;
        st.read_only = false;
        st.dirty.fill(0);
    }
    *LAST_MOUNT_ERROR.lock() = None;
    Ok(())
}

/// Read-only filesystem discovery used before deciding which device to mount
/// and before boot services are released.  Sets per-device diagnostic notes
/// and selects the best candidate: boot disk with a valid RSFS superblock,
/// any disk with a valid RSFS superblock, then a boot/other disk with a GPT
/// RSFS partition (left unformatted), then a boot/usable disk for reporting.
pub fn probe_storage() -> Option<usize> {
    let mut valid_boot = None;
    let mut valid_any = None;
    let mut part_boot = None;
    let mut part_any = None;
    let mut boot_usable = None;
    let mut first_usable = None;
    for d in block::devices() {
        if !d.usable {
            continue;
        }
        if first_usable.is_none() {
            first_usable = Some(d.index);
        }
        if d.boot_device && boot_usable.is_none() {
            boot_usable = Some(d.index);
        }
        let note;
        match gpt_partition_on(d.index) {
            Ok((start, sectors)) => {
                let mut sb = [0u8; BLOCK_SIZE];
                let valid = block::read_sectors_at(d.index, start, &mut sb).is_ok()
                    && parse_superblock(&sb, sectors).is_some();
                if valid {
                    note = format!(
                        "RSFS v1 superblock at sector {} ({} sectors)",
                        start, sectors
                    );
                    if valid_any.is_none() {
                        valid_any = Some(d.index);
                    }
                    if d.boot_device && valid_boot.is_none() {
                        valid_boot = Some(d.index);
                    }
                } else {
                    note = format!(
                        "RSFS GPT partition at sector {} is not formatted (explicit 'format' required)",
                        start
                    );
                    if part_any.is_none() {
                        part_any = Some(d.index);
                    }
                    if d.boot_device && part_boot.is_none() {
                        part_boot = Some(d.index);
                    }
                }
            }
            Err(FsError::NoPartition) => {
                note = String::from("no RSFS GPT partition found");
            }
            Err(e) => {
                note = format!("device read failed: {}", e.message());
            }
        }
        block::set_device_note(d.index, note);
    }
    let chosen = valid_boot
        .or(valid_any)
        .or(part_boot)
        .or(part_any)
        .or(boot_usable)
        .or(first_usable);
    match chosen {
        Some(index) => {
            let _ = block::select_index(index);
        }
        None => block::clear_selection(),
    }
    chosen
}

/// Format the RSFS partition, erasing all files.  This is the explicit
/// initialization path for a blank RSFS partition and requires root.
pub fn format() -> Result<(), FsError> {
    if crate::users::current_uid() != 0 {
        return Err(FsError::PermissionDenied);
    }
    if block::selected_device().map_or(true, |d| d.read_only) {
        return Err(FsError::ReadOnly);
    }
    let result = (|| {
        let mut st = FS.lock();
        let (start, total) = if st.mounted {
            (st.part_start, st.total_blocks)
        } else {
            let p = gpt_partition()?;
            p
        };
        format_locked(&mut st, start, total)
    })();
    {
        let mut last = LAST_MOUNT_ERROR.lock();
        *last = match result {
            Ok(()) => None,
            Err(e) => Some(e),
        };
    }
    if result.is_ok() {
        update_selected_note();
    }
    result
}

fn mark_dirty(st: &mut FsState, block: u32) {
    let sector = block / FAT_ENTRIES_PER_BLOCK as u32;
    if (sector as usize) < st.fat_blocks as usize && sector < 512 {
        st.dirty[(sector / 64) as usize] |= 1u64 << (sector % 64);
    }
}

fn flush_fat(st: &mut FsState) -> Result<(), FsError> {
    require_writable(st)?;
    let mut buf = [0u8; IO_CHUNK * BLOCK_SIZE];
    let mut sector = 0u32;
    while sector < st.fat_blocks {
        let word = st.dirty[(sector / 64) as usize];
        let bit = 1u64 << (sector % 64);
        if word & bit == 0 {
            sector += 1;
            continue;
        }
        // Batch a run of consecutive dirty FAT sectors into one PIO write.
        let start = sector;
        let mut n = 0usize;
        while sector < st.fat_blocks && n < IO_CHUNK {
            let sw = st.dirty[(sector / 64) as usize];
            let sb_bit = 1u64 << (sector % 64);
            if sw & sb_bit == 0 {
                break;
            }
            let base = n * BLOCK_SIZE;
            for j in 0..FAT_ENTRIES_PER_BLOCK {
                let idx = sector as usize * FAT_ENTRIES_PER_BLOCK + j;
                let v = if idx < MAX_BLOCKS { st.fat[idx] } else { 0 };
                put_u32(&mut buf[base + j * 4..base + j * 4 + 4], v);
            }
            sector += 1;
            n += 1;
        }
        let lba = block_lba(st, st.fat_start + start)?;
        write_sectors_raw(lba, &buf[..n * BLOCK_SIZE])?;
        for s in start..start + n as u32 {
            st.dirty[(s / 64) as usize] &= !(1u64 << (s % 64));
        }
    }
    Ok(())
}

fn alloc_block(st: &mut FsState) -> Result<u32, FsError> {
    let total = st.total_blocks;
    let start = st.next_hint.clamp(st.data_start, total);
    for b in start..total {
        if st.fat[b as usize] == 0 {
            st.fat[b as usize] = EOC;
            mark_dirty(st, b);
            st.used_blocks += 1;
            st.next_hint = if b + 1 < total { b + 1 } else { st.data_start };
            return Ok(b);
        }
    }
    for b in st.data_start..start {
        if st.fat[b as usize] == 0 {
            st.fat[b as usize] = EOC;
            mark_dirty(st, b);
            st.used_blocks += 1;
            st.next_hint = if b + 1 < total { b + 1 } else { st.data_start };
            return Ok(b);
        }
    }
    Err(FsError::NoSpace)
}

fn free_chain(st: &mut FsState, first: u32) -> Result<(), FsError> {
    if first == 0 {
        return Ok(());
    }
    let mut blk = first;
    let mut guard = 0u32;
    let mut lowest = first;
    while blk != EOC && blk != 0 {
        if blk < st.data_start || blk >= st.total_blocks {
            return Err(FsError::Corrupt);
        }
        if blk < lowest {
            lowest = blk;
        }
        let next = st.fat[blk as usize];
        if next != 0 {
            st.used_blocks = st.used_blocks.saturating_sub(1);
        }
        st.fat[blk as usize] = 0;
        mark_dirty(st, blk);
        guard += 1;
        if next == EOC || next == 0 {
            break;
        }
        if guard > st.total_blocks {
            return Err(FsError::Corrupt);
        }
        blk = next;
    }
    if lowest < st.next_hint {
        st.next_hint = lowest;
    }
    Ok(())
}

const FLAG_USED: u8 = 1;
const FLAG_DIR: u8 = 2;
const ENTRY_PARENT_OFF: usize = 52;
const ENTRY_MODE_OFF: usize = 49;
const ENTRY_UID_OFF: usize = 56;
const ENTRY_GID_OFF: usize = 60;

fn parse_name(name: &str) -> Result<([u8; 32], usize), FsError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() {
        return Err(FsError::InvalidName);
    }
    if bytes.len() > 32 {
        return Err(FsError::NameTooLong);
    }
    if bytes == b"." || bytes == b".." {
        return Err(FsError::InvalidName);
    }
    for &b in bytes {
        if b < 0x21 || b > 0x7E || b == b'/' || b == b'\\' {
            return Err(FsError::InvalidName);
        }
    }
    let mut out = [0u8; 32];
    out[..bytes.len()].copy_from_slice(bytes);
    Ok((out, bytes.len()))
}

/// Validate one path component (used by GUI dialogs).
pub fn validate_name(name: &str) -> Result<(), FsError> {
    parse_name(name).map(|_| ())
}

fn check_path_len(path: &str) -> Result<(), FsError> {
    if path.is_empty() {
        return Err(FsError::InvalidName);
    }
    if path.len() > 127 {
        return Err(FsError::PathTooLong);
    }
    Ok(())
}

fn decode_entry(raw: &[u8], idx: usize) -> Option<FileInfo> {
    if raw.len() < DIR_ENTRY_SIZE || raw[40] & FLAG_USED == 0 {
        return None;
    }
    let name_len = raw[..32].iter().position(|&b| b == 0).unwrap_or(32);
    if name_len == 0 {
        return None;
    }
    let mut name = [0u8; 32];
    name.copy_from_slice(&raw[..32]);
    Some(FileInfo {
        name,
        name_len,
        size: le_u32(&raw[32..36]),
        first_block: le_u32(&raw[36..40]),
        is_dir: raw[40] & FLAG_DIR != 0,
        id: idx as u32 + 1,
        parent: le_u32(&raw[ENTRY_PARENT_OFF..ENTRY_PARENT_OFF + 4]),
        year: le_u16(&raw[42..44]),
        month: raw[44],
        day: raw[45],
        hour: raw[46],
        minute: raw[47],
        second: raw[48],
        mode: {
            let m = le_u16(&raw[ENTRY_MODE_OFF..ENTRY_MODE_OFF + 2]);
            if m == 0 { if raw[40] & FLAG_DIR != 0 { 0o755 } else { 0o644 } } else { m }
        },
        uid: le_u32(&raw[ENTRY_UID_OFF..ENTRY_UID_OFF + 4]),
        gid: le_u32(&raw[ENTRY_GID_OFF..ENTRY_GID_OFF + 4]),
    })
}

fn encode_entry(info: &FileInfo) -> [u8; DIR_ENTRY_SIZE] {
    let mut raw = [0u8; DIR_ENTRY_SIZE];
    let n = info.name_len.min(32);
    raw[..n].copy_from_slice(&info.name[..n]);
    put_u32(&mut raw[32..36], info.size);
    put_u32(&mut raw[36..40], info.first_block);
    raw[40] = FLAG_USED | if info.is_dir { FLAG_DIR } else { 0 };
    put_u32(
        &mut raw[ENTRY_PARENT_OFF..ENTRY_PARENT_OFF + 4],
        info.parent,
    );
    put_u16(&mut raw[42..44], info.year);
    raw[44] = info.month;
    raw[45] = info.day;
    raw[46] = info.hour;
    raw[47] = info.minute;
    raw[48] = info.second;
    put_u16(&mut raw[ENTRY_MODE_OFF..ENTRY_MODE_OFF + 2], info.mode);
    put_u32(&mut raw[ENTRY_UID_OFF..ENTRY_UID_OFF + 4], info.uid);
    put_u32(&mut raw[ENTRY_GID_OFF..ENTRY_GID_OFF + 4], info.gid);
    raw
}

fn entry_at_locked(st: &FsState, idx: usize) -> Option<FileInfo> {
    if idx >= MAX_DIR_ENTRIES {
        return None;
    }
    let off = idx * DIR_ENTRY_SIZE;
    decode_entry(&st.dir[off..off + DIR_ENTRY_SIZE], idx)
}

fn dir_is_live_locked(st: &FsState, id: u32) -> bool {
    if id == 0 {
        return true;
    }
    let idx = (id - 1) as usize;
    entry_at_locked(st, idx).map_or(false, |i| i.is_dir)
}

fn parent_of_dir_locked(st: &FsState, id: u32) -> u32 {
    if id == 0 {
        return 0;
    }
    entry_at_locked(st, (id - 1) as usize)
        .map(|e| e.parent)
        .unwrap_or(0)
}

/// True if `dir` is `ancestor` or lies somewhere below it.
fn is_descendant_locked(st: &FsState, ancestor: u32, mut dir: u32) -> bool {
    if ancestor == 0 {
        return true;
    }
    let mut guard = 0u32;
    loop {
        if dir == ancestor {
            return true;
        }
        if dir == 0 {
            return false;
        }
        dir = parent_of_dir_locked(st, dir);
        guard += 1;
        if guard > MAX_DIR_ENTRIES as u32 {
            return true;
        }
    }
}

fn find_child_locked(
    st: &FsState,
    parent: u32,
    name: &[u8],
) -> Result<Option<(usize, FileInfo)>, FsError> {
    let entries = st.dir_blocks as usize * DIR_ENTRIES_PER_BLOCK;
    for idx in 0..entries.min(MAX_DIR_ENTRIES) {
        let off = idx * DIR_ENTRY_SIZE;
        if let Some(info) = decode_entry(&st.dir[off..off + DIR_ENTRY_SIZE], idx) {
            if info.parent == parent && &info.name[..info.name_len] == name {
                return Ok(Some((idx, info)));
            }
        }
    }
    Ok(None)
}

fn find_free_slot_locked(st: &FsState) -> Result<Option<usize>, FsError> {
    let entries = st.dir_blocks as usize * DIR_ENTRIES_PER_BLOCK;
    for idx in 0..entries.min(MAX_DIR_ENTRIES) {
        if st.dir[idx * DIR_ENTRY_SIZE + 40] & FLAG_USED == 0 {
            return Ok(Some(idx));
        }
    }
    Ok(None)
}

fn write_entry_locked(st: &mut FsState, idx: usize, info: Option<&FileInfo>) -> Result<(), FsError> {
    if idx >= MAX_DIR_ENTRIES {
        return Err(FsError::Corrupt);
    }
    let dir_block = idx / DIR_ENTRIES_PER_BLOCK;
    let slot = idx % DIR_ENTRIES_PER_BLOCK;
    let block = st.dir_start + dir_block as u32;
    let block_off = dir_block * BLOCK_SIZE;
    let off = slot * DIR_ENTRY_SIZE;
    let mut old = [0u8; DIR_ENTRY_SIZE];
    old.copy_from_slice(&st.dir[block_off + off..block_off + off + DIR_ENTRY_SIZE]);
    match info {
        Some(info) => {
            let raw = encode_entry(info);
            st.dir[block_off + off..block_off + off + DIR_ENTRY_SIZE].copy_from_slice(&raw);
        }
        None => {
            for b in &mut st.dir[block_off + off..block_off + off + DIR_ENTRY_SIZE] {
                *b = 0;
            }
        }
    }
    let lba = block_lba(st, block)?;
    if let Err(e) = write_sectors_raw(lba, &st.dir[block_off..block_off + BLOCK_SIZE]) {
        // Keep the cache consistent with what is actually on disk.
        st.dir[block_off + off..block_off + off + DIR_ENTRY_SIZE].copy_from_slice(&old);
        return Err(e);
    }
    Ok(())
}

fn next_component<'a>(path: &'a str, pos: &mut usize) -> Option<&'a str> {
    let bytes = path.as_bytes();
    while *pos < bytes.len() && bytes[*pos] == b'/' {
        *pos += 1;
    }
    if *pos >= bytes.len() {
        return None;
    }
    let start = *pos;
    while *pos < bytes.len() && bytes[*pos] != b'/' {
        *pos += 1;
    }
    Some(&path[start..*pos])
}

fn step_dir_locked(st: &FsState, from: u32, comp: &str) -> Result<u32, FsError> {
    require_dir_access_locked(st, from, 0o1)?;
    if comp == "." {
        return Ok(from);
    }
    if comp == ".." {
        return Ok(parent_of_dir_locked(st, from));
    }
    let (name, len) = parse_name(comp)?;
    let (idx, info) = find_child_locked(st, from, &name[..len])?.ok_or(FsError::NotFound)?;
    if !info.is_dir {
        return Err(FsError::NotDirectory);
    }
    Ok(idx as u32 + 1)
}

fn resolve_dir_locked(st: &FsState, path: &str) -> Result<u32, FsError> {
    check_path_len(path)?;
    let mut cur = if path.starts_with('/') { 0 } else { st.cwd };
    let mut pos = 0usize;
    while let Some(comp) = next_component(path, &mut pos) {
        cur = step_dir_locked(st, cur, comp)?;
    }
    require_dir_access_locked(st, cur, 0o1)?;
    Ok(cur)
}

/// Resolve the parent directory and final name component of a new path.
fn resolve_parent_locked(
    st: &FsState,
    path: &str,
) -> Result<(u32, [u8; 32], usize), FsError> {
    check_path_len(path)?;
    let mut cur = if path.starts_with('/') { 0 } else { st.cwd };
    let mut pos = 0usize;
    let mut pending: Option<(u32, &str)> = None;
    while let Some(comp) = next_component(path, &mut pos) {
        if let Some((p, prev)) = pending.take() {
            cur = step_dir_locked(st, p, prev)?;
        }
        pending = Some((cur, comp));
    }
    let (parent, leaf) = pending.ok_or(FsError::InvalidName)?;
    if leaf == "." || leaf == ".." {
        return Err(FsError::InvalidName);
    }
    let (name, len) = parse_name(leaf)?;
    require_dir_access_locked(st, parent, 0o1)?;
    Ok((parent, name, len))
}

fn root_info() -> FileInfo {
    let mut name = [0u8; 32];
    name[0] = b'/';
    FileInfo {
        name,
        name_len: 1,
        size: 0,
        first_block: 0,
        is_dir: true,
        id: 0,
        parent: 0,
        year: 0,
        month: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        mode: 0o755,
        uid: 0,
        gid: 0,
    }
}

fn dir_result_locked(st: &FsState, id: u32) -> Result<(Option<usize>, FileInfo), FsError> {
    if id == 0 {
        return Ok((None, root_info()));
    }
    let idx = (id - 1) as usize;
    let info = entry_at_locked(st, idx).ok_or(FsError::Corrupt)?;
    if !info.is_dir {
        return Err(FsError::NotDirectory);
    }
    Ok((Some(idx), info))
}

fn check_access(info: &FileInfo, requested: u16) -> Result<(), FsError> {
    let uid = crate::users::current_uid();
    if uid == 0 {
        return Ok(());
    }
    let gid = crate::users::current_gid();
    let shift = if uid == info.uid {
        6
    } else if gid == info.gid {
        3
    } else {
        0
    };
    if (info.mode >> shift) & requested == requested {
        Ok(())
    } else {
        Err(FsError::PermissionDenied)
    }
}

fn require_dir_access_locked(st: &FsState, id: u32, requested: u16) -> Result<(), FsError> {
    let (_, info) = dir_result_locked(st, id)?;
    check_access(&info, requested)
}

fn require_parent_write_locked(st: &FsState, id: u32) -> Result<(), FsError> {
    require_dir_access_locked(st, id, 0o3)
}

fn resolve_existing_locked(st: &FsState, path: &str) -> Result<(Option<usize>, FileInfo), FsError> {
    check_path_len(path)?;
    let mut cur = if path.starts_with('/') { 0 } else { st.cwd };
    let mut pos = 0usize;
    let mut pending: Option<(u32, &str)> = None;
    while let Some(comp) = next_component(path, &mut pos) {
        if let Some((p, prev)) = pending.take() {
            cur = step_dir_locked(st, p, prev)?;
        }
        pending = Some((cur, comp));
    }
    let Some((parent, leaf)) = pending else {
        let id = if path.starts_with('/') { 0 } else { st.cwd };
        require_dir_access_locked(st, id, 0o1)?;
        return dir_result_locked(st, id);
    };
    if leaf == "." {
        require_dir_access_locked(st, parent, 0o1)?;
        return dir_result_locked(st, parent);
    }
    if leaf == ".." {
        require_dir_access_locked(st, parent, 0o1)?;
        let id = parent_of_dir_locked(st, parent);
        return dir_result_locked(st, id);
    }
    let (name, len) = parse_name(leaf)?;
    require_dir_access_locked(st, parent, 0o1)?;
    let (idx, info) = find_child_locked(st, parent, &name[..len])?
        .ok_or(FsError::NotFound)?;
    Ok((Some(idx), info))
}

fn dir_is_empty_locked(st: &FsState, dir_id: u32) -> bool {
    let entries = st.dir_blocks as usize * DIR_ENTRIES_PER_BLOCK;
    for idx in 0..entries.min(MAX_DIR_ENTRIES) {
        let off = idx * DIR_ENTRY_SIZE;
        if let Some(info) = decode_entry(&st.dir[off..off + DIR_ENTRY_SIZE], idx) {
            if info.parent == dir_id {
                return false;
            }
        }
    }
    true
}

fn dir_path_locked(st: &FsState, id: u32) -> Result<String, FsError> {
    if !dir_is_live_locked(st, id) {
        return Err(FsError::NotFound);
    }
    if id == 0 {
        return Ok(String::from("/"));
    }
    let mut ids = [0u32; 64];
    let mut n = 0usize;
    let mut cur = id;
    while cur != 0 {
        if n >= ids.len() {
            return Err(FsError::Corrupt);
        }
        let info = entry_at_locked(st, (cur - 1) as usize).ok_or(FsError::Corrupt)?;
        ids[n] = cur;
        n += 1;
        cur = info.parent;
    }
    let mut s = String::new();
    for i in (0..n).rev() {
        let info = entry_at_locked(st, (ids[i] - 1) as usize).ok_or(FsError::Corrupt)?;
        s.push('/');
        for &b in &info.name[..info.name_len] {
            s.push(b as char);
        }
    }
    Ok(s)
}

fn now_parts() -> (u16, u8, u8, u8, u8, u8) {
    let now = crate::rtc::now();
    (
        now.map(|t| t.year).unwrap_or(0),
        now.map(|t| t.month).unwrap_or(0),
        now.map(|t| t.day).unwrap_or(0),
        now.map(|t| t.hour).unwrap_or(0),
        now.map(|t| t.minute).unwrap_or(0),
        now.map(|t| t.second).unwrap_or(0),
    )
}

fn rollback_alloc(st: &mut FsState, first: u32) {
    if first != 0 {
        let _ = free_chain(st, first);
        let _ = flush_fat(st);
    }
}

/// Allocate and write the data blocks, buffering consecutive blocks into
/// multi-sector PIO writes.  On error the partially built chain is freed.
fn write_data_locked(st: &mut FsState, data: &[u8]) -> Result<u32, FsError> {
    if data.len() > u32::MAX as usize {
        return Err(FsError::NoSpace);
    }
    let mut first = 0u32;
    if data.is_empty() {
        return Ok(first);
    }
    let mut prev = 0u32;
    let mut offset = 0usize;
    let mut buf = [0u8; IO_CHUNK * BLOCK_SIZE];
    let mut buf_count = 0usize;
    let mut buf_lba = 0u64;

    while offset < data.len() {
        let blk = match alloc_block(st) {
            Ok(b) => b,
            Err(e) => {
                rollback_alloc(st, first);
                return Err(e);
            }
        };
        if first == 0 {
            first = blk;
        } else {
            st.fat[prev as usize] = blk;
            mark_dirty(st, prev);
        }
        prev = blk;
        let lba = match block_lba(st, blk) {
            Ok(v) => v,
            Err(e) => {
                rollback_alloc(st, first);
                return Err(e);
            }
        };

        // Flush the current batch if the new block is not contiguous.
        if buf_count > 0 && lba != buf_lba + buf_count as u64 {
            if let Err(e) = write_sectors_raw(buf_lba, &buf[..buf_count * BLOCK_SIZE]) {
                rollback_alloc(st, first);
                return Err(e);
            }
            buf_count = 0;
        }
        if buf_count == 0 {
            buf_lba = lba;
        }
        let sec_off = buf_count * BLOCK_SIZE;
        let n = (data.len() - offset).min(BLOCK_SIZE);
        buf[sec_off..sec_off + n].copy_from_slice(&data[offset..offset + n]);
        if n < BLOCK_SIZE {
            for b in &mut buf[sec_off + n..sec_off + BLOCK_SIZE] {
                *b = 0;
            }
        }
        buf_count += 1;
        offset += n;
        if buf_count == IO_CHUNK {
            if let Err(e) = write_sectors_raw(buf_lba, &buf[..buf_count * BLOCK_SIZE]) {
                rollback_alloc(st, first);
                return Err(e);
            }
            buf_count = 0;
        }
    }
    if buf_count > 0 {
        if let Err(e) = write_sectors_raw(buf_lba, &buf[..buf_count * BLOCK_SIZE]) {
            rollback_alloc(st, first);
            return Err(e);
        }
    }
    if let Err(e) = flush_fat(st) {
        rollback_alloc(st, first);
        return Err(e);
    }
    Ok(first)
}

/// Create or overwrite a file with `data` at `path` (relative to cwd or `/...`).
pub fn write_file(path: &str, data: &[u8]) -> Result<(), FsError> {
    write_file_impl(path, data, false)
}

/// Write kernel-owned metadata files without exposing their contents to users.
pub fn write_file_kernel(path: &str, data: &[u8]) -> Result<(), FsError> {
    write_file_impl(path, data, true)
}

fn write_file_impl(path: &str, data: &[u8], kernel: bool) -> Result<(), FsError> {
    if data.len() > u32::MAX as usize {
        return Err(FsError::NoSpace);
    }
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_writable(&st)?;
    let (parent, name_arr, name_len) = resolve_parent_locked(&st, path)?;
    if !kernel {
        require_parent_write_locked(&st, parent)?;
    }
    let existing = find_child_locked(&st, parent, &name_arr[..name_len])?;
    if let Some((_, old)) = existing {
        if old.is_dir {
            return Err(FsError::IsDirectory);
        }
        if !kernel {
            check_access(&old, 0o2)?;
        }
    }
    let first_new = write_data_locked(&mut st, data)?;

    let (year, month, day, hour, minute, second) = now_parts();
    let (old_mode, old_uid, old_gid) = match &existing {
        Some((_, old)) => (old.mode, old.uid, old.gid),
        None => (0o644, crate::users::current_uid(), crate::users::current_gid()),
    };
    let info = FileInfo {
        name: name_arr,
        name_len,
        size: data.len() as u32,
        first_block: first_new,
        is_dir: false,
        id: 0,
        parent,
        year,
        month,
        day,
        hour,
        minute,
        second,
        mode: old_mode,
        uid: old_uid,
        gid: old_gid,
    };

    let idx = match existing {
        Some((idx, _)) => idx,
        None => match find_free_slot_locked(&st)? {
            Some(idx) => idx,
            None => {
                rollback_alloc(&mut st, first_new);
                return Err(FsError::DirectoryFull);
            }
        },
    };

    if let Err(e) = write_entry_locked(&mut st, idx, Some(&info)) {
        rollback_alloc(&mut st, first_new);
        return Err(e);
    }

    if let Some((_, old)) = existing {
        if old.first_block != 0 {
            if free_chain(&mut st, old.first_block).is_ok() {
                let _ = flush_fat(&mut st);
            }
        }
    }
    Ok(())
}

/// Update a file/folder timestamp to the current RSFS clock, creating an
/// empty file if `path` does not exist (`touch`).
pub fn touch(path: &str) -> Result<(), FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_writable(&st)?;
    let (year, month, day, hour, minute, second) = now_parts();
    match resolve_existing_locked(&st, path) {
        Ok((Some(idx), mut info)) => {
            check_access(&info, 0o2)?;
            info.year = year;
            info.month = month;
            info.day = day;
            info.hour = hour;
            info.minute = minute;
            info.second = second;
            write_entry_locked(&mut st, idx, Some(&info))?;
        }
        Ok((None, _)) => {
            // Root has no directory entry to timestamp.
            return Ok(());
        }
        Err(FsError::NotFound) => {
            let (parent, name_arr, name_len) = resolve_parent_locked(&st, path)?;
            require_parent_write_locked(&st, parent)?;
            let idx = find_free_slot_locked(&st)?
                .ok_or(FsError::DirectoryFull)?;
            let info = FileInfo {
                name: name_arr,
                name_len,
                size: 0,
                first_block: 0,
                is_dir: false,
                id: idx as u32 + 1,
                parent,
                year,
                month,
                day,
                hour,
                minute,
                second,
                mode: 0o644,
                uid: crate::users::current_uid(),
                gid: crate::users::current_gid(),
            };
            write_entry_locked(&mut st, idx, Some(&info))?;
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

/// Read a file, passing data chunks to `f` (at most 512 bytes per call).
/// Consecutive blocks are fetched with multi-sector reads while still
/// invoking `f` once per 512-byte block for API compatibility.
fn read_file_locked<F: FnMut(&[u8])>(
    st: &FsState,
    info: &FileInfo,
    mut f: F,
) -> Result<u32, FsError> {
    if info.size == 0 {
        return Ok(0);
    }
    let mut remaining = info.size;
    let mut blk = info.first_block;
    let mut buf = [0u8; IO_CHUNK * BLOCK_SIZE];
    let mut guard = 0u32;
    while remaining > 0 {
        if blk < st.data_start || blk >= st.total_blocks || blk == 0 || blk == EOC {
            return Err(FsError::Corrupt);
        }
        let run_start = blk;
        let mut run_len = 0usize;
        let mut cur = blk;
        while run_len < IO_CHUNK && (run_len as u32) * (BLOCK_SIZE as u32) < remaining {
            if cur < st.data_start || cur >= st.total_blocks || cur == 0 || cur == EOC {
                return Err(FsError::Corrupt);
            }
            if run_len > 0 && cur != run_start + run_len as u32 {
                break;
            }
            run_len += 1;
            if (run_len as u32) * (BLOCK_SIZE as u32) < remaining {
                let next = st.fat[cur as usize];
                if next == 0 || next == EOC {
                    return Err(FsError::Corrupt);
                }
                cur = next;
            }
        }
        let lba = block_lba(st, run_start)?;
        read_sectors_raw(lba, &mut buf[..run_len * BLOCK_SIZE])?;
        for s in 0..run_len {
            let n = remaining.min(BLOCK_SIZE as u32) as usize;
            f(&buf[s * BLOCK_SIZE..s * BLOCK_SIZE + n]);
            remaining -= n as u32;
            guard += 1;
            if guard > st.total_blocks {
                return Err(FsError::Corrupt);
            }
        }
        blk = cur;
    }
    Ok(info.size)
}

pub fn read_with<F: FnMut(&[u8])>(path: &str, f: F) -> Result<u32, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let (_, info) = resolve_existing_locked(&st, path)?;
    if info.is_dir {
        return Err(FsError::IsDirectory);
    }
    check_access(&info, 0o4)?;
    read_file_locked(&st, &info, f)
}

/// Read a file into a heap buffer.
pub fn read_vec(path: &str) -> Result<Vec<u8>, FsError> {
    read_vec_impl(path, false)
}

/// Read kernel-owned metadata files without applying user file permissions.
pub fn read_vec_kernel(path: &str) -> Result<Vec<u8>, FsError> {
    read_vec_impl(path, true)
}

fn read_vec_impl(path: &str, kernel: bool) -> Result<Vec<u8>, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let (_, info) = resolve_existing_locked(&st, path)?;
    if info.is_dir {
        return Err(FsError::IsDirectory);
    }
    if !kernel {
        check_access(&info, 0o4)?;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(info.size as usize)
        .map_err(|_| FsError::NoSpace)?;
    read_file_locked(&st, &info, |chunk| out.extend_from_slice(chunk))?;
    Ok(out)
}

/// Delete a file.
pub fn delete(path: &str) -> Result<(), FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_writable(&st)?;
    let (idx_opt, info) = resolve_existing_locked(&st, path)?;
    if info.is_dir {
        return Err(FsError::IsDirectory);
    }
    let idx = idx_opt.ok_or(FsError::Corrupt)?;
    require_parent_write_locked(&st, info.parent)?;
    // Remove the directory entry first so the file is unreachable even if a
    // crash happens before its blocks are freed.
    write_entry_locked(&mut st, idx, None)?;
    if info.first_block != 0 {
        free_chain(&mut st, info.first_block)?;
        flush_fat(&mut st)?;
    }
    Ok(())
}

fn chain_len(st: &FsState, first: u32) -> Result<u32, FsError> {
    if first == 0 {
        return Ok(0);
    }
    let mut blk = first;
    let mut count = 0u32;
    loop {
        if blk < st.data_start || blk >= st.total_blocks || blk == EOC {
            return Err(FsError::Corrupt);
        }
        count += 1;
        if count > st.data_blocks {
            return Err(FsError::Corrupt);
        }
        let next = st.fat[blk as usize];
        if next == EOC || next == 0 {
            return Ok(count);
        }
        blk = next;
    }
}

/// Look up a file or directory, returning its directory entry and block
/// chain length (0 for directories and the root).
pub fn stat(path: &str) -> Result<(FileInfo, u32), FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let (_, info) = resolve_existing_locked(&st, path)?;
    let blocks = if info.is_dir {
        0
    } else {
        chain_len(&st, info.first_block)?
    };
    Ok((info, blocks))
}

fn mkdir_child_locked(
    st: &mut FsState,
    parent: u32,
    name_arr: [u8; 32],
    name_len: usize,
) -> Result<u32, FsError> {
    mkdir_child_locked_impl(st, parent, name_arr, name_len, false)
}

fn mkdir_child_locked_impl(
    st: &mut FsState,
    parent: u32,
    name_arr: [u8; 32],
    name_len: usize,
    kernel: bool,
) -> Result<u32, FsError> {
    require_writable(st)?;
    if !dir_is_live_locked(st, parent) {
        return Err(FsError::NotDirectory);
    }
    if !kernel {
        require_parent_write_locked(st, parent)?;
    }
    if find_child_locked(st, parent, &name_arr[..name_len])?.is_some() {
        return Err(FsError::AlreadyExists);
    }
    let idx = find_free_slot_locked(st)?.ok_or(FsError::DirectoryFull)?;
    let (year, month, day, hour, minute, second) = now_parts();
    let info = FileInfo {
        name: name_arr,
        name_len,
        size: 0,
        first_block: 0,
        is_dir: true,
        id: idx as u32 + 1,
        parent,
        year,
        month,
        day,
        hour,
        minute,
        second,
        mode: 0o755,
        uid: if kernel { 0 } else { crate::users::current_uid() },
        gid: if kernel { 0 } else { crate::users::current_gid() },
    };
    write_entry_locked(st, idx, Some(&info))?;
    Ok(idx as u32 + 1)
}

/// Create a directory at `path` (its parent must already exist).
pub fn mkdir(path: &str) -> Result<u32, FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let (parent, name_arr, name_len) = resolve_parent_locked(&st, path)?;
    mkdir_child_locked(&mut st, parent, name_arr, name_len)
}

/// Create a directory named `name` inside an existing directory id.
pub fn mkdir_in(parent: u32, name: &str) -> Result<u32, FsError> {
    let (name_arr, name_len) = parse_name(name)?;
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_parent_write_locked(&st, parent)?;
    mkdir_child_locked(&mut st, parent, name_arr, name_len)
}

/// Create all missing directories along `path` (`mkdir -p`).
pub fn mkdir_all(path: &str) -> Result<u32, FsError> {
    mkdir_all_impl(path, false)
}

/// Create kernel-managed directories without applying caller permission checks.
pub fn mkdir_all_kernel(path: &str) -> Result<u32, FsError> {
    mkdir_all_impl(path, true)
}

fn mkdir_all_impl(path: &str, kernel: bool) -> Result<u32, FsError> {
    check_path_len(path)?;
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let absolute = path.starts_with('/');
    let mut cur = if absolute { 0 } else { st.cwd };
    let mut pos = 0usize;
    let mut saw_component = false;
    while let Some(comp) = next_component(path, &mut pos) {
        if !kernel {
            require_dir_access_locked(&st, cur, 0o1)?;
        }
        saw_component = true;
        if comp == "." {
            continue;
        }
        if comp == ".." {
            cur = parent_of_dir_locked(&st, cur);
            continue;
        }
        let (name_arr, name_len) = parse_name(comp)?;
        match find_child_locked(&st, cur, &name_arr[..name_len])? {
            Some((idx, info)) => {
                if !info.is_dir {
                    return Err(FsError::NotDirectory);
                }
                cur = idx as u32 + 1;
            }
            None => cur = mkdir_child_locked_impl(&mut st, cur, name_arr, name_len, kernel)?,
        }
    }
    if !saw_component {
        return Err(FsError::InvalidName);
    }
    Ok(cur)
}

/// Remove an empty directory.
pub fn rmdir(path: &str) -> Result<(), FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_writable(&st)?;
    let (idx_opt, info) = resolve_existing_locked(&st, path)?;
    if !info.is_dir {
        return Err(FsError::NotDirectory);
    }
    let idx = idx_opt.ok_or(FsError::Busy)?; // never remove the root
    let id = idx as u32 + 1;
    require_parent_write_locked(&st, info.parent)?;
    if is_descendant_locked(&st, id, st.cwd) {
        return Err(FsError::Busy);
    }
    if !dir_is_empty_locked(&st, id) {
        return Err(FsError::DirectoryNotEmpty);
    }
    write_entry_locked(&mut st, idx, None)?;
    Ok(())
}

/// Change the shell/GUI current working directory.
pub fn cd(path: &str) -> Result<(), FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let id = resolve_dir_locked(&st, path)?;
    st.cwd = id;
    Ok(())
}

pub fn cwd_id() -> Result<u32, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    Ok(st.cwd)
}

pub fn parent_dir(id: u32) -> Result<u32, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    if !dir_is_live_locked(&st, id) {
        return Err(FsError::NotFound);
    }
    Ok(parent_of_dir_locked(&st, id))
}

/// Absolute path of a directory id (root is "/").
pub fn dir_path(id: u32) -> Result<String, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    dir_path_locked(&st, id)
}

pub fn cwd_path() -> Result<String, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    dir_path_locked(&st, st.cwd)
}

/// List one directory by id, invoking `f` for each child entry.
pub fn list_dir_id<F: FnMut(&FileInfo)>(id: u32, mut f: F) -> Result<u32, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    if !dir_is_live_locked(&st, id) {
        return Err(FsError::NotFound);
    }
    require_dir_access_locked(&st, id, 0o5)?;
    list_dir_locked(&st, id, &mut f)
}

fn list_dir_locked<F: FnMut(&FileInfo)>(
    st: &FsState,
    id: u32,
    f: &mut F,
) -> Result<u32, FsError> {
    let mut count = 0u32;
    let entries = st.dir_blocks as usize * DIR_ENTRIES_PER_BLOCK;
    for idx in 0..entries.min(MAX_DIR_ENTRIES) {
        let off = idx * DIR_ENTRY_SIZE;
        if let Some(info) = decode_entry(&st.dir[off..off + DIR_ENTRY_SIZE], idx) {
            if info.parent == id {
                count += 1;
                f(&info);
            }
        }
    }
    Ok(count)
}

/// List a directory by path (relative to cwd, or absolute).
pub fn list_path<F: FnMut(&FileInfo)>(path: &str, f: F) -> Result<u32, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let id = resolve_dir_locked(&st, path)?;
    require_dir_access_locked(&st, id, 0o5)?;
    let mut f = f;
    list_dir_locked(&st, id, &mut f)
}

/// Resolve a destination path. If `dst` is an existing directory, place the
/// item inside it under `src_name` (standard `cp`/`mv` behaviour).
fn resolve_dest_locked(
    st: &FsState,
    dst: &str,
    src_name: &[u8],
    src_len: usize,
) -> Result<(u32, [u8; 32], usize), FsError> {
    match resolve_dir_locked(st, dst) {
        Ok(dir_id) => {
            let mut name = [0u8; 32];
            name[..src_len].copy_from_slice(&src_name[..src_len]);
            Ok((dir_id, name, src_len))
        }
        Err(FsError::NotDirectory) | Err(FsError::NotFound) => {
            resolve_parent_locked(st, dst)
        }
        Err(e) => Err(e),
    }
}

/// Rename or move a file or directory.  Paths may be relative to cwd or
/// absolute.  If `new` names an existing directory, the source is moved
/// inside it; otherwise an existing file at the destination is overwritten.
pub fn rename(old: &str, new: &str) -> Result<(), FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_writable(&st)?;
    let (old_idx_opt, old_info) = resolve_existing_locked(&st, old)?;
    let old_idx = old_idx_opt.ok_or(FsError::Busy)?; // never move the root
    require_parent_write_locked(&st, old_info.parent)?;
    let old_id = old_idx as u32 + 1;

    // `mv dir dir` and similar exact self-references are no-ops.
    if let Ok(dir_id) = resolve_dir_locked(&st, new) {
        if old_info.is_dir && dir_id == old_id {
            return Ok(());
        }
    }

    let (dest_parent, new_arr, new_len) =
        resolve_dest_locked(&st, new, &old_info.name[..old_info.name_len], old_info.name_len)?;
    require_parent_write_locked(&st, dest_parent)?;

    if old_info.is_dir && is_descendant_locked(&st, old_id, dest_parent) {
        return Err(FsError::InvalidMove);
    }

    let existing = find_child_locked(&st, dest_parent, &new_arr[..new_len])?;
    if let Some((existing_idx, existing_info)) = existing {
        if existing_idx == old_idx {
            return Ok(());
        }
        if old_info.is_dir || existing_info.is_dir {
            return Err(FsError::AlreadyExists);
        }
        check_access(&existing_info, 0o2)?;
    }

    let mut updated = old_info;
    updated.name = new_arr;
    updated.name_len = new_len;
    updated.parent = dest_parent;
    updated.id = old_idx as u32 + 1;

    if let Some((new_idx, new_info)) = existing {
        // Remove the destination entry, install the renamed entry, then free
        // the overwritten file's blocks.
        write_entry_locked(&mut st, new_idx, None)?;
        if let Err(e) = write_entry_locked(&mut st, old_idx, Some(&updated)) {
            let _ = write_entry_locked(&mut st, new_idx, Some(&new_info));
            return Err(e);
        }
        if new_info.first_block != 0 {
            free_chain(&mut st, new_info.first_block)?;
            flush_fat(&mut st)?;
        }
    } else {
        write_entry_locked(&mut st, old_idx, Some(&updated))?;
    }
    Ok(())
}

/// Update permission bits and/or owner/group IDs of an existing entry.
/// `None` leaves that field unchanged.  RSFS stores these in previously
/// reserved directory-entry bytes, so v1 filesystems stay compatible.
pub fn set_metadata(path: &str, mode: Option<u16>, uid: Option<u32>, gid: Option<u32>) -> Result<(), FsError> {
    set_metadata_impl(path, mode, uid, gid, false)
}

/// Update ownership/permission metadata for kernel-managed files/directories.
pub fn set_metadata_kernel(path: &str, mode: Option<u16>, uid: Option<u32>, gid: Option<u32>) -> Result<(), FsError> {
    set_metadata_impl(path, mode, uid, gid, true)
}

fn set_metadata_impl(
    path: &str,
    mode: Option<u16>,
    uid: Option<u32>,
    gid: Option<u32>,
    kernel: bool,
) -> Result<(), FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_writable(&st)?;
    let (idx_opt, mut info) = resolve_existing_locked(&st, path)?;
    if let Some(idx) = idx_opt {
        let actor = crate::users::current_uid();
        if !kernel && actor != 0 && (actor != info.uid || uid.is_some() || gid.is_some()) {
            return Err(FsError::PermissionDenied);
        }
        if let Some(m) = mode { info.mode = m & 0o7777; }
        if let Some(u) = uid { info.uid = u; }
        if let Some(g) = gid { info.gid = g; }
        write_entry_locked(&mut st, idx, Some(&info))?;
        Ok(())
    } else {
        // The root directory has no on-disk entry to modify.
        Ok(())
    }
}

/// Copy a file's block chain into a new file.  If `dst` is an existing
/// directory the copy is placed inside it; an existing destination file is
/// overwritten.  Blocks are transferred in contiguous multi-sector batches,
/// so no heap buffer proportional to the file size is needed.
pub fn copy_file(src: &str, dst: &str) -> Result<(), FsError> {
    let mut st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    require_writable(&st)?;
    let (src_idx_opt, info) = resolve_existing_locked(&st, src)?;
    if info.is_dir {
        return Err(FsError::IsDirectory);
    }
    let src_idx = src_idx_opt.ok_or(FsError::Corrupt)?;
    check_access(&info, 0o4)?;
    let (dest_parent, dst_arr, dst_len) =
        resolve_dest_locked(&st, dst, &info.name[..info.name_len], info.name_len)?;
    let existing = find_child_locked(&st, dest_parent, &dst_arr[..dst_len])?;
    require_parent_write_locked(&st, dest_parent)?;
    if let Some((idx, existing_info)) = existing {
        if idx == src_idx {
            return Ok(());
        }
        if existing_info.is_dir {
            return Err(FsError::AlreadyExists);
        }
        check_access(&existing_info, 0o2)?;
    }

    let mut first_new = 0u32;
    let mut prev = 0u32;
    let mut remaining = info.size;
    let mut src_blk = info.first_block;
    let mut guard = 0u32;
    let mut in_buf = [0u8; IO_CHUNK * BLOCK_SIZE];
    let mut dest_blocks = [0u32; IO_CHUNK];

    while remaining > 0 {
        // Collect up to IO_CHUNK consecutive source blocks.
        let run_start = src_blk;
        let mut run_len = 0usize;
        let mut cur = src_blk;
        while run_len < IO_CHUNK && (run_len as u32) * (BLOCK_SIZE as u32) < remaining {
            if cur < st.data_start || cur >= st.total_blocks || cur == 0 || cur == EOC {
                rollback_alloc(&mut st, first_new);
                return Err(FsError::Corrupt);
            }
            if run_len > 0 && cur != run_start + run_len as u32 {
                break;
            }
            run_len += 1;
            if (run_len as u32) * (BLOCK_SIZE as u32) < remaining {
                let next = st.fat[cur as usize];
                if next == 0 || next == EOC {
                    rollback_alloc(&mut st, first_new);
                    return Err(FsError::Corrupt);
                }
                cur = next;
            }
        }
        let src_lba = match block_lba(&st, run_start) {
            Ok(v) => v,
            Err(e) => {
                rollback_alloc(&mut st, first_new);
                return Err(e);
            }
        };
        if let Err(e) = read_sectors_raw(src_lba, &mut in_buf[..run_len * BLOCK_SIZE]) {
            rollback_alloc(&mut st, first_new);
            return Err(e);
        }

        // Allocate the matching destination blocks, preserving chain order.
        for slot in dest_blocks.iter_mut().take(run_len) {
            let blk = match alloc_block(&mut st) {
                Ok(b) => b,
                Err(e) => {
                    rollback_alloc(&mut st, first_new);
                    return Err(e);
                }
            };
            if first_new == 0 {
                first_new = blk;
            } else {
                st.fat[prev as usize] = blk;
                mark_dirty(&mut st, prev);
            }
            prev = blk;
            *slot = blk;
        }

        // Write destination blocks in contiguous multi-sector batches.
        let mut j = 0usize;
        while j < run_len {
            let start_block = dest_blocks[j];
            let mut cnt = 1usize;
            while j + cnt < run_len && dest_blocks[j + cnt] == start_block + cnt as u32 {
                cnt += 1;
            }
            let dst_lba = match block_lba(&st, start_block) {
                Ok(v) => v,
                Err(e) => {
                    rollback_alloc(&mut st, first_new);
                    return Err(e);
                }
            };
            if let Err(e) = write_sectors_raw(dst_lba, &in_buf[j * BLOCK_SIZE..(j + cnt) * BLOCK_SIZE]) {
                rollback_alloc(&mut st, first_new);
                return Err(e);
            }
            j += cnt;
        }

        let consumed = remaining.min((run_len * BLOCK_SIZE) as u32);
        remaining -= consumed;
        guard += run_len as u32;
        if guard > st.data_blocks {
            rollback_alloc(&mut st, first_new);
            return Err(FsError::Corrupt);
        }
        if remaining > 0 {
            src_blk = cur;
        }
    }

    if let Err(e) = flush_fat(&mut st) {
        rollback_alloc(&mut st, first_new);
        return Err(e);
    }

    let (year, month, day, hour, minute, second) = now_parts();
    let (new_mode, new_uid, new_gid) = match &existing {
        Some((_, old)) => (old.mode, old.uid, old.gid),
        None => (info.mode, crate::users::current_uid(), crate::users::current_gid()),
    };
    let new_info = FileInfo {
        name: dst_arr,
        name_len: dst_len,
        size: info.size,
        first_block: first_new,
        is_dir: false,
        id: 0,
        parent: dest_parent,
        year,
        month,
        day,
        hour,
        minute,
        second,
        mode: new_mode,
        uid: new_uid,
        gid: new_gid,
    };
    let idx = match existing {
        Some((idx, _)) => idx,
        None => match find_free_slot_locked(&st)? {
            Some(idx) => idx,
            None => {
                rollback_alloc(&mut st, first_new);
                return Err(FsError::DirectoryFull);
            }
        },
    };
    if let Err(e) = write_entry_locked(&mut st, idx, Some(&new_info)) {
        rollback_alloc(&mut st, first_new);
        return Err(e);
    }
    if let Some((_, old)) = existing {
        if old.first_block != 0 {
            if free_chain(&mut st, old.first_block).is_ok() {
                let _ = flush_fat(&mut st);
            }
        }
    }
    Ok(())
}

/// Result of an RSFS consistency check (`fsck`).
pub struct FsCheck {
    pub files: u32,
    pub dirs: u32,
    pub used_blocks: u32,
    pub referenced_blocks: u32,
    pub leaked_blocks: u32,
    pub bad_chains: u32,
    pub cross_linked: u32,
    pub size_mismatches: u32,
    pub bad_entries: u32,
}

impl FsCheck {
    pub fn clean(&self) -> bool {
        self.leaked_blocks == 0
            && self.bad_chains == 0
            && self.cross_linked == 0
            && self.size_mismatches == 0
            && self.bad_entries == 0
    }
}

fn entry_parent_valid_locked(st: &FsState, info: &FileInfo, idx: usize) -> bool {
    if info.parent == 0 {
        return true;
    }
    if info.parent == idx as u32 + 1 || !dir_is_live_locked(st, info.parent) {
        return false;
    }
    let mut cur = info.parent;
    let mut guard = 0u32;
    while cur != 0 {
        if cur == idx as u32 + 1 {
            return false;
        }
        cur = parent_of_dir_locked(st, cur);
        guard += 1;
        if guard > MAX_DIR_ENTRIES as u32 {
            return false;
        }
    }
    true
}

/// Verify directory entries, block chains, sizes and leaked blocks.
pub fn check() -> Result<FsCheck, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let mut seen = Vec::new();
    seen.resize(st.total_blocks as usize, 0u8);
    let mut res = FsCheck {
        files: 0,
        dirs: 0,
        used_blocks: 0,
        referenced_blocks: 0,
        leaked_blocks: 0,
        bad_chains: 0,
        cross_linked: 0,
        size_mismatches: 0,
        bad_entries: 0,
    };

    let entries = st.dir_blocks as usize * DIR_ENTRIES_PER_BLOCK;
    for idx in 0..entries.min(MAX_DIR_ENTRIES) {
        let off = idx * DIR_ENTRY_SIZE;
        let raw = &st.dir[off..off + DIR_ENTRY_SIZE];
        if raw[40] & FLAG_USED == 0 {
            continue;
        }
        let info = match decode_entry(raw, idx) {
            Some(i) => i,
            None => {
                res.bad_entries += 1;
                continue;
            }
        };
        if !entry_parent_valid_locked(&st, &info, idx) {
            res.bad_entries += 1;
        }
        if info.is_dir {
            res.dirs += 1;
            if info.size != 0 || info.first_block != 0 {
                res.size_mismatches += 1;
            }
            continue;
        }
        res.files += 1;
        if info.size == 0 {
            if info.first_block != 0 {
                res.size_mismatches += 1;
            }
            continue;
        }
        if info.first_block == 0 {
            res.bad_chains += 1;
            continue;
        }
        let expected = (info.size + (BLOCK_SIZE as u32 - 1)) / BLOCK_SIZE as u32;
        let mut blk = info.first_block;
        let mut count = 0u32;
        let mut bad = false;
        loop {
            if blk < st.data_start || blk >= st.total_blocks || blk == 0 || blk == EOC {
                res.bad_chains += 1;
                bad = true;
                break;
            }
            if seen[blk as usize] != 0 {
                res.cross_linked += 1;
                bad = true;
                break;
            }
            seen[blk as usize] = 1;
            count += 1;
            let next = st.fat[blk as usize];
            if next == EOC || next == 0 {
                break;
            }
            if count > st.data_blocks {
                res.bad_chains += 1;
                bad = true;
                break;
            }
            blk = next;
        }
        if !bad && count != expected {
            res.size_mismatches += 1;
        }
    }

    for b in st.data_start..st.total_blocks {
        if st.fat[b as usize] != 0 {
            res.used_blocks += 1;
        }
    }
    for &v in seen.iter() {
        if v != 0 {
            res.referenced_blocks += 1;
        }
    }
    res.leaked_blocks = res.used_blocks.saturating_sub(res.referenced_blocks);
    Ok(res)
}

/// List entries in the current working directory.
pub fn list<F: FnMut(&FileInfo)>(f: F) -> Result<u32, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(FsError::NotMounted);
    }
    let mut f = f;
    list_dir_locked(&st, st.cwd, &mut f)
}

/// Filesystem usage information.
pub fn stats() -> Result<FsStats, FsError> {
    let st = FS.lock();
    if !st.mounted {
        return Err(LAST_MOUNT_ERROR
            .lock()
            .unwrap_or(FsError::NotMounted));
    }
    let used = st.used_blocks;
    let mut files = 0u32;
    let mut dirs = 0u32;
    let entries = st.dir_blocks as usize * DIR_ENTRIES_PER_BLOCK;
    for idx in 0..entries.min(MAX_DIR_ENTRIES) {
        let off = idx * DIR_ENTRY_SIZE;
        if let Some(info) = decode_entry(&st.dir[off..off + DIR_ENTRY_SIZE], idx) {
            if info.is_dir {
                dirs += 1;
            } else {
                files += 1;
            }
        }
    }
    Ok(FsStats {
        total_blocks: st.total_blocks,
        data_blocks: st.data_blocks,
        used_blocks: used,
        free_blocks: st.data_blocks.saturating_sub(used),
        files,
        dirs,
        dir_entries: MAX_DIR_ENTRIES as u32,
    })
}
