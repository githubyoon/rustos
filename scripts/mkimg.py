#!/usr/bin/env python3
"""Create a minimal GPT + FAT32 UEFI bootable disk image containing BOOTX64.EFI.

No external tools (mkfs.fat, mtools, sudo) are required.
"""

import struct
import sys
import uuid
import zlib
from pathlib import Path

SECTOR_SIZE = 512
PART_START = 2048
PART_SECTORS = 67584           # 33 MiB (yields >= 65525 FAT32 clusters)
PART_END = PART_START + PART_SECTORS - 1
# Custom RustOS filesystem (RSFS) partition right after the ESP.
RSFS_START = PART_END + 1      # 69632
RSFS_SECTORS = 65536           # 32 MiB
RSFS_END = RSFS_START + RSFS_SECTORS - 1
TOTAL_SECTORS = 137216         # 67 MiB (leaves room for the backup GPT)

RESERVED_SECTORS = 32
NUM_FATS = 2
FAT_SECTORS = 528              # 528 * 512 / 4 = 67,584 FAT32 entries
DATA_START = RESERVED_SECTORS + NUM_FATS * FAT_SECTORS
CLUSTER_COUNT = PART_SECTORS - DATA_START  # 66,496 data clusters

EOC = 0x0FFF_FFFF
ESP_TYPE_GUID = uuid.UUID("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")
RSFS_TYPE_GUID = uuid.UUID("52534653-5253-4653-4F53-000000000002")


def dir_entry(name83: bytes, attr: int, cluster: int, size: int) -> bytes:
    assert len(name83) == 11
    return struct.pack(
        "<11sBBBHHHHHHHI",
        name83,
        attr,
        0,                  # NTRes
        0,                  # CrtTimeTenth
        0,                  # CrtTime
        0x5996,             # CrtDate (placeholder)
        0x5996,             # LstAccDate
        (cluster >> 16) & 0xFFFF,
        0,                  # WrtTime
        0x5996,             # WrtDate
        cluster & 0xFFFF,
        size,
    )


def pad_sector(data: bytes) -> bytes:
    assert len(data) <= SECTOR_SIZE
    return data + b"\x00" * (SECTOR_SIZE - len(data))


def build_protective_mbr() -> bytes:
    mbr = bytearray(SECTOR_SIZE)
    # Partition entry 1 at offset 446: type 0xEE covering the whole disk.
    mbr[446:462] = struct.pack(
        "<BBBBBBBBII",
        0x00,               # status
        0x00, 0x02, 0x00,   # CHS start
        0xEE,               # protective GPT type
        0xFF, 0xFF, 0xFF,   # CHS end
        1,                  # LBA start
        min(TOTAL_SECTORS - 1, 0xFFFF_FFFF),
    )
    mbr[510:512] = b"\x55\xAA"
    return bytes(mbr)


def build_gpt() -> tuple[bytes, bytes, bytes]:
    disk_guid = uuid.UUID("52555354-4F53-4546-4900-000000000001")
    part_guid = uuid.UUID("52555354-4F53-4546-4900-000000000002")

    entries = bytearray(128 * 128)
    name = "EFI System Partition".encode("utf-16le")
    name_padded = name + b"\x00" * (72 - len(name))
    entries[0:128] = struct.pack(
        "<16s16sQQQ72s",
        ESP_TYPE_GUID.bytes_le,
        part_guid.bytes_le,
        PART_START,
        PART_END,
        0,                  # attributes
        name_padded,
    )
    rsfs_name = "RustOS RSFS".encode("utf-16le")
    rsfs_name_padded = rsfs_name + b"\x00" * (72 - len(rsfs_name))
    entries[128:256] = struct.pack(
        "<16s16sQQQ72s",
        RSFS_TYPE_GUID.bytes_le,
        uuid.UUID("52534653-5253-4653-4F53-000000000003").bytes_le,
        RSFS_START,
        RSFS_END,
        0,
        rsfs_name_padded,
    )
    entries_crc = zlib.crc32(entries) & 0xFFFF_FFFF

    def make_header(current_lba: int, backup_lba: int, entries_lba: int) -> bytes:
        hdr = bytearray(92)
        struct.pack_into(
            "<8sIIIIQQQQ16sQIII",
            hdr,
            0,
            b"EFI PART",
            0x0001_0000,    # revision 1.0
            92,             # header size
            0,              # header CRC32 (filled below)
            0,              # reserved
            current_lba,
            backup_lba,
            34,             # first usable LBA
            TOTAL_SECTORS - 34,  # last usable LBA
            disk_guid.bytes_le,
            entries_lba,
            128,            # number of partition entries
            128,            # size of each entry
            entries_crc,
        )
        crc = zlib.crc32(hdr) & 0xFFFF_FFFF
        struct.pack_into("<I", hdr, 16, crc)
        return pad_sector(bytes(hdr))

    primary_hdr = make_header(1, TOTAL_SECTORS - 1, 2)
    backup_hdr = make_header(TOTAL_SECTORS - 1, 1, TOTAL_SECTORS - 33)
    return primary_hdr, backup_hdr, bytes(entries)


