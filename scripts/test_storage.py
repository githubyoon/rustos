#!/usr/bin/env python3
"""QEMU/OVMF storage verification matrix for RustOS.

Builds disposable GPT + FAT32 boot images and RSFS test volumes, then boots
the current target/esp/EFI/BOOT/BOOTX64.EFI headlessly under QEMU/OVMF and
drives the shell over COM1.  The tests cover legacy ATA PIO, UEFI Block I/O
on NVMe/AHCI/USB, the native PCIe NVMe fallback after ExitBootServices, USB HID
boot keyboard/mouse input, separate boot/data disks, 512-byte/2Kn/4Kn media,
read-only CD-ROM, removable-media swaps, explicit format safety, I/O error
injection, flush failures, and the ExitBootServices boundary.

The native NVMe cases build a separate debug EFI with the
`force-native-nvme` Cargo feature (or use `RUSTOS_NATIVE_NVME_EFI` if set) so
the firmware NVMe Block I/O handles are ignored and the native fallback is
exercised. One case also hotplugs NVMe behind a PCIe root port after
`ExitBootServices()` and checks that `storage rescan` assigns its BAR and
finds the controller.

The generated RSFS fixtures contain no account database or credentials; tests
that need a shell without first-boot setup use an unformatted partition or a
read-only volume.  Output is checked with simple substring assertions and host
side RSFS parsing.

Usage:
    python3 scripts/test_storage.py [TEST_NAME ...]
    python3 scripts/test_storage.py --list
"""

from __future__ import annotations

import importlib.util
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import uuid
import zlib
from pathlib import Path

sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parent.parent
EFI = ROOT / "target" / "esp" / "EFI" / "BOOT" / "BOOTX64.EFI"

SECTOR = 512
RSFS_BLOCKS = 65536
RSFS_BYTES = RSFS_BLOCKS * SECTOR
RSFS_FAT_START = 1
RSFS_FAT_BLOCKS = 512
RSFS_DIR_START = 513
RSFS_DIR_BLOCKS = 64
RSFS_DATA_START = 577

