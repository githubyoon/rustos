#!/usr/bin/env python3
"""Build a UEFI-bootable ISO 9660 image for RustOS.

The image contains a small FAT16 El Torito boot image holding
EFI/BOOT/BOOTX64.EFI, plus a visible copy at the same path on the ISO and a
README.TXT.  ISO 9660 creation uses mkisofs/genisoimage/xorriso (VMware's
bundled mkisofs works); the El Torito validation entry is then patched to use
the EFI platform id (0xEF) and the full boot image sector count.
"""

from __future__ import annotations

import os
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

SECTOR = 512
SPC = 1
RESERVED = 1
NFATS = 2
ROOT_ENTRIES = 512
ROOT_SECTORS = (ROOT_ENTRIES * 32 + SECTOR - 1) // SECTOR
BOOT_IMAGE_SECTORS = 8192  # 4 MiB FAT16 boot image (valid FAT16 cluster count)

README = """RustOS v0.3 - UEFI bootable ISO
================================

This CD boots on UEFI systems through an El Torito (EFI platform) FAT16
boot image containing EFI/BOOT/BOOTX64.EFI.

The ISO carries no RSFS disk partition, so the shell starts with
"[warn] RSFS: RSFS is not mounted" and the file-system commands are
unavailable.  The shell and the graphical desktop otherwise work.

For persistent RSFS storage use RustOS.vmdk / RustOS.vmx in VMware, or
rustos-efi.img with QEMU.
"""


def find_mkisofs() -> list[str]:
    candidates: list[list[str]] = []
    env = os.environ.get("MKISOFS")
    if env:
        candidates.append(env.split())
    for name in ("mkisofs", "genisoimage"):
        path = shutil.which(name)
        if path:
            candidates.append([path])
    xorriso = shutil.which("xorriso")
    if xorriso:
        candidates.append([xorriso, "-as", "mkisofs"])
    vmware = Path("/usr/lib/vmware/bin/mkisofs")
    if vmware.is_file():
        candidates.append([str(vmware)])
    for cmd in candidates:
        try:
            r = subprocess.run(cmd + ["--version"], stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL, timeout=5)
            if r.returncode == 0:
                return cmd
        except (OSError, subprocess.SubprocessError):
            pass
    raise SystemExit("error: mkisofs / genisoimage / xorriso not found "
                     "(set MKISOFS or install one)")


def fat_entry(name: bytes, attr: int, cluster: int, size: int) -> bytes:
    """32-byte FAT short directory entry (8.3 name, already space padded)."""
    assert len(name) == 11
    return struct.pack(
        "<11sBBBHHHHHHHI",
        name, attr, 0, 0, 0, 0, 0,
        (cluster >> 16) & 0xFFFF, 0, 0, cluster & 0xFFFF, size,
    )