def build_fat32(efi_data: bytes) -> bytes:
    assert CLUSTER_COUNT >= 65525, "FAT32 requires at least 65525 clusters"
    part = bytearray(PART_SECTORS * SECTOR_SIZE)

    # Boot sector (VBR)
    bpb = bytearray(SECTOR_SIZE)
    struct.pack_into(
        "<3s8sHBHBHHBHHHII",
        bpb,
        0,
        b"\xEB\x58\x90",    # jmp + nop
        b"RUSTOS  ",        # OEM name
        SECTOR_SIZE,        # bytes per sector
        1,                  # sectors per cluster
        RESERVED_SECTORS,   # reserved sectors
        NUM_FATS,           # number of FATs
        0,                  # root entry count (0 for FAT32)
        0,                  # total sectors 16
        0xF8,               # media descriptor (fixed disk)
        0,                  # FAT size 16
        63,                 # sectors per track
        255,                # heads
        PART_START,         # hidden sectors
        PART_SECTORS,       # total sectors 32
    )
    struct.pack_into(
        "<IHHIHH12sBBBI11s8s",
        bpb,
        36,
        FAT_SECTORS,        # FAT size 32
        0,                  # ext flags
        0,                  # FS version
        2,                  # root cluster
        1,                  # FSInfo sector
        6,                  # backup boot sector
        b"\x00" * 12,       # reserved
        0x80,               # drive number
        0,                  # reserved1
        0x29,               # boot signature
        0x52545333,         # volume ID
        b"RUSTOS EFI ",     # volume label
        b"FAT32   ",        # FS type
    )
    bpb[510:512] = b"\x55\xAA"
    part[0:SECTOR_SIZE] = bpb
    part[6 * SECTOR_SIZE : 7 * SECTOR_SIZE] = bpb

    # Calculate file clusters
    efi_size = len(efi_data)
    efi_clusters = max(1, (efi_size + SECTOR_SIZE - 1) // SECTOR_SIZE)
    efi_first_cluster = 5
    free_clusters = CLUSTER_COUNT - (3 + efi_clusters)  # root(2), EFI(3), BOOT(4), file
    next_free = efi_first_cluster + efi_clusters

    # FSInfo sector (sector 1)
    fsinfo = bytearray(SECTOR_SIZE)
    struct.pack_into("<I", fsinfo, 0, 0x4161_5252)
    struct.pack_into("<I", fsinfo, 484, 0x6141_7272)
    struct.pack_into("<I", fsinfo, 488, free_clusters)
    struct.pack_into("<I", fsinfo, 492, next_free)
    struct.pack_into("<I", fsinfo, 508, 0xAA55_0000)
    part[SECTOR_SIZE : 2 * SECTOR_SIZE] = fsinfo

    # FAT table
    fat = [0] * (FAT_SECTORS * SECTOR_SIZE // 4)
    fat[0] = 0x0FFF_FFF8
    fat[1] = EOC
    fat[2] = EOC            # root dir
    fat[3] = EOC            # /EFI
    fat[4] = EOC            # /EFI/BOOT
    for i in range(efi_clusters):
        c = efi_first_cluster + i
        fat[c] = EOC if i == efi_clusters - 1 else c + 1
    fat_bytes = struct.pack(f"<{len(fat)}I", *fat)
    for f in range(NUM_FATS):
        off = (RESERVED_SECTORS + f * FAT_SECTORS) * SECTOR_SIZE
        part[off : off + len(fat_bytes)] = fat_bytes

    def write_cluster(cluster: int, data: bytes) -> None:
        assert cluster >= 2
        sector = DATA_START + (cluster - 2)
        off = sector * SECTOR_SIZE
        part[off : off + len(data)] = data

    # Root directory (cluster 2): volume label + EFI/
    root_dir = (
        dir_entry(b"RUSTOS EFI ", 0x08, 0, 0)
        + dir_entry(b"EFI        ", 0x10, 3, 0)
    )
    write_cluster(2, pad_sector(root_dir))

    # /EFI (cluster 3): ., .., BOOT/
    efi_dir = (
        dir_entry(b".          ", 0x10, 3, 0)
        + dir_entry(b"..         ", 0x10, 0, 0)
        + dir_entry(b"BOOT       ", 0x10, 4, 0)
    )
    write_cluster(3, pad_sector(efi_dir))

    # /EFI/BOOT (cluster 4): ., .., BOOTX64.EFI
    boot_dir = (
        dir_entry(b".          ", 0x10, 4, 0)
        + dir_entry(b"..         ", 0x10, 3, 0)
        + dir_entry(b"BOOTX64 EFI", 0x20, efi_first_cluster, efi_size)
    )
    write_cluster(4, pad_sector(boot_dir))

    # File data starting at cluster 5
    write_cluster(efi_first_cluster, efi_data)

    return bytes(part)


def build_blank_rsfs() -> bytes:
    """Return an initialized, empty RSFS v1 partition for the dev image.

    The kernel deliberately does not auto-format unknown physical volumes; this
    host-side image builder is the explicit QEMU development path that prepares
    a valid superblock/FAT/directory layout so first boot can create accounts.
    """
    total_blocks = RSFS_SECTORS
    fat_blocks = (total_blocks * 4 + SECTOR_SIZE - 1) // SECTOR_SIZE
    fat_start = 1
    dir_start = fat_start + fat_blocks
    dir_blocks = 64
    data_start = dir_start + dir_blocks
    data_blocks = total_blocks - data_start
    part = bytearray(total_blocks * SECTOR_SIZE)
    sb = bytearray(SECTOR_SIZE)
    struct.pack_into(
        "<4s11I",
        sb,
        0,
        b"RSFS",          # magic
        1,                # version
        SECTOR_SIZE,      # block size
        total_blocks,
        fat_start,
        fat_blocks,
        dir_start,
        dir_blocks,
        data_start,
        data_blocks,
        64,               # directory entry size
        0,                # reserved
    )
    label = b"RustOS RSFS"
    sb[48:48 + len(label)] = label
    part[0:SECTOR_SIZE] = sb
    return bytes(part)


def main() -> None:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} BOOTX64.EFI OUTPUT.IMG", file=sys.stderr)
        sys.exit(1)

    efi_path = Path(sys.argv[1])
    out_path = Path(sys.argv[2])
    efi_data = efi_path.read_bytes()

    primary_hdr, backup_hdr, entries = build_gpt()
    mbr = build_protective_mbr()
    fat32 = build_fat32(efi_data)

    # Preserve an existing RSFS partition across rebuilds so user files
    # survive `./build.sh`.
    rsfs_data = None
    if out_path.exists():
        try:
            with out_path.open("rb") as old:
                old.seek(RSFS_START * SECTOR_SIZE)
                data = old.read(RSFS_SECTORS * SECTOR_SIZE)
            if len(data) == RSFS_SECTORS * SECTOR_SIZE and data[:4] == b"RSFS":
                rsfs_data = data
        except OSError:
            rsfs_data = None
    if rsfs_data is None:
        rsfs_data = build_blank_rsfs()

    with out_path.open("wb") as f:
        f.truncate(TOTAL_SECTORS * SECTOR_SIZE)
        f.seek(0)
        f.write(mbr)
        f.write(primary_hdr)
        f.write(entries)
        f.seek(PART_START * SECTOR_SIZE)
        f.write(fat32)
        f.seek(RSFS_START * SECTOR_SIZE)
        f.write(rsfs_data)
        f.seek((TOTAL_SECTORS - 33) * SECTOR_SIZE)
        f.write(entries)
        f.write(backup_hdr)


if __name__ == "__main__":
    main()