OVMF_CANDIDATES = [
    (
        Path("/usr/share/edk2/x64/OVMF_CODE.4m.fd"),
        Path("/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
    ),
    (
        Path("/usr/share/OVMF/OVMF_CODE.fd"),
        Path("/usr/share/OVMF/OVMF_VARS.fd"),
    ),
    (
        Path("/usr/share/edk2/ovmf/OVMF_CODE.fd"),
        Path("/usr/share/edk2/ovmf/OVMF_VARS.fd"),
    ),
]


def load_mkimg():
    path = ROOT / "scripts" / "mkimg.py"
    spec = importlib.util.spec_from_file_location("rustos_mkimg", path)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


MKIMG = load_mkimg()


def find_ovmf() -> tuple[Path, Path]:
    env_code = os.environ.get("OVMF_CODE")
    env_vars = os.environ.get("OVMF_VARS")
    if env_code and env_vars:
        return Path(env_code), Path(env_vars)
    for code, variables in OVMF_CANDIDATES:
        if code.is_file() and variables.is_file():
            return code, variables
    raise RuntimeError(
        "OVMF firmware not found; set OVMF_CODE and OVMF_VARS or install edk2-ovmf"
    )


def gpt_header(
    current: int,
    backup: int,
    entries_lba: int,
    first_usable: int,
    last_usable: int,
    disk_guid: uuid.UUID,
    entries_crc: int,
) -> bytes:
    hdr = bytearray(92)
    import struct

    struct.pack_into(
        "<8sIIIIQQQQ16sQIII",
        hdr,
        0,
        b"EFI PART",
        0x0001_0000,
        92,
        0,
        0,
        current,
        backup,
        first_usable,
        last_usable,
        disk_guid.bytes_le,
        entries_lba,
        128,
        128,
        entries_crc,
    )
    import struct as _struct

    _struct.pack_into("<I", hdr, 16, zlib.crc32(hdr) & 0xFFFF_FFFF)
    return bytes(hdr)


def make_entries(parts) -> bytes:
    import struct

    entries = bytearray(128 * 128)
    for i, (type_guid, unique_guid, start, end, name) in enumerate(parts):
        encoded_name = name.encode("utf-16le")
        encoded_name += b"\0" * (72 - len(encoded_name))
        entries[i * 128 : (i + 1) * 128] = struct.pack(
            "<16s16sQQQ72s",
            type_guid.bytes_le,
            unique_guid.bytes_le,
            start,
            end,
            0,
            encoded_name,
        )
    return bytes(entries)


def gpt_disk(parts, total_lbs: int, lbs: int) -> bytearray:
    import struct

    assert lbs >= 512 and lbs % 512 == 0 and (lbs & (lbs - 1)) == 0
    entries = make_entries(parts)
    entries_lbs = (len(entries) + lbs - 1) // lbs
    entries_crc = zlib.crc32(entries) & 0xFFFF_FFFF
    disk = bytearray(total_lbs * lbs)

    mbr = bytearray(SECTOR)
    mbr[446:462] = struct.pack(
        "<BBBBBBBBII",
        0,
        0,
        2,
        0,
        0xEE,
        0xFF,
        0xFF,
        0xFF,
        1,
        min(total_lbs - 1, 0xFFFF_FFFF),
    )
    mbr[510:512] = b"\x55\xAA"
    disk[0:SECTOR] = mbr

    first_usable = 2 + entries_lbs
    last_usable = total_lbs - 1 - entries_lbs - 1
    assert last_usable >= first_usable

    disk_guid = uuid.UUID("52555354-4F53-4546-4900-0000000000A1")
    primary = gpt_header(
        1,
        total_lbs - 1,
        2,
        first_usable,
        last_usable,
        disk_guid,
        entries_crc,
    )
    backup_entries_lba = total_lbs - 1 - entries_lbs
    backup = gpt_header(
        total_lbs - 1,
        1,
        backup_entries_lba,
        first_usable,
        last_usable,
        disk_guid,
        entries_crc,
    )
    disk[1 * lbs : 1 * lbs + len(primary)] = primary
    disk[2 * lbs : 2 * lbs + len(entries)] = entries
    disk[(total_lbs - 1) * lbs : (total_lbs - 1) * lbs + len(backup)] = backup
    disk[
        backup_entries_lba * lbs : backup_entries_lba * lbs + len(entries)
    ] = entries
    return disk


def write_at(disk: bytearray, lbs: int, lba: int, data: bytes) -> None:
    off = lba * lbs
    disk[off : off + len(data)] = data


def build_bootonly(efi: bytes) -> bytes:
    fat = MKIMG.build_fat32(efi)
    part_start = 2048
    part_blocks = len(fat) // SECTOR
    part_end = part_start + part_blocks - 1
    total = part_end + 1 + 34
    parts = [
        (
            MKIMG.ESP_TYPE_GUID,
            uuid.UUID("52555354-4F53-4546-4900-0000000000A2"),
            part_start,
            part_end,
            "EFI System Partition",
        )
    ]
    disk = gpt_disk(parts, total, SECTOR)
    write_at(disk, SECTOR, part_start, fat)
    return bytes(disk)


def build_data_disk(rsfs: bytes, lbs: int) -> bytes:
    assert len(rsfs) == RSFS_BYTES
    part_blocks = len(rsfs) // lbs
    part_start = 2048
    part_end = part_start + part_blocks - 1
    entries_lbs = (128 * 128 + lbs - 1) // lbs
    total = part_end + entries_lbs + 3
    parts = [
        (
            MKIMG.RSFS_TYPE_GUID,
            uuid.UUID("52555354-4F53-4546-4900-0000000000A3"),
            part_start,
            part_end,
            "RustOS RSFS",
        )
    ]
    disk = gpt_disk(parts, total, lbs)
    write_at(disk, lbs, part_start, rsfs)
    return bytes(disk)


def build_legacy_ata_image(efi: bytes, rsfs: bytes) -> bytes:
    """GPT image with ESP + RSFS at the normal development-image offsets."""
    fat = MKIMG.build_fat32(efi)
    parts = [
        (
            MKIMG.ESP_TYPE_GUID,
            uuid.UUID("52555354-4F53-4546-4900-0000000000A4"),
            MKIMG.PART_START,
            MKIMG.PART_END,
            "EFI System Partition",
        ),
        (
            MKIMG.RSFS_TYPE_GUID,
            uuid.UUID("52555354-4F53-4546-4900-0000000000A5"),
            MKIMG.RSFS_START,
            MKIMG.RSFS_END,
            "RustOS RSFS",
        ),
    ]
    disk = gpt_disk(parts, MKIMG.TOTAL_SECTORS, SECTOR)
    write_at(disk, SECTOR, MKIMG.PART_START, fat)
    write_at(disk, SECTOR, MKIMG.RSFS_START, rsfs)
    return bytes(disk)


def build_rsfs(files: dict[str, bytes]) -> bytes:
    import struct

    part = bytearray(RSFS_BYTES)
    sb = bytearray(SECTOR)
    struct.pack_into(
        "<4s11I",
        sb,
        0,
        b"RSFS",
        1,
        SECTOR,
        RSFS_BLOCKS,
        RSFS_FAT_START,
        RSFS_FAT_BLOCKS,
        RSFS_DIR_START,
        RSFS_DIR_BLOCKS,
        RSFS_DATA_START,
        RSFS_BLOCKS - RSFS_DATA_START,
        64,
        0,
    )
    label = b"RustOS RSFS"
    sb[48 : 48 + len(label)] = label
    part[0:SECTOR] = sb

    fat = [0] * RSFS_BLOCKS
    next_block = RSFS_DATA_START
    dir_entries = bytearray(RSFS_DIR_BLOCKS * SECTOR)
    for slot, (name, data) in enumerate(files.items()):
        raw_name = name.encode("ascii")
        assert 0 < len(raw_name) <= 32 and len(data) < SECTOR
        block = next_block
        next_block += 1
        fat[block] = 0xFFFF_FFFF
        part[block * SECTOR : block * SECTOR + len(data)] = data
        entry = bytearray(64)
        entry[: len(raw_name)] = raw_name
        struct.pack_into("<II", entry, 32, len(data), block)
        entry[40] = 1
        struct.pack_into("<H", entry, 49, 0o644)
        struct.pack_into("<I", entry, 52, 0)
        struct.pack_into("<I", entry, 56, 0)
        struct.pack_into("<I", entry, 60, 0)
        dir_entries[slot * 64 : (slot + 1) * 64] = entry

    fat_off = RSFS_FAT_START * SECTOR
    for i, value in enumerate(fat):
        struct.pack_into("<I", part, fat_off + i * 4, value)
    dir_off = RSFS_DIR_START * SECTOR
    part[dir_off : dir_off + len(dir_entries)] = dir_entries
    return bytes(part)


def rsfs_read_file(image: bytes, lbs: int, part_start_lba: int, name: str):
    import struct

    off = part_start_lba * lbs
    part = image[off : off + RSFS_BYTES]
    assert len(part) == RSFS_BYTES and part[:4] == b"RSFS", "invalid RSFS fixture"
    fat_off = RSFS_FAT_START * SECTOR
    dir_off = RSFS_DIR_START * SECTOR
    for slot in range(512):
        entry = part[dir_off + slot * 64 : dir_off + (slot + 1) * 64]
        if not (entry[40] & 1):
            continue
        entry_name = entry[:32].split(b"\0", 1)[0].decode("ascii", "replace")
        if entry_name != name:
            continue
        size, first = struct.unpack_from("<II", entry, 32)
        out = bytearray()
        block = first
        guard = 0
        while block != 0 and block != 0xFFFF_FFFF and len(out) < size:
            assert RSFS_DATA_START <= block < RSFS_BLOCKS
            out += part[block * SECTOR : (block + 1) * SECTOR]
            block = struct.unpack_from("<I", part, fat_off + block * 4)[0]
            guard += 1
            assert guard < RSFS_BLOCKS
        return bytes(out[:size])
    return None


def wait_for(path: Path, timeout: float = 5.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if path.exists():
            return
        time.sleep(0.02)
    raise RuntimeError(f"timed out waiting for {path}")


class QemuSession:
    def __init__(self, workdir: Path, args: list[str], monitor: bool = False):
        self.workdir = workdir
        self.ovmf_code, self.ovmf_vars = find_ovmf()
        selftest = args is not None
        assert selftest
        self.serial_path = workdir / f"serial-{time.time_ns()}.sock"
        self.monitor_path = workdir / f"monitor-{time.time_ns()}.sock"
        vars_copy = workdir / f"OVMF_VARS-{time.time_ns()}.fd"
        shutil.copy(self.ovmf_vars, vars_copy)
        self.stderr_path = workdir / f"qemu-{time.time_ns()}.err"
        cmd = [
            "qemu-system-x86_64",
            "-m",
            "512M",
            "-vga",
            "std",
            "-display",
            "none",
            "-net",
            "none",
            "-serial",
            f"unix:{self.serial_path},server=on,wait=off",
            "-drive",
            f"if=pflash,format=raw,readonly=on,file={self.ovmf_code}",
            "-drive",
            f"if=pflash,format=raw,file={vars_copy}",
        ]
        if monitor:
            cmd += ["-monitor", f"unix:{self.monitor_path},server=on,wait=off"]
        cmd += args
        self.stderr_file = self.stderr_path.open("wb")
        self.proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=self.stderr_file,
        )
        wait_for(self.serial_path)
        self.serial = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.serial.connect(str(self.serial_path))
        self.serial.settimeout(0.05)
        self.mon = None
        if monitor:
            wait_for(self.monitor_path)
            self.mon = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            self.mon.connect(str(self.monitor_path))
            self.mon.settimeout(0.05)
        self.buf = bytearray()

    def pump(self, duration: float) -> None:
        deadline = time.time() + duration
        while time.time() < deadline:
            try:
                chunk = self.serial.recv(65536)
                if not chunk:
                    break
                self.buf += chunk
            except socket.timeout:
                pass
            except ConnectionResetError:
                break

    def pump_until(self, predicate, timeout: float) -> bool:
        deadline = time.time() + timeout
        while time.time() < deadline:
            if predicate():
                return True
            try:
                chunk = self.serial.recv(65536)
                if chunk:
                    self.buf += chunk
                    continue
            except socket.timeout:
                pass
            except ConnectionResetError:
                return predicate()
        return predicate()

    def text(self) -> str:
        return bytes(self.buf).decode("utf-8", "replace")

    def wait_prompt(self, timeout: float = 20.0) -> bool:
        if not self.pump_until(lambda: b"$ " in self.buf, timeout):
            return False
        self.pump(0.2)
        return True

    def run(self, command: str, expect_prompt: bool = True, timeout: float = 20.0) -> None:
        before = self.buf.count(b"$ ")
        try:
            self.serial.sendall((command + "\r").encode())
        except BrokenPipeError:
            return
        if not expect_prompt:
            self.pump(0.8)
            return
        self.pump_until(lambda: self.buf.count(b"$ ") > before, timeout)
        self.pump(0.15)

    def hmp(self, command: str) -> None:
        assert self.mon is not None
        self.mon.sendall((command + "\n").encode())
        deadline = time.time() + 1.0
        while time.time() < deadline:
            try:
                self.mon.recv(65536)
                break
            except socket.timeout:
                pass
        time.sleep(0.4)

    def finish(self) -> tuple[str, str]:
        try:
            self.serial.close()
        except OSError:
            pass
        if self.mon is not None:
            try:
                self.mon.close()
            except OSError:
                pass
        try:
            self.proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        self.stderr_file.close()
        stderr = self.stderr_path.read_text("utf-8", "replace")
        for path in (
            self.serial_path,
            self.monitor_path,
        ):
            try:
                path.unlink()
            except FileNotFoundError:
                pass
        return self.text(), stderr


class Failure(Exception):
    pass


def require(condition: bool, message: str, text: str = "") -> None:
    if not condition:
        if text:
            raise Failure(f"{message}\n--- serial tail ---\n{text[-3000:]}")
        raise Failure(message)


def run_test(name: str, fn, workdir: Path) -> None:
    case = workdir / name
    case.mkdir()
    fn(case)
    print(f"PASS {name}")


def boot_test(
    case: Path,
    args: list[str],
    commands: list[str],
    monitor: bool = False,
    timeout: float = 20.0,
) -> tuple[str, str]:
    session = QemuSession(case, args, monitor=monitor)
    try:
        ok = session.wait_prompt(timeout)
        if not ok:
            text, stderr = session.finish()
            raise Failure(
                "shell prompt not reached\n--- serial tail ---\n"
                + text[-3000:]
                + "\n--- qemu stderr ---\n"
                + stderr[-2000:]
            )
        for command in commands:
            if isinstance(command, tuple):
                action, value = command
                if action == "hmp":
                    session.hmp(value)
                elif action == "run":
                    session.run(value)
                elif action == "run_no_prompt":
                    session.run(value, expect_prompt=False)
            else:
                session.run(command)
        content = session.text()
        session.run("shutdown", expect_prompt=False)
        text, stderr = session.finish()
        return text, stderr
    except Exception:
        try:
            session.finish()
        except Exception:
            pass
        raise


def disk_args(path: Path, dev: str = "boot", bus: str = "ide.0") -> list[str]:
    return [
        "-drive",
        f"if=none,id={dev},format=raw,file={path}",
        "-device",
        f"ide-hd,drive={dev},bus={bus}",
    ]


def cd_args(path: Path) -> list[str]:
    return [
        "-drive",
        f"if=none,id=cd,media=cdrom,readonly=on,format=raw,file={path}",
        "-device",
        "ide-cd,drive=cd,bus=ide.1",
    ]


def legacy_ata_boundary(case: Path) -> None:
    efi = EFI.read_bytes()
    img = case / "ata-unformatted.img"
    img.write_bytes(
        build_legacy_ata_image(efi, bytes(RSFS_BYTES))
    )
    text, stderr = boot_test(
        case,
        ["-machine", "pc"] + disk_args(img),
        [
            "storage",
            "cat /missing",
            "format",
            "save hello.txt legacy-ata",
            "sync",
            "cat hello.txt",
            "storage",
            "storage rescan",
            "cat hello.txt",
            "df",
        ],
    )
    require("exiting boot services" in text, "ATA path did not exit boot services", text)
    require("RSFS is not mounted" in text, "unformatted volume was mounted/auto-formatted", text)
    require("Storage devices" in text, "storage diagnostics missing", text)
    require("ATA PIO / legacy IDE (primary master)" in text, "ATA backend not selected", text)
    require("boot services: exited" in text, "Boot Services not reported exited", text)
    require("format: formatted RSFS" in text, "explicit format failed", text)
    require("legacy-ata" in text, "saved file not readable", text)
    require("rescan complete, RSFS mounted" in text, "post-exit ATA rescan failed", text)
    require("legacy-ata" in text.split("storage rescan")[-1], "file lost after rescan", text)
    data = rsfs_read_file(img.read_bytes(), SECTOR, MKIMG.RSFS_START, "hello.txt")
    require(data == b"legacy-ata", f"host RSFS verification failed: {data!r}", text)


def missing_rsfs(case: Path) -> None:
    efi = EFI.read_bytes()
    img = case / "bootonly.img"
    img.write_bytes(build_bootonly(efi))
    text, _ = boot_test(
        case,
        ["-machine", "pc"] + disk_args(img),
        ["storage", "format", "save fail.txt x", "sync"],
    )
    require("RSFS is not mounted" in text, "missing RSFS should warn", text)
    require("no RSFS GPT partition found" in text, "missing RSFS diagnostic absent", text)
    require("format: RSFS partition not found in GPT" in text, "format did not reject non-RSFS disk", text)
    require("save: fail.txt:" in text or "not mounted" in text.lower() or "No such device" in text,
            "filesystem command did not fail cleanly without a mount", text)


def nvme_512_separate(case: Path) -> None:
    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    data = case / "data512.img"
    data.write_bytes(build_data_disk(bytes(RSFS_BYTES), SECTOR))
    text, _ = boot_test(
        case,
        [
            "-machine",
            "q35",
        ]
        + disk_args(boot)
        + [
            "-drive",
            f"if=none,id=data,format=raw,file={data}",
            "-device",
            "nvme,drive=data,serial=RUSTOSNVME512",
        ],
        [
            "storage",
            "format",
            "save nvme.txt nvme-ok",
            "sync",
            "cat nvme.txt",
            "df",
        ],
    )
    require("boot services: active" in text, "UEFI Block I/O boot kept no Boot Services", text)
    require("UEFI BlockIo / NVMe" in text, "NVMe device not reported", text)
    require("512 B blocks" in text, "512-byte NVMe block size not reported", text)
    require("nvme-ok" in text, "NVMe read/write failed", text)
    require("format: formatted RSFS" in text, "explicit format on NVMe failed", text)
    require("cat nvme.txt" in text, "NVMe cat command missing", text)
    data_bytes = rsfs_read_file(data.read_bytes(), SECTOR, 2048, "nvme.txt")
    require(data_bytes == b"nvme-ok", f"host NVMe RSFS mismatch: {data_bytes!r}", text)


def nvme_4kn_rmw(case: Path) -> None:
    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    data = case / "data4k.img"
    data.write_bytes(build_data_disk(bytes(RSFS_BYTES), 4096))
    text, _ = boot_test(
        case,
        [
            "-machine",
            "q35",
        ]
        + disk_args(boot)
        + [
            "-drive",
            f"if=none,id=data,format=raw,file={data}",
            "-device",
            "nvme,drive=data,serial=RUSTOSNVME4K,logical_block_size=4096,physical_block_size=4096",
        ],
        [
            "storage",
            "format",
            "save a.txt alpha",
            "save b.txt beta",
            "append a.txt +more",
            "sync",
            "cat a.txt",
            "cat b.txt",
            "df",
        ],
    )
    require("UEFI BlockIo / NVMe" in text, "4Kn NVMe device not reported", text)
    require("4096 B blocks" in text, "4Kn logical block size not reported", text)
    require("format: formatted RSFS" in text, "format on 4Kn failed", text)
    require("alpha+more" in text, "4Kn append/read failed", text)
    require("beta" in text, "4Kn second file failed", text)
    raw = data.read_bytes()
    got_a = rsfs_read_file(raw, 4096, 2048, "a.txt")
    got_b = rsfs_read_file(raw, 4096, 2048, "b.txt")
    require(got_a == b"alpha+more", f"4Kn a.txt mismatch: {got_a!r}", text)
    require(got_b == b"beta", f"4Kn neighboring file damaged: {got_b!r}", text)


def ahci_sata_data(case: Path) -> None:
    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    data = case / "sata512.img"
    data.write_bytes(build_data_disk(bytes(RSFS_BYTES), SECTOR))
    text, _ = boot_test(
        case,
        [
            "-machine",
            "q35",
        ]
        + disk_args(boot)
        + disk_args(data, dev="data", bus="ide.2"),
        [
            "storage",
            "format",
            "save sata.txt ahci-ok",
            "sync",
            "cat sata.txt",
        ],
    )
    require("UEFI BlockIo / SATA/AHCI" in text, "SATA/AHCI device not reported", text)
    require("ahci-ok" in text, "AHCI read/write failed", text)
    raw = data.read_bytes()
    got = rsfs_read_file(raw, SECTOR, 2048, "sata.txt")
    require(got == b"ahci-ok", f"host AHCI RSFS mismatch: {got!r}", text)


def usb_storage_data(case: Path) -> None:
    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    data = case / "usb512.img"
    data.write_bytes(build_data_disk(bytes(RSFS_BYTES), SECTOR))
    text, _ = boot_test(
        case,
        [
            "-machine",
            "q35",
            "-device",
            "qemu-xhci,id=xhci",
        ]
        + disk_args(boot)
        + [
            "-drive",
            f"if=none,id=data,format=raw,file={data}",
            "-device",
            "usb-storage,drive=data,bus=xhci.0,removable=true",
        ],
        [
            "storage",
            "format",
            "save usb.txt usb-ok",
            "sync",
            "cat usb.txt",
        ],
        timeout=25.0,
    )
    require("UEFI BlockIo / USB" in text, "USB mass-storage device not reported", text)
    require("usb-ok" in text, "USB read/write failed", text)
    raw = data.read_bytes()
    got = rsfs_read_file(raw, SECTOR, 2048, "usb.txt")
    require(got == b"usb-ok", f"host USB RSFS mismatch: {got!r}", text)


def read_only_2kn_cd(case: Path) -> None:
    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    cd = case / "cd2k.img"
    fd = build_data_disk(build_rsfs({"hello.txt": b"hello-rustos"}), 2048)
    cd.write_bytes(fd)
    text, _ = boot_test(
        case,
        ["-machine", "q35"] + disk_args(boot) + cd_args(cd),
        [
            "storage",
            "cat hello.txt",
            "save blocked.txt nope",
            "format",
            "sync",
        ],
    )
    require("read-only, removable" in text, "CD media not reported read-only/removable", text)
    require("2048 B blocks" in text, "2Kn CD block size not reported", text)
    require("hello-rustos" in text, "read-only CD file not readable", text)
    require("save: blocked.txt: Read-only file system" in text or
            "block device is read-only" in text or "Read-only file system" in text,
            "read-only write not rejected", text)
    require("format: block device is read-only" in text, "format on read-only media not rejected", text)
    require(cd.read_bytes() == fd, "read-only CD fixture was modified", text)


def removable_media_swap(case: Path) -> None:
    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    hello = case / "cd-hello.img"
    hello.write_bytes(build_data_disk(build_rsfs({"hello.txt": b"hello-rustos"}), 2048))
    blank = case / "cd-blank.img"
    blank.write_bytes(build_data_disk(build_rsfs({}), 2048))
    session = QemuSession(
        case,
        ["-machine", "q35"] + disk_args(boot) + cd_args(hello),
        monitor=True,
    )
    try:
        require(session.wait_prompt(20.0), "shell prompt not reached", session.text())
        session.run("cat hello.txt")
        session.hmp(f"change cd {blank}")
        session.run("cat hello.txt")
        session.run("save blocked.txt nope")
        session.run("storage rescan", timeout=25.0)
        session.run("cat hello.txt")
        session.run("storage")
        text = session.text()
        session.run("shutdown", expect_prompt=False)
        text, _ = session.finish()
    except Exception:
        try:
            session.finish()
        except Exception:
            pass
        raise
    require("hello-rustos" in text, "initial CD file not readable", text)
    after_change = text.split("change cd", 1)[-1]
    require("No medium found" in after_change or "Media changed" in after_change,
            "media change did not invalidate the mounted volume", text)
    require("Read-only file system" in after_change or "read-only" in after_change,
            "post-swap write not rejected", text)
    require("rescan complete, RSFS mounted" in after_change,
            "storage rescan did not remount the replaced CD", text)
    require("0 file(s)" in after_change, "replaced CD did not show empty filesystem", text)
    require("cat: hello.txt: No such file or directory" in after_change.split("rescan complete")[-1],
            "old file remained visible after rescan", text)


def io_error_injection(case: Path) -> None:
    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    cd = case / "cd-ioerr.img"
    cd.write_bytes(
        build_data_disk(
            build_rsfs(
                {
                    "pad0": b"p0",
                    "pad1": b"p1",
                    "pad2": b"p2",
                    "bad.txt": b"inject-read-error",
                    "pad3": b"p3",
                    "pad4": b"p4",
                    "pad5": b"p5",
                    "good.txt": b"other-file-ok",
                }
            ),
            2048,
        )
    )
    # Data blocks start at 577: pad0..pad2 occupy 577..579, bad.txt is 580
    # (the first sector of native 2048-byte block 145), pad3..pad5 occupy
    # 581..583 and good.txt is 584 in the following native block.  The RSFS
    # partition starts at native block 2048, so bad.txt's host 512-byte sector
    # is 2048*4 + 580 = 8772.
    conf = case / "ioerr.conf"
    conf.write_text(
        '[inject-error]\nevent = "read_aio"\nerrno = "5"\nsector = "8772"\n'
    )
    text, _ = boot_test(
        case,
        [
            "-machine",
            "q35",
        ]
        + disk_args(boot)
        + [
            "-drive",
            f"if=none,id=cd,media=cdrom,readonly=on,format=raw,file=blkdebug:{conf}:{cd}",
            "-device",
            "ide-cd,drive=cd,bus=ide.1",
        ],
        ["cat bad.txt", "cat good.txt", "storage"],
    )
    require("cat: bad.txt: Input/output error" in text,
            "injected read error not reported cleanly", text)
    require("other-file-ok" in text, "unaffected file read failed", text)
    require("Storage devices" in text and "read-only" in text,
            "storage diagnostics missing after I/O error", text)


def flush_error_injection(case: Path) -> None:
    efi = EFI.read_bytes()
    img = case / "ata-unformatted.img"
    img.write_bytes(build_legacy_ata_image(efi, bytes(RSFS_BYTES)))
    conf = case / "flusherr.conf"
    # Inject a single flush failure so the test also verifies the filesystem
    # stays usable after the error is reported by `sync`.
    conf.write_text(
        '[inject-error]\nevent = "flush_to_disk"\nerrno = "5"\nonce = "on"\n'
    )
    text, _ = boot_test(
        case,
        ["-machine", "pc"]
        + [
            "-drive",
            f"if=none,id=boot,format=raw,file=blkdebug:{conf}:{img}",
            "-device",
            "ide-hd,drive=boot,bus=ide.0",
        ],
        ["format", "save flushed.txt ok", "sync", "cat flushed.txt", "storage"],
    )
    require("exiting boot services" in text, "ATA test did not exit Boot Services", text)
    require("sync: disk cache flush failed: block device I/O error" in text,
            "injected flush error not reported by sync", text)
    require("saved flushed.txt (2 bytes)" in text,
            "save failed before the injected flush error", text)
    after_sync = text.split("disk cache flush failed")[-1]
    require("ok" in after_sync,
            "filesystem remained unusable after flush error", text)
    data = rsfs_read_file(img.read_bytes(), SECTOR, MKIMG.RSFS_START, "flushed.txt")
    require(data == b"ok", f"host RSFS verification after flush error failed: {data!r}", text)


def usb_hid_input(case: Path) -> None:
    """QEMU/OVMF USB HID boot keyboard + mouse through EFI_USB_IO_PROTOCOL."""
    import re

    efi = EFI.read_bytes()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    session = QemuSession(
        case,
        ["-machine", "pc,i8042=off,vmport=off", "-device", "qemu-xhci,id=xhci"]
        + disk_args(boot)
        + [
            "-device", "usb-kbd,bus=xhci.0,id=usb-kbd",
            "-device", "usb-mouse,bus=xhci.0,id=usb-mouse",
        ],
        monitor=True,
    )
    try:
        require(session.wait_prompt(25.0), "USB HID boot did not reach the shell prompt")
        text = session.text()
        require("[input] USB HID keyboard" in text, "USB keyboard not detected via UsbIo", text)
        require("[input] USB HID mouse" in text, "USB mouse not detected via UsbIo", text)
        require("USB HID input: 1 keyboard(s), 1 mouse(s)" in text,
                "USB HID input was not activated", text)
        require("USB HID input, Boot Services retained" in text,
                "USB HID boot did not retain Boot Services", text)

        session.run("info")
        text = session.text()
        require("UEFI Boot Services retained" in text,
                "info did not report retained Boot Services", text)
        require("kb irqs     : 0" in text, "PS/2 keyboard unexpectedly active", text)
        cursor_before = re.findall(r"cursor\s+: \((\d+), (\d+)\)", text)
        require(cursor_before, "initial cursor position missing from info", text)
        x0, y0 = map(int, cursor_before[-1])

        # Type the whole command through the emulated USB boot keyboard (no
        # serial bytes) and let the shell execute it.
        prompt_count = session.buf.count(b"$ ")
        for key in ("i", "n", "f", "o", "ret"):
            session.hmp(f"sendkey {key}")
        require(session.pump_until(lambda: session.buf.count(b"$ ") > prompt_count, 12.0),
                "USB keyboard input did not execute the command", session.text())
        session.pump(0.2)
        typed = session.text()
        kbd = re.findall(r"usb kbd\s+: (\d+) reports, (\d+) key event\(s\)", typed)
        require(kbd and int(kbd[-1][0]) > 0 and int(kbd[-1][1]) >= 5,
                "USB keyboard reports/events were not counted", typed)

        # Move the cursor with the emulated USB mouse and verify the relative
        # delta through the shell's info output.
        session.hmp("mouse_move 40 25")
        session.pump(0.5)
        session.run("info")
        text = session.text()
        cursor_after = re.findall(r"cursor\s+: \((\d+), (\d+)\)", text)
        require(len(cursor_after) >= 2, "post-mouse cursor position missing", text)
        x1, y1 = map(int, cursor_after[-1])
        require((x1 - x0, y1 - y0) == (40, 25),
                f"USB mouse delta mismatch: {(x1 - x0, y1 - y0)} != (40, 25)", text)
        mouse = re.findall(r"usb mouse\s+: (\d+) reports, (\d+) move report\(s\)", text)
        require(mouse and int(mouse[-1][0]) > 0 and int(mouse[-1][1]) > 0,
                "USB mouse reports/moves were not counted", text)
        require("kb irqs     : 0" in text and "0 irqs" in text,
                "PS/2 input unexpectedly active during USB HID test", text)
        session.run("shutdown", expect_prompt=False)
        _, stderr = session.finish()
        require("KVM" not in stderr, "unexpected QEMU failure", stderr)
    except Exception:
        try:
            session.finish()
        except Exception:
            pass
        raise


NATIVE_EFI_CACHE: bytes | None = None


def native_nvme_efi() -> bytes:
    """Return an EFI image built with `force-native-nvme` (cached per run)."""
    global NATIVE_EFI_CACHE
    if NATIVE_EFI_CACHE is not None:
        return NATIVE_EFI_CACHE
    override = os.environ.get("RUSTOS_NATIVE_NVME_EFI")
    if override:
        NATIVE_EFI_CACHE = Path(override).read_bytes()
        return NATIVE_EFI_CACHE
    if shutil.which("cargo") is None:
        raise RuntimeError(
            "cargo not found; build with --features force-native-nvme and set "
            "RUSTOS_NATIVE_NVME_EFI"
        )
    result = subprocess.run(
        [
            "cargo",
            "build",
            "--target",
            "x86_64-unknown-uefi",
            "--features",
            "force-native-nvme",
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    if result.returncode != 0:
        raise RuntimeError(
            "native NVMe test build failed:\n" + result.stdout[-3000:]
        )
    efi = ROOT / "target" / "x86_64-unknown-uefi" / "debug" / "rustos.efi"
    if not efi.is_file():
        raise RuntimeError(f"native NVMe test EFI not found at {efi}")
    NATIVE_EFI_CACHE = efi.read_bytes()
    return NATIVE_EFI_CACHE


def native_nvme_512(case: Path) -> None:
    efi = native_nvme_efi()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    data = case / "native512.img"
    data.write_bytes(build_data_disk(bytes(RSFS_BYTES), SECTOR))
    text, _ = boot_test(
        case,
        [
            "-machine",
            "pc",
        ]
        + disk_args(boot)
        + [
            "-drive",
            f"if=none,id=data,format=raw,file={data}",
            "-device",
            "nvme,drive=data,serial=RUSTOSNATIVE512",
        ],
        [
            "storage",
            "format",
            "save nvme.txt native-ok",
            "sync",
            "cat nvme.txt",
            "storage rescan",
            "cat nvme.txt",
            "storage",
        ],
    )
    require("exiting boot services" in text, "native NVMe test did not exit Boot Services", text)
    require("boot services: exited" in text, "Boot Services not reported exited", text)
    require("Native NVMe / PCI NVMe" in text, "native NVMe backend not reported", text)
    require("512 B blocks" in text, "native 512-byte block size not reported", text)
    require("format: formatted RSFS" in text, "explicit format on native NVMe failed", text)
    require("rescan complete, RSFS mounted" in text, "native NVMe rescan/remount failed", text)
    after_rescan = text.split("rescan complete, RSFS mounted", 1)[-1]
    require("native-ok" in after_rescan, "native NVMe file lost after rescan", text)
    data_bytes = rsfs_read_file(data.read_bytes(), SECTOR, 2048, "nvme.txt")
    require(data_bytes == b"native-ok", f"host native NVMe RSFS mismatch: {data_bytes!r}", text)


def native_nvme_4kn(case: Path) -> None:
    efi = native_nvme_efi()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    data = case / "native4k.img"
    data.write_bytes(build_data_disk(bytes(RSFS_BYTES), 4096))
    text, _ = boot_test(
        case,
        [
            "-machine",
            "pc",
        ]
        + disk_args(boot)
        + [
            "-drive",
            f"if=none,id=data,format=raw,file={data}",
            "-device",
            "nvme,drive=data,serial=RUSTOSNATIVE4K,logical_block_size=4096,physical_block_size=4096",
        ],
        [
            "storage",
            "format",
            "save a.txt alpha",
            "save b.txt beta",
            "append a.txt +more",
            "sync",
            "cat a.txt",
            "cat b.txt",
        ],
    )
    require("Native NVMe / PCI NVMe" in text, "native 4Kn NVMe backend not reported", text)
    require("4096 B blocks" in text, "native 4Kn block size not reported", text)
    require("format: formatted RSFS" in text, "format on native 4Kn failed", text)
    require("alpha+more" in text, "native 4Kn append/read failed", text)
    require("beta" in text, "native 4Kn second file failed", text)
    raw = data.read_bytes()
    got_a = rsfs_read_file(raw, 4096, 2048, "a.txt")
    got_b = rsfs_read_file(raw, 4096, 2048, "b.txt")
    require(got_a == b"alpha+more", f"native 4Kn a.txt mismatch: {got_a!r}", text)
    require(got_b == b"beta", f"native 4Kn neighboring file damaged: {got_b!r}", text)


def native_nvme_hotplug(case: Path) -> None:
    """Hotplug NVMe after ExitBootServices and discover it via rescan."""
    efi = native_nvme_efi()
    boot = case / "bootonly.img"
    boot.write_bytes(build_bootonly(efi))
    data = case / "nativehot.img"
    data.write_bytes(build_data_disk(bytes(RSFS_BYTES), SECTOR))
    session = QemuSession(
        case,
        [
            "-machine",
            "pc",
        ]
        + disk_args(boot)
        + [
            "-device",
            "pcie-root-port,id=rp1,chassis=1,slot=0",
            "-drive",
            f"if=none,id=data,format=raw,file={data}",
        ],
        monitor=True,
    )
    try:
        require(session.wait_prompt(20.0), "hotplug shell prompt not reached", session.text())
        session.run("storage")
        before = session.text()
        require("boot services: exited" in before,
                "hotplug test did not exit Boot Services", before)
        require("Native NVMe / PCI NVMe" not in before,
                "NVMe present before hotplug", before)
        session.hmp(
            "device_add nvme,drive=data,serial=RUSTOSHOTPLUG,bus=rp1,id=nvme0"
        )
        session.run("storage rescan", timeout=30.0)
        session.run("format")
        session.run("save hot.txt hotplug-ok")
        session.run("sync")
        session.run("cat hot.txt")
        text = session.text()
        session.run("shutdown", expect_prompt=False)
        text, _ = session.finish()
    except Exception:
        try:
            session.finish()
        except Exception:
            pass
        raise
    after = text.split("storage rescan", 1)[-1]
    require("Native NVMe / PCI NVMe" in after,
            "hotplugged native NVMe controller not discovered", text)
    require("512 B blocks" in after,
            "hotplugged native NVMe block size not reported", text)
    require("format: formatted RSFS" in after,
            "explicit format on hotplugged native NVMe failed", text)
    require("hotplug-ok" in after, "hotplugged native NVMe I/O failed", text)
    got = rsfs_read_file(data.read_bytes(), SECTOR, 2048, "hot.txt")
    require(got == b"hotplug-ok",
            f"host hotplug native NVMe RSFS mismatch: {got!r}", text)


TESTS = [
    ("legacy_ata_boundary", legacy_ata_boundary),
    ("missing_rsfs", missing_rsfs),
    ("nvme_512_separate", nvme_512_separate),
    ("nvme_4kn_rmw", nvme_4kn_rmw),
    ("native_nvme_512", native_nvme_512),
    ("native_nvme_4kn", native_nvme_4kn),
    ("native_nvme_hotplug", native_nvme_hotplug),
    ("ahci_sata_data", ahci_sata_data),
    ("usb_storage_data", usb_storage_data),
    ("read_only_2kn_cd", read_only_2kn_cd),
    ("removable_media_swap", removable_media_swap),
    ("io_error_injection", io_error_injection),
    ("flush_error_injection", flush_error_injection),
    ("usb_hid_input", usb_hid_input),
]


def main() -> None:
    args = sys.argv[1:]
    if "--list" in args:
        for name, _ in TESTS:
            print(name)
        return
    if not EFI.is_file():
        print(f"error: {EFI} not found; run ./build.sh first", file=sys.stderr)
        sys.exit(2)
    if shutil.which("qemu-system-x86_64") is None:
        print("error: qemu-system-x86_64 not found", file=sys.stderr)
        sys.exit(2)
    selected = args or [name for name, _ in TESTS]
    known = {name for name, _ in TESTS}
    unknown = [name for name in selected if name not in known]
    if unknown:
        print(f"error: unknown test(s): {', '.join(unknown)}", file=sys.stderr)
        sys.exit(2)
    failed = []
    with tempfile.TemporaryDirectory(prefix="rustos-storage-") as tmp:
        workdir = Path(tmp)
        for name, fn in TESTS:
            if name not in selected:
                continue
            try:
                run_test(name, fn, workdir)
            except Failure as exc:
                failed.append(name)
                print(f"FAIL {name}: {exc}")
            except Exception as exc:
                failed.append(name)
                print(f"FAIL {name}: {type(exc).__name__}: {exc}")
    if failed:
        print(f"\n{len(failed)} test(s) failed: {', '.join(failed)}")
        sys.exit(1)
    print("\nAll storage tests passed.")


if __name__ == "__main__":
    main()