def build_boot_fat(efi: bytes) -> bytes:
    total = BOOT_IMAGE_SECTORS
    fat_sectors = 1
    while True:
        data_start = RESERVED + NFATS * fat_sectors + ROOT_SECTORS
        clusters = (total - data_start) // SPC
        need = ((clusters + 2) * 2 + SECTOR - 1) // SECTOR
        if need <= fat_sectors:
            break
        fat_sectors = need
    data_start = RESERVED + NFATS * fat_sectors + ROOT_SECTORS
    clusters = (total - data_start) // SPC
    if not (4085 <= clusters <= 65524):
        raise SystemExit(f"internal error: FAT16 cluster count {clusters} out of range")
    if 4 + (len(efi) + SPC * SECTOR - 1) // (SPC * SECTOR) >= clusters:
        raise SystemExit("error: BOOTX64.EFI does not fit in FAT16 boot image")

    img = bytearray(total * SECTOR)

    bpb = bytearray(SECTOR)
    bpb[0:3] = b"\xEB\x3C\x90"
    bpb[3:11] = b"RUSTOS  "
    struct.pack_into(
        "<HBHBHHBHHHII", bpb, 11,
        SECTOR, SPC, RESERVED, NFATS, ROOT_ENTRIES, total, 0xF8,
        fat_sectors, 63, 255, 0, 0,
    )
    struct.pack_into(
        "<BBBI11s8s", bpb, 36,
        0x80, 0, 0x29, 0x52545331, b"RUSTOS EFI ", b"FAT16   ",
    )
    bpb[510:512] = b"\x55\xAA"
    img[0:SECTOR] = bpb

    fat = [0] * (fat_sectors * SECTOR // 2)
    fat[0] = 0xFFF8
    fat[1] = 0xFFFF
    fat[2] = 0xFFFF  # /EFI
    fat[3] = 0xFFFF  # /EFI/BOOT
    ncl = (len(efi) + SPC * SECTOR - 1) // (SPC * SECTOR)
    for i in range(ncl):
        fat[4 + i] = 0xFFFF if i == ncl - 1 else 4 + i + 1
    fat_bytes = struct.pack(f"<{len(fat)}H", *fat)
    for f in range(NFATS):
        off = (RESERVED + f * fat_sectors) * SECTOR
        img[off:off + len(fat_bytes)] = fat_bytes

    def cluster_off(c: int) -> int:
        return (data_start + (c - 2) * SPC) * SECTOR

    root_off = (RESERVED + NFATS * fat_sectors) * SECTOR
    root = (fat_entry(b"RUSTOS EFI ", 0x08, 0, 0)
            + fat_entry(b"EFI        ", 0x10, 2, 0))
    img[root_off:root_off + len(root)] = root

    efi_dir = (fat_entry(b".          ", 0x10, 2, 0)
               + fat_entry(b"..         ", 0x10, 0, 0)
               + fat_entry(b"BOOT       ", 0x10, 3, 0))
    img[cluster_off(2):cluster_off(2) + len(efi_dir)] = efi_dir

    boot_dir = (fat_entry(b".          ", 0x10, 3, 0)
                + fat_entry(b"..         ", 0x10, 2, 0)
                + fat_entry(b"BOOTX64 EFI", 0x20, 4, len(efi)))
    img[cluster_off(3):cluster_off(3) + len(boot_dir)] = boot_dir

    off = cluster_off(4)
    img[off:off + len(efi)] = efi
    return bytes(img)


def patch_eltorito_efi(iso: bytearray, boot_img: bytes) -> None:
    # Locate the El Torito boot record volume descriptor and its catalog LBA.
    catalog_lba = None
    for lba in range(16, 64):
        off = lba * 2048
        if off + 2048 > len(iso):
            break
        sec = iso[off:off + 2048]
        if sec[0] == 0x00 and sec[1:6] == b"CD001" and sec[7:30] == b"EL TORITO SPECIFICATION":
            catalog_lba = struct.unpack_from("<I", iso, off + 71)[0]
            break
    if catalog_lba is None:
        raise SystemExit("error: El Torito boot record not found in ISO")

    off = catalog_lba * 2048
    if off + 64 > len(iso):
        raise SystemExit("error: El Torito catalog outside ISO")
    if iso[off] != 0x01 or iso[off + 30:off + 32] != b"\x55\xAA":
        raise SystemExit("error: invalid El Torito validation entry")
    if sum(struct.unpack_from("<16H", iso, off)) % 65536 != 0:
        raise SystemExit("error: invalid El Torito validation checksum")
    if iso[off + 32] != 0x88 or iso[off + 33] != 0:
        raise SystemExit("error: unexpected El Torito initial boot entry")

    boot_lba = struct.unpack_from("<I", iso, off + 32 + 8)[0]
    if bytes(iso[boot_lba * 2048:boot_lba * 2048 + len(boot_img)]) != boot_img:
        raise SystemExit("error: El Torito boot image LBA does not match boot image")

    # Platform ID 0xEF = EFI; recompute the validation checksum.
    iso[off + 1] = 0xEF
    struct.pack_into("<H", iso, off + 28, 0)
    words = struct.unpack_from("<16H", iso, off)
    struct.pack_into("<H", iso, off + 28, (-sum(words)) & 0xFFFF)

    # Load the whole FAT image, not just a few sectors.
    struct.pack_into("<H", iso, off + 32 + 6, BOOT_IMAGE_SECTORS)


def main() -> None:
    if len(sys.argv) not in (3, 4):
        print(f"usage: {sys.argv[0]} BOOTX64.EFI OUTPUT.iso [VOLID]", file=sys.stderr)
        sys.exit(1)

    efi_path = Path(sys.argv[1]).resolve()
    out_path = Path(sys.argv[2]).resolve()
    volid = sys.argv[3] if len(sys.argv) == 4 else "RUSTOS"
    if not efi_path.is_file():
        raise SystemExit(f"error: {efi_path} not found")
    out_path.parent.mkdir(parents=True, exist_ok=True)

    efi = efi_path.read_bytes()
    boot_img = build_boot_fat(efi)
    mkisofs = find_mkisofs()

    with tempfile.TemporaryDirectory(prefix="rustos-iso-") as td:
        root = Path(td)
        (root / "efi_boot.img").write_bytes(boot_img)
        (root / "README.TXT").write_text(README, encoding="ascii")
        efi_dir = root / "EFI" / "BOOT"
        efi_dir.mkdir(parents=True)
        (efi_dir / "BOOTX64.EFI").write_bytes(efi)

        cmd = mkisofs + [
            "-quiet", "-R", "-J", "-V", volid,
            "-b", "efi_boot.img", "-no-emul-boot",
            "-boot-load-size", str(BOOT_IMAGE_SECTORS),
            "-hide", "efi_boot.img",
            "-o", str(out_path), str(root),
        ]
        subprocess.run(cmd, check=True)

    iso = bytearray(out_path.read_bytes())
    patch_eltorito_efi(iso, boot_img)
    out_path.write_bytes(iso)

    print(f"Built: {out_path}")
    print(f"  size       : {len(iso)} bytes")
    print(f"  boot image : {len(boot_img)} bytes ({BOOT_IMAGE_SECTORS} sectors, FAT16, platform 0xEF)")


if __name__ == "__main__":
    main()
