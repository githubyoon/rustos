# RustOS v0.3 — a bare-metal x86_64 OS in Rust (UEFI)

[English](README.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [简体中文](README.zh-CN.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

> **Vibe coding**: RustOS is a vibe-coding project — developed through conversational AI-assisted coding, where intent and requirements are described in natural language and an AI agent writes, tests, and iterates on the implementation.

RustOS is built as a **UEFI application (`EFI/BOOT/BOOTX64.EFI`)**. OVMF/PC UEFI
firmware executes it and hands over a 32bpp linear framebuffer; from then on the
kernel directly controls the CPU, display, timers, keyboard, mouse, and disk.
Three display backends are selected automatically:

- **Bochs VBE DISPI** (QEMU `-vga std`, Bochs, VirtualBox): programs arbitrary
  `WxH` modes at runtime and terminates boot services with `ExitBootServices()`.
- **VMware SVGA II** (VMware Workstation/ESXi, 15ad:0405): programs arbitrary
  `WxH` modes through PCI BAR0 I/O registers and pushes changed framebuffer
  regions to the host using `SVGA_CMD_UPDATE` on the BAR2 command FIFO.
  `ExitBootServices()` is called, so it is not limited by the fixed mode list
  of VMware's UEFI GOP.
- **UEFI GOP** (real UEFI hardware outside VMs): keeps boot services alive and
  calls firmware `GOP->SetMode()` at runtime to switch among firmware-provided
  modes.

```
UEFI (OVMF / real firmware) -> EFI/BOOT/BOOTX64.EFI (`#[entry] fn main` in src/main.rs)
   ├─ COM1 serial + 2 MiB static heap initialization
   ├─ display backend init (prefers 1280x800)
   │    ├─ Bochs VBE present: set VBE mode, then ExitBootServices()
   │    ├─ VMware SVGA II present: configure BAR0 registers + BAR2 FIFO, then ExitBootServices()
   │    └─ otherwise (real hardware): pick GOP 32bpp mode, disable watchdog,
   │         keep Boot Services alive + snapshot memory map
   ├─ custom framebuffer console + GUI desktop init + boot banner
   ├─ disable local APIC, remap 8259 PIC (0x20..0x2F)
   ├─ GDT/TSS + IDT (exception handlers, IST double-fault stack)
   ├─ PIT 100 Hz (IRQ0) + PS/2 keyboard (IRQ1) + PS/2 mouse / vmmouse (IRQ12)
   ├─ probe storage read-only, scan GPT for an RSFS partition, and mount it (no auto-format)
   ├─ first-boot account wizard when /etc/passwd is absent (root password + first user)
   ├─ activate the first user (UID 1000, /home/<name>), or root if no user exists
   └─ GUI event loop + PS/2 keyboard / serial (COM1) shell
```

## Features

- **UEFI boot**: built as a single `BOOTX64.EFI` image using the
  `x86_64-unknown-uefi` target and the `uefi` crate. No separate assembly
  bootloader or linker script is required.
- **GUI desktop**: a custom desktop drawn directly on a 1280x800 framebuffer by
  default (window, taskbar, and app layout are recomputed on runtime resolution
  changes, and app canvases are automatically scaled down on small screens). It
  uses a modern "midnight glass" dark theme with rounded corners, soft shadows,
  and per-app accent colors; the built-in apps and the first-boot account wizard
  share the same palette for rounded cards, buttons, inputs, and lists.
  - Top status bar: rounded RustOS logo/version tile, a mouse-mode pill
    (`vmmouse abs` / `PS/2 mouse`) with a status dot, and a live CMOS RTC UTC clock
    pill (updated every second).
  - Shared window chrome: rounded midnight-glass window frame with a soft shadow,
    app-colored title icon, rounded title-bar controls with hover highlights, and
    one active app at a time. Dragging the title bar moves the window while
    preserving app state and scrollback text; `X` closes it and the Apps launcher
    reopens it. Clicking the active app button on the taskbar again hides the window
    and shows a subtle hint card pointing to the Apps button. The title bar controls minimize and
    maximize/restore it; drag the lower-right corner to resize. Double-clicking the
    title bar, or dragging it upward until the pointer reaches the top of the screen,
    toggles fullscreen: the top bar and taskbar are hidden, the window fills the display,
    and the title bar stays visible so a double-click (or the maximize/restore button)
    exits fullscreen; leaving fullscreen restores the prior normal or maximized geometry.
  - Built-in apps (open or switch from the Apps launcher on the taskbar):
    - `Terminal`: text console viewport (72x32 characters by default) and shell. Use the mouse wheel or Page Up/Down to scroll through up to 512 lines of terminal history.
      Drag over terminal text to select it; `Ctrl+Shift+C` copies to RustOS's internal clipboard and `Ctrl+Shift+V` pastes into the shell.
    - `Files`: graphical RSFS file manager. Shows the current folder path, a
      folder-first list (size/date), and `Up`/`Root`/`New Folder`/`Rename`/
      `Copy`/`Cut`/`Paste`/`Delete`/`Refresh` buttons plus paging. Click to
      select, double-click (or Enter) to enter folders, arrow-key navigation,
      Backspace to go up, and `Ctrl+C`/`Ctrl+X`/`Ctrl+V`/`Ctrl+R` shortcuts.
      Drag a file or folder onto another folder to move it; copy/paste works
      for files, while folders can be moved with drag or `Cut`/`Paste`.
      Every change is written immediately to RSFS and shared with the shell
      (folders move via `Cut`/`Paste`; only empty folders can be deleted).
    - `Paint`: draw with mouse drag on a 760x420 canvas. 12-color palette,
      S/M/L brushes, `Clear canvas`, and `Save BMP...` (the save dialog shows
      the current folder and supports entering/going up to folders, jumping to
      root, paging, creating a folder, selecting a file, and typing a file name;
      the image is encoded as 24-bit BMP and saved to RSFS, `.BMP` is appended
      when no extension is given, and `Saving...` is shown while saving). In the
      dialog, arrow keys select items/navigate folders, Enter opens/saves,
      `Ctrl+U` clears the input, Esc closes it, and the last save folder is
      remembered. The drawing is preserved across app switches.
    - `Clock`: analog clock (hour/minute/second hands, tick marks), large digital
      UTC time, date/weekday, and a seconds progress bar. Reads the RTC and
      refreshes every second.
    - `Monitor`: uptime/ticks/IRQ/packets/pointer mode/heap/RAM/video/CPU summary
      and bar graphs of recent mouse and keyboard IRQ activity.
    - `Snake`: 24x16 grid snake game. Arrow keys/WASD to move, `P` to pause, and
      Space/Enter or the `Restart` button after game over. Shows score, high
      score, and length.
    - `Settings`: control center with four sidebar tabs. `Appearance` shows live
      wallpaper presets (`Midnight`, `Aurora`, `Sunset`, `Graphite`); `Display`
      switches resolution (including an `Auto` button for the monitor/driver
      preferred mode) and UI scale (`Auto`, `100%`, `125%`, `150%`, `200%`), and
      shows detected GPU, preferred mode, and EDID monitor details;
      `Aliases` lists, adds, removes, and clears shell aliases (Enter adds from
      the input field); `About` shows account/session details and offers
      `Open Terminal`, `Reset wallpaper`, `Reset scale`, `Reboot`, and
      `Shutdown`. Changes are saved under `/config/<user>` and applied
      immediately.
  - Bottom taskbar: a floating rounded taskbar with only two dynamic buttons: an
    `Apps` launcher and, while a window is visible, the active app button (with a
    per-app color dot, hover/click highlights, and a lit active state). `Apps` opens
    the "Applications" panel with a grid of the seven apps (`Terminal`, `Files`,
    `Paint`, `Clock`, `Monitor`, `Snake`, `Settings`) and a `SYSTEM` row for `Help`,
    `Clear`, `Reboot`, and `Shutdown`; pressing `Esc` or clicking outside closes it.
    System commands switch to the terminal and run the shell command, reopening the
    window even if it is closed. The taskbar is pinned to the bottom and keeps at
    least 100% scale with 16px labels regardless of UI scale, so it remains legible
    and clickable even at `scale 50`.
  - App frames are rendered into an offscreen 1080x500 buffer and blitted at
    once; dragging copies existing pixels, so updates do not flicker. On VMware
    SVGA, only the bounding box of changed pixels is sent via `SVGA_CMD_UPDATE`,
    keeping input responsive even at 4K/5K.
- **RSFS file system**: the OS's own filesystem.
  - The development disk image contains a `RustOS RSFS` partition (32 MiB) in
    its GPT; the kernel scans GPT entries on each usable block device to find
    it. It is completely separate from the FAT32 ESP.
  - On-disk layout: superblock (`RSFS` magic/version/layout) + block chain table
    (FAT role) + shared directory entry table (512 entries of 64 bytes) + data
    blocks. Each entry stores name/size/mtime/first data block (the block chain
    lives in the FAT table) plus flags (`flags` at byte 40: bit 0 used, bit 1
    folder), parent folder ID (`parent` at byte 52, 0 for root), mode (`mode` at
    byte 49), and owner/group IDs (`uid` at byte 56, `gid` at byte 60) in bytes
    that were reserved in the original format. Flat entries from existing v1
    partitions naturally remain compatible as `parent=0` regular files with the
    default modes (`0755` folders, `0644` files), and the version stays 1. Empty
    files, large files spanning multiple blocks, and nested folders are
    supported.
  - Each entry carries Unix-style permission bits and owner/group IDs (`chmod`,
    `chown`, `chgrp`). New files default to `0644` and folders to `0755`,
    owned by the creating user; the root directory is `0755` owned by
    `root:root` (0:0). Read/write and directory search/list/create checks use
    the owner/group/other bits, root bypasses them, only the owner or root may
    `chmod`, and only root may change ownership. `ls -l` and `stat` display the
    stored permissions and IDs. `format`/`mkfs` require root.
  - Storage layer: `src/block.rs` exposes 512-byte logical sectors to RSFS over
    three backends: UEFI Block I/O (firmware-exposed NVMe, SATA/AHCI, and USB
    mass storage), legacy primary-master ATA PIO (LBA28 multi-sector
    `REP INSW/OUTSW`, kept for QEMU/IDE and paths that exit Boot Services), and
    a polling native PCIe NVMe fallback (`src/nvme.rs`) for controllers the
    firmware does not expose as usable Block I/O. Native 512-byte, 2Kn, and 4Kn
    logical-block devices are supported through a 512-byte adapter; 4Kn media
    uses read-modify-write for sub-block updates while the RSFS v1 layout stays
    unchanged. Read-only media, removable-media changes, write-cache flush, and
    I/O errors are detected and reported. UEFI Block I/O keeps Boot Services
    alive and is never called after `ExitBootServices()`; native ATA and the
    native NVMe fallback remain available on paths that exit them. The native
    NVMe driver covers one active namespace and one polling I/O queue per
    controller, a 4 KiB controller page size, an 8 KiB DMA transfer window, and
    no MSI/MSI-X, IOMMU mapping, or hot-remove/reset recovery; runtime-added
    controllers are picked up by `storage rescan` when the upstream bridge has
    a free memory window. Controllers already usable through firmware Block I/O
    are left to the firmware. Native
    AHCI/SCSI/USB controller drivers are not implemented, so those devices still
    rely on firmware UEFI Block I/O. Build with
    `./build.sh --features force-native-nvme` to exercise the native fallback
    as a test aid. USB input supports firmware-exposed HID boot keyboards and
    mice through synchronous `EFI_USB_IO_PROTOCOL` polling while Boot Services
    remain active; this path is experimental and depends on the firmware's USB
    controller and HID protocol implementation.
  - Caches the directory entry table (32 KiB) and FAT in memory, so `ls`/`stat`/
    `cat` lookups do not touch the disk; file read/write/copy transfers contiguous
    blocks in multi-sector batches. Format/mount/FAT flush also batch contiguous
    sectors, and `df` tracks used blocks incrementally. Saving/copying a 1 MiB
    `DRAW.BMP` takes only tens of milliseconds.
  - RustOS probes storage read-only at boot, scans GPT on each usable device, and
    mounts the boot disk's valid RSFS volume first (then another valid RSFS
    volume). The QEMU development image builder (`scripts/mkimg.py`) explicitly
    prepares its blank RSFS partition; a blank or unrecognized physical volume is
    left untouched and requires an explicit root `format`/`mkfs` before first
    use. Recreating the image with `./build.sh` keeps the existing RSFS partition.
  - Paths use `/`, support absolute (`/a/b`) and relative (`a/b`), `.`/`..`, and
    leading/duplicate `/`, up to 127 bytes. Each name is at most 32 bytes;
    whitespace, `/`, `\`, control characters, and `.`/`..` names are rejected.
  - From the shell, manage files/folders with `ls`, `cd`, `pwd`, `mkdir`, `rmdir`,
    `cat`, `save`, `append`, `rm`, `touch`, `cp`, `mv`, `stat`, `df`, `fsck`, and
    `format` (`mkfs`), or use the GUI `Files` app for browsing, creating folders,
    renaming, copying/moving, and deleting, or Paint's `Save BMP...` dialog to
    choose/create a folder and save under a chosen name. If a `cp`/`mv`
    destination is an existing folder, the original name is kept inside it; only
    empty folders can be `rmdir`-ed (root, the current folder, and its ancestors
    are protected, while `mv` refuses moving a folder into itself or a
    descendant). Saving over an existing file with `save` asks
    `Overwrite? [y/N]` first.
- **Resolution switching**: switch at runtime with shell `res WxH` (alias
  `resolution`) while preserving app state, redrawing windows/taskbar/terminal
  layout and scaling the Paint canvas and app views.
  - **Automatic boot resolution**: on startup, RustOS scans PCI display
    controllers (read-only) for diagnostics, ranks all UEFI GOP handles
    (preferring handles with a supported EDID timing, connected EDID metadata,
    primary console output, usable 32bpp mode, and larger area), extracts the
    monitor's native timing, manufacturer ID, product code, and name descriptor
    from `EdidActive`/`EdidDiscovered`, falls back to the firmware's active GOP
    mode if EDID is absent or unsupported, and uses `1280x800` only if neither
    fits (rounding width down to a multiple of 8 on Bochs VBE). Saved manual
    overrides in `/config/<user>/res` still apply after boot/login.
  - `res` (no argument): shows current resolution, backend, manual/auto state,
    detected preferred mode, PCI GPU vendor/ID with GOP handle count, EDID
    monitor metadata, and available modes.
  - `res auto` (`res reset`): clears the saved manual override and switches back
    to the monitor/driver preferred mode.
  - **34 presets**: 640x480, 720x480, 720x576, 800x600, 832x624, 960x540,
    960x640, 1024x600, 1024x768, 1152x864, 1280x720, 1280x768, 1280x800,
    1280x960, 1280x1024, 1360x768, 1366x768, 1400x1050, 1440x900, 1600x900,
    1600x1200, 1680x1050, 1920x1080, 1920x1200, 1920x1440, 2048x1152,
    2048x1536, 2560x1080, 2560x1440, 2560x1600, 3440x1440, 3840x2160,
    4096x2160, 5120x2880.
  - **Custom resolutions**: arbitrary `WxH` in the range 640x480..8192x8192, e.g.
    `res 1232x776`.
  - **Bochs VBE path**: `W` must be a multiple of 8 and the 32bpp framebuffer
    must fit in video memory (64 MiB in the run scripts); modes like 1366x768
    whose width is not a multiple of 8 produce a clear error because QEMU VBE
    truncates width to multiples of 8 (use `1360x768` or GOP `1366x768`
    instead). 64 MiB supports up to 5120x2880.
  - **VMware SVGA path**: programs PCI 15ad:0405 (SVGA II) BAR0 legacy I/O
    registers `SVGA_REG_ENABLE`, `SVGA_REG_WIDTH/HEIGHT`, and `PITCHLOCK`
    directly. After initializing the BAR2 FIFO, any 32bpp linear mode that fits
    in 64 MiB VRAM and the `svga.maxWidth`/`maxHeight` limits can be switched
    immediately, including all 34 presets and arbitrary `WxH` such as 1366x768
    or 5120x2880. Because the VMware host does not continuously scan VRAM, after
    drawing the framebuffer the changed regions' `SVGA_CMD_UPDATE` commands are
    queued and submitted with `SVGA_REG_SYNC`. SVGA3 variants whose FIFO is GMR
    based are not forced; they fall back to UEFI GOP.
  - **UEFI GOP path (real hardware)**: only 32bpp RGBX/BGRX linear modes
    advertised by firmware can be selected; `res` lists the actually available
    modes. Because Boot Services remain alive, runtime `SetMode` works even
    though it would be impossible after `ExitBootServices`. Around runtime calls
    the firmware's original GDTR/IDTR and segment selectors are restored, and the
    kernel GDT/IDT/segments are put back afterwards. Since firmware `SetMode` can
    disturb PIC/PIT/APIC, timers/IRQs are rearmed after the call.
  - On small resolutions (640x480, 800x600, etc.) glyphs are scaled down, and on
    resolutions larger than 1280x800 the window, top bar, taskbar, bitmap font,
    cursor, and fixed 1080x500 app canvas scale up proportionally using
    `min(w / 1280, h / 800)` with a 100% floor (and inverse mouse coordinate
    mapping and integer-step font/cursor scaling capped so the taskbar always
    fits), so Files/Paint/Clock/Monitor/Snake remain crisp and usable from
    640x480 up to 4K/5K. The taskbar itself never shrinks below 100% and uses at
    least 16px labels, so lowering the UI scale (including `scale 50`) cannot push
    it off-screen or make it unclickable; the Applications panel also shrinks to
    fit smaller displays.
  - **UI scale command**: `scale` prints the effective scale (auto or manual),
    resolution, and font/cursor multipliers; `scale 150`, `scale 1.5`, or
    `scale 200%` sets a manual override in the 50–400% (0.5–4.0) range, and
    `scale auto` (or `scale reset`) returns to automatic scaling. The setting is
    saved per user in `/config/<user>/scale` and reloaded on boot and after `su`.
  - To verify the GOP path without real hardware, build with
    `./build.sh --features force-gop`; even in QEMU this skips VBE and uses UEFI
    GOP runtime mode switching.
- **Clock setting**: set the CMOS RTC directly with `date set YYYY-MM-DD HH:MM:SS`
  or `settime` (`HH:MM:SS` alone keeps the date); check current UTC with
  `date`/`time`. The OS display clock (status bar/Clock app/`date`/RSFS
  timestamps) is offset behind the hardware RTC by `CLOCK_OFFSET_SECS` in
  `src/rtc.rs`, currently `-60` seconds (one minute slow). `date set` writes the
  RTC so that the entered time appears under the displayed (offset) clock.
- **Custom console**: draws a bitmap font (8x8, 2x scale) directly into the UEFI
  GOP 32bpp linear framebuffer (handles RGBX/BGRX automatically). Keeps a
  character grid so text is re-rendered cleanly after window move/hide. Supports
  scrolling, backspace, and line wrapping.
- **Mouse**: PS/2 mouse (IRQ12) 3-byte packet decoder + QEMU `vmmouse` absolute
  coordinate mode + software arrow cursor drawn directly on the framebuffer
  (pixel save/restore). Falls back automatically to PS/2 relative motion when
  `vmmouse` is absent; both paths drive GUI clicks/drags through the same
  `mouse::BUTTONS` state.
- **Performance optimizations**: release builds use `opt-level=3` + fat LTO +
  `codegen-units=1`. Framebuffer glyphs copy scanline buffers row by row
  (`rep movsd`/`rep stosd`), app canvas text is written in runs, and the scaled
  blit uses fixed-point steps to remove integer division. The event loop redraws
  the cursor only when mouse movement is pending, so idle state causes no host
  display updates.
- **Own interrupts**: GDT/TSS (double-fault IST), IDT, all x86 exception
  handlers, and spurious IRQ handling.
- **Timer**: PIT 100 Hz increments `ticks`; `uptime` displays time since boot.
- **Keyboard**: PS/2 i8042 init (IRQ1 + set2→set1 translation + scanning
  enabled), US layout, Shift/Caps Lock, Backspace, Ctrl+C (left/right Ctrl), and
  keypad Enter/Slash.
- **Shell editing**: ↑/↓ command history (16 entries, including serial
  `ESC[A/B`), Tab command completion.
- **Shell aliases**: define persistent aliases with `alias name=command` (or
  `alias name command`), list/show them with `alias [NAME]`, and remove them with
  `unalias NAME...` or `unalias -a`. Aliases expand at command positions (start
  of line and after `;` or `|`), follow chained aliases with loop protection,
  keep trailing arguments, and complete on Tab. They are stored per user in
  `/config/<user>/aliases` and loaded on boot and after `su`.
- **Two input paths**: PS/2 keyboard and COM1 serial.
- **Hardware probes**: `cpu` (CPUID), `disk`/`storage [list|rescan|select N]`
  (block devices, backend/bus, sector size, capacity, boot/data role, skip
  reasons, and RSFS selection), `date` (CMOS RTC UTC), `memmap` (detailed UEFI
  memory map). The RTC checks the
  update-in-progress (UIP) flag before/after reading and accepts only two
  consecutive matching snapshots, avoiding one-shot bogus reads at minute/second
  boundaries.
- **Heap allocator**: 2 MiB BSS heap (`linked_list_allocator`).
- **Panic screen**: prints the panic message to screen and serial, then halts.
- **Power control**: `reboot` (ACPI 0xCF9 + 8042 reset, triple-fault fallback),
  `shutdown` / `shutdown -now` (ACPI S5).

## Requirements

- Rust **nightly** (uses `abi_x86_interrupt`) + `x86_64-unknown-uefi` target
  (selected automatically by `rust-toolchain.toml`)
- `qemu-system-x86_64` and `edk2-ovmf` (OVMF UEFI firmware), `python3`
  - Arch: `sudo pacman -S qemu-system-x86 edk2-ovmf python`

## Build

```sh
./build.sh            # dev build (opt-level = 2 default optimization)
./build.sh --release  # release build
# -> target/esp/EFI/BOOT/BOOTX64.EFI
# -> target/rustos-efi.img  (GPT + FAT32 ESP + RSFS partition, 67 MiB)
```

Storage tests (QEMU/OVMF matrix): `python3 scripts/test_storage.py [TEST ...]`
— `python3 scripts/test_storage.py --list` lists cases. The `native_nvme_512`,
`native_nvme_4kn`, and `native_nvme_hotplug` cases build a separate debug EFI
with `--features force-native-nvme` (or use `RUSTOS_NATIVE_NVME_EFI`) and
verify the native fallback after `ExitBootServices()`, including runtime
hotplug discovery via `storage rescan`.

### VMware bundle / UEFI boot ISO

```sh
./build.sh --release
./scripts/mkvmware.sh
# -> target/vmware/RustOS/RustOS.vmx   (VMware Workstation UEFI VM)
# -> target/vmware/RustOS/RustOS.vmdk  (IDE monolithicSparse disk)
# -> target/rustos.iso                (UEFI El Torito boot ISO)
# -> target/vmware/RustOS/RustOS.iso   (ISO copy)
```

- `scripts/mkvmware.sh` converts `target/rustos-efi.img` to an
  `adapter_type=ide` VMDK with `qemu-img` and writes the VMX. The bundle
  attaches the VMDK to `ide0:0` because that path works with the legacy ATA PIO
  backend without relying on firmware Block I/O or keeping Boot Services alive.
  VMware firmware may also expose SATA, NVMe, or SCSI disks through UEFI Block
  I/O depending on the virtual controller and firmware version, but that path
  is firmware-dependent and not verified for this bundle; if a disk is not
  detected, check `disk`/`storage` and attach it to `ide0:0`. A native NVMe
  fallback exists for controllers not exposed by firmware, but VMware NVMe
  remains unverified and native AHCI/SCSI drivers are not implemented.
- `scripts/mkefiiso.py` builds a 4 MiB FAT16 El Torito boot image containing
  `EFI/BOOT/BOOTX64.EFI` and creates the ISO via VMware's bundled `mkisofs` (or
  system `mkisofs`/`genisoimage`/`xorriso`), then patches the El Torito platform
  ID to EFI (`0xEF`). The ISO has no RSFS partition, so booting prints
  `[warn] RSFS: RSFS is not mounted` and file commands are unavailable, while
  the shell and GUI desktop still work normally.
- **Using VMware Workstation**: open `target/vmware/RustOS/RustOS.vmx` and power
  on (`vmrun start target/vmware/RustOS/RustOS.vmx gui`). Firmware is UEFI,
  memory 512 MiB, disk is IDE VMDK, VRAM 64 MiB, `svga.maxWidth=5120` /
  `svga.maxHeight=2880`; the serial log goes to `serial.log` in the VM folder.
  Booting with the native VMware SVGA II backend supports all 34 presets and
  custom `res WxH` even after `ExitBootServices` (including 1366x768, 3840x2160,
  and 5120x2880). In a test environment (Workstation 26), VNC/host display,
  full-frame refresh after mode switching, vmmouse click/drag, Paint save dialog
  folder creation/navigation/name entry, and the 640x480 scaled layout were
  verified.
- **Boot from ISO only**: when creating a new VM in VMware, set firmware to UEFI
  and attach `target/rustos.iso` (or the bundle's `RustOS.iso`) to CD/DVD. With
  no separate disk, RSFS warns and the shell/GUI start without persistent file
  storage; use the VMDK/VMX for persistent files.
- **Headless/VNC**: VNC is disabled in the default VMX. To view the screen over
  VNC, add `RemoteDisplay.vnc.enabled = "TRUE"` and
  `RemoteDisplay.vnc.port = "5901"` to the VMX.

## Run

```sh
./run.sh       # headless: serial console attached to the terminal
./run-gui.sh   # GUI window (1280x800 desktop, serial also attached to terminal)
```

`run.sh` / `run-gui.sh` locate the system `OVMF_CODE` / `OVMF_VARS` and boot
`target/rustos-efi.img` with `-machine pc` + `-vga std` +
`-global VGA.vgamem_mb=64` (64 MiB video memory supports up to 5120x2880).
`run-gui.sh` opens a GTK window on X11/XWayland (`GDK_BACKEND=x11`); vmmouse
delivers the host pointer as absolute coordinates, so no pointer grab is
required. `-display gtk,show-menubar=off,zoom-to-fit=off` and
`GDK_SCALE=1`/`GDK_DPI_SCALE=1` disable the menu bar and host scaling, so a
resolution that fits the host monitor (e.g. 1920x1080) matches the GTK window
size and guest framebuffer 1:1 pixel-for-pixel. Resolutions larger than the
host monitor still switch correctly in the guest, but part of the window may
extend off-screen. In GUI mode both PS/2 keyboard and serial input enter the
same shell.

## Shell commands

| Command | Description |
|---|---|
| `help [TOPIC]` | Show grouped command help (`all`, `shell`, `files`, `text`, `system`, `users`, or a `COMMAND`; also topics `pipes`, `redirect`, `terminal`) |
| `clear` | Clear screen |
| `echo TXT` | Print TXT (`-n`, `-e`, `-E` supported) |
| `info` | System/CPU/framebuffer/mouse/interrupt info |
| `mem` | UEFI memory map summary |
| `memmap` | Detailed UEFI memory map (base/pages/size/type) |
| `cpu` | CPUID vendor/brand/family/model/features/hypervisor |
| `disk` | Show block-device diagnostics (backend/bus, model, capacity, block size, role, skip/RSFS status) |
| `storage [list\|rescan\|select N]` | Show the storage report, rescan after removable-media changes, or select device N |
| `date` | Current CMOS RTC time (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | Set CMOS RTC time (`HH:MM:SS` alone allowed) |
| `settime YYYY-MM-DD HH:MM:SS` | Set clock (same as `date set`) |
| `time` | Alias for `date` |
| `res` | Show current resolution, auto/manual mode, preferred mode, and supported modes |
| `res auto` | Follow the monitor/driver preferred mode (clears `/config/<user>/res`; alias `res reset`) |
| `res WxH` | Switch resolution at runtime (34 presets or custom 640x480..8192x8192) |
| `resolution WxH` | Alias for `res` |
| `scale [PCT\|auto\|reset]` | Show or override UI scale (`auto`/`reset`, `50..400`, `0.5..4.0`, or `150%`; saved in `/config/<user>/scale`) |
| `alias [NAME[=VALUE]]` | List aliases, show `NAME`, or define/replace a persistent alias (also accepts `alias NAME VALUE`; saved in `/config/<user>/aliases`, up to 64 aliases) |
| `unalias NAME...` | Remove one or more aliases (`-a` clears all; saved in `/config/<user>/aliases`) |
| `ls [OPTION...] [PATH...]` | List RSFS folders (default: current folder; `-l` shows permissions/owner/group/size/date, plus `-a`, `-h`, `-R`, `-F`, ...) |
| `cd PATH` | Change current folder (`.`/`..`/absolute/relative paths) |
| `pwd` | Print current folder's absolute path |
| `mkdir [-p] PATH...` | Create folders (`-p` creates missing parents; multiple paths allowed) |
| `rmdir PATH...` | Remove empty folders (`-p` removes parents too; root, current folder, and ancestors rejected) |
| `cat [PATH...]` | Print RSFS files (with no file operand, read piped/redirected input) |
| `save PATH TEXT...` | Create a text file in RSFS (asks before overwriting) |
| `append PATH TEXT...` | Append text to an RSFS file |
| `rm PATH...` | Delete RSFS files (`-r` removes folders recursively while protecting root/current folder/ancestors; `-f` ignores missing files) |
| `touch PATH...` | Create empty files if missing; existing files get a fresh timestamp (`-c` skips creation) |
| `cp [OPTION...] SRC... DST` | Copy RSFS files (`-r`/`-R`/`-a` copy folders, `-p` preserves mode/owner, `-n` no-clobber; DST folder = copy inside; file = overwrite) |
| `mv [OPTION...] SRC... DST` | Rename/move RSFS files or folders (`-n`, `-v`; DST folder = move inside; folders cannot move into themselves/descendants) |
| `stat [OPTION...] PATH...` | Show RSFS entry metadata (type/size/blocks/mode/owner/group/mtime; `-c FORMAT` for custom output) |
| `df` | Show RSFS usage (default 1K blocks; `-h`, `-m`; mounted on `/`) |
| `fsck` | RSFS integrity check (chains/sizes/leaks/cross-links/folder parents) |
| `format` | Format RSFS (root only; erases all files) |
| `mkfs` | Alias for `format` (root only) |
| `ticks` | Timer ticks since boot |
| `uptime` | Time since boot |
| `sleep N...` | Wait using PIT ticks (`s`/`m`/`h`/`d` suffixes and decimals, up to 60 s total, idle with `hlt`) |
| `history` | Show command history (16 entries; ↑/↓ recalls them) |
| `sudo COMMAND...` | Authenticate with the root password and run one command as root (cached 15 minutes per UID; `sudo su root` keeps a root session) |
| `su [USER]` | Switch accounts (target password required for another non-root account; direct `su root` refused for non-root; reloads `/config`) |
| `useradd [-m] [-u UID] [-g GID] NAME` | Add a locked account (root only; `-m` creates `/home/NAME`) |
| `passwd [USER]` | Change own password (root may change any account; non-root asks for the current password) |
| `id [USER]` / `whoami` / `groups [USER]` | Show account IDs, user name, or group |
| `reboot` | Reboot (ACPI/8042 reset, triple-fault fallback) |
| `shutdown` / `shutdown -now` | Power off via ACPI S5 |
| `halt` | Halt the CPU |
| `crash` | Trigger a kernel panic (demo) |

The shell also provides GNU coreutils-compatible commands. Existing shell
commands that share names — `cat`, `cp`, `date`, `df`, `echo`, `ls`, `mkdir`,
`mv`, `pwd`, `rm`, `rmdir`, `sleep`, `stat`, `time`, `touch`, `uptime` — run
through the coreutils implementations.

```text
`[`, `arch`, `b2sum`, `base32`, `base64`, `basename`, `basenc`, `cat`,
`chcon`, `chgrp`, `chmod`, `chown`, `chroot`, `cksum`, `cmp`, `comm`, `cp`,
`csplit`, `cut`, `date`, `dd`, `df`, `dir`, `dircolors`, `dirname`, `du`,
`echo`, `env`, `expand`, `expr`, `factor`, `false`, `fmt`, `fold`, `grep`,
`groups`, `head`, `hostid`, `hostname`, `id`, `install`, `join`, `kill`,
`link`, `ln`, `logname`, `ls`, `md5sum`, `mkdir`, `mkfifo`, `mknod`,
`mktemp`, `mv`, `nice`, `nl`, `nohup`, `nproc`, `numfmt`, `od`, `paste`,
`pathchk`, `passwd`, `pinky`, `pr`, `printenv`, `printf`, `ptx`, `pwd`, `readlink`,
`realpath`, `rm`, `rmdir`, `runcon`, `seq`, `sha1sum`, `sha224sum`,
`sha256sum`, `sha384sum`, `sha512sum`, `shred`, `shuf`, `sleep`, `sort`,
`split`, `stat`, `stdbuf`, `stty`, `sum`, `su`, `sudo`, `sync`, `tac`, `tail`, `tee`,
`test`, `time`, `timeout`, `touch`, `tr`, `true`, `truncate`, `tsort`,
`tty`, `uname`, `unexpand`, `uniq`, `unlink`, `uptime`, `useradd`, `users`, `vdir`,
`wc`, `who`, `whoami`, `yes`.
```

GNU coreutils-compatible commands are built into the `no_std` Rust kernel under `src/coreutils/`; compatibility varies by command and options requiring unavailable facilities (process control, symbolic links, device nodes, SELinux contexts) are not available.

On the first boot with a blank RSFS volume (or whenever `/etc/passwd` is absent), the first-boot wizard asks for a root password and confirmation, a username, and a user password and confirmation (Tab/Enter moves between fields; passwords are masked and must be at least 4 characters). The username is 1–24 characters of ASCII letters, digits, `_` or `-`, must start with a letter or digit, and cannot be `root`. Account records and per-account salted password hashes (SHA-256 with a 1024-iteration work factor) are stored in `/etc/passwd` (mode `0600`, owned by `root:root`). The first user is created as UID/GID 1000 with `/home/<name>` (`0700`), and the system starts in that user's session and home folder (falling back to root if no UID 1000 account exists). `sudo COMMAND [ARGS...]` authenticates with the root password and runs one command as root; successful authentication is cached for that UID for 15 minutes. `sudo su root` (or `sudo su`) enters a persistent root session, while direct `su root` is refused for non-root users. `su [USER]` switches accounts, requires the target account's password when changing to another non-root account, and reloads that user's `/config` settings; root can switch without a password. Add accounts with `sudo useradd [-m] [-u UID] [-g GID] NAME` (root only; UID/GID are auto-assigned from 1000 upward, GID defaults to UID, and `-m` creates `/home/NAME` with mode `0700`); new accounts start locked (`!`) until a password is set with `sudo passwd NAME`. `passwd [USER]` changes the current account's password or, for root, any account's password; a non-root user changing an existing password must enter the current one first, and passwords must be at least 4 characters. `id [USER]`, `whoami`, `groups [USER]`, `who`, `users`, and `logname` report the active account or look up a local account. Per-user settings persist under `/config/<username>` (`/config` is `0755` `root:root`, each user directory `0700` owned by that user, and files `0600`), including display resolution (`res`), UI scale (`scale`, `scale [auto|50..400|0.5..4.0]`), desktop wallpaper preset (`wallpaper`), shell aliases (`aliases`, one `name=command` per line), shell command history (`history`), and the internal terminal clipboard (`clipboard`); they are loaded on boot and after switching accounts with `su`, and most can also be changed in the `Settings` app. RSFS stores Unix-style permission bits and owner/group IDs per entry (new files `0644`, new folders `0755`, owned by the creator; root directory `0755` `root:root`), enforces owner/group/other read/write bits and directory search/list/create checks for file operations, and lets root bypass these checks. Owners (or root) can change modes with `chmod`; only root can change ownership with `chown`/`chgrp`; `format`/`mkfs` also require root. This is kernel-level account context, not process isolation, and permissions are not a security boundary against kernel code or physical disk access.

`grep` supports basic regular expressions (`.`, `*`, `^`, `$`) and common
options such as `-i`, `-v`, `-n`, `-c`, `-l`, `-F`, `-x`, and `-w`. `tr`
supports byte ranges, translation, deletion, and squeezing; `tee` writes pipe
input to RSFS files. `join` combines two files on a key field, `split` writes
chunks to RSFS, and `dd` supports `if=`, `of=`, `bs=`, `count=`, and `skip=`.

Command output can be piped to the next command: `cat notes.txt | sort | uniq`
or `echo hello world | wc`. Text commands with no file operand read pipe input.
The shell accepts up to 512 characters per command line and runs sequential
commands separated by `;` outside quotes.
The shell also supports RSFS redirection: `ls -l > out.txt`,
`echo more >> out.txt`, `wc -l < out.txt` (also usable with pipes:
`cat a.txt | sort > sorted.txt`). Quoted `|`, `<`, and `>` are treated as
ordinary characters.

## Layout

```
Cargo.toml            # deps: uefi, x86_64, spin, linked_list_allocator, font8x8
rust-toolchain.toml   # nightly + x86_64-unknown-uefi
.cargo/config.toml    # default target (x86_64-unknown-uefi)
src/main.rs           # UEFI entry point, boot sequence, display backend selection, memory map, first-boot wizard, kprint/panic
src/display.rs        # resolution presets/parser, VBE/SVGA/GOP backend selection and runtime switching API
src/svga.rs           # VMware SVGA II PCI register/FIFO driver, SVGA_CMD_UPDATE presentation
src/gop.rs            # UEFI GOP runtime SetMode (keeps Boot Services, swaps firmware tables/segments)
src/fb.rs             # framebuffer text console (char grid, RGBX/BGRX, scrollback/selection) + GUI drawing/scaled blit + cursor, scale override, clipboard
src/gui.rs            # desktop (status bar/shared window/Apps taskbar), first-boot account wizard, app switching, click/drag/hover/resize/fullscreen event loop
src/apps.rs           # built-in apps: Paint, Clock, System Monitor, Snake + shared drawing helpers
src/settings_app.rs   # Settings control center (Appearance/Display/Aliases/About), wallpapers, resolution, scale, alias editing
src/files_app.rs      # built-in Files app: RSFS folder browsing/rename/copy/move/delete
src/canvas.rs         # offscreen canvas drawing primitives (line/circle/text/blit)
src/interrupts.rs     # GDT/TSS/IDT, PIC/PIT/PS2 keyboard+mouse, exception/IRQ handlers, IRQ rearm after firmware calls
src/keyboard.rs       # scancode set 1 -> ASCII, ring buffer
src/mouse.rs          # PS/2 mouse 3-byte packet decoder -> cursor movement
src/vmmouse.rs        # QEMU vmmouse absolute coordinate pointer driver (sysv64 ABI)
src/rtc.rs            # CMOS RTC read/set (UIP check + consecutive snapshot validation, BCD/12/24h)
src/vbe.rs            # Bochs VBE DISPI arbitrary resolution runtime switching (VRAM/alignment checks, restore on failure)
src/cpu.rs            # CPUID probe (vendor/brand/features/hypervisor)
src/block.rs          # 512-byte block layer: UEFI Block I/O + ATA PIO + native NVMe backends, 4Kn RMW adapter, diagnostics
src/nvme.rs           # native PCIe NVMe fallback (polling admin/I/O queues, identify, read/write/flush)
src/ata.rs            # legacy primary-master ATA PIO backend (LBA28 multi-sector PIO, cache flush)
src/rsfs.rs           # RSFS filesystem (GPT discovery/read-only probe/format/mount, FAT/directory cache, paths/folders, permissions/owner/group metadata, batch I/O, read/write/delete/df/fsck)
src/config.rs         # per-user /config/<user> settings (res/scale/wallpaper/aliases/history/clipboard, 0700/0600, reload after su)
src/users.rs          # accounts, first-boot setup, salted password hashes, current UID/GID, useradd/passwd/su helpers
src/serial.rs         # COM1 16550 (inline asm in/out), polled input
src/shell.rs          # line editor (Shell::feed) + command execution (history/Tab, pipes/redirection, grouped help, GUI button submit, scale/RSFS/account commands)
src/coreutils/mod.rs  # GNU coreutils-compatible built-in dispatch (date/echo/printf/seq/expr, id/groups/whoami, passwd/su/sudo/useradd, ...)
src/coreutils/fs.rs   # filesystem/disk commands (ls/cp/mv/rm/mkdir/stat/df/du/touch/truncate/...)
src/coreutils/text.rs # text commands (cat/head/tail/wc/sort/uniq/cut/paste/grep/tr/od/...)
src/coreutils/hash.rs # hash/encoding commands (md5sum/sha1sum/sha256sum/cksum/base32/base64)
src/coreutils/hashes.rs # extended hashes/encodings (sha224/384/512sum, b2sum, sum, basenc)
src/coreutils/extra.rs # arch, chmod/chown/chgrp/chcon, install, kill, link/ln, mkfifo/mknod, nice, numfmt, pr/...
src/coreutils/more.rs  # csplit, fmt, pr, ptx, tsort
src/allocator.rs      # 2 MiB static heap
scripts/mkimg.py      # GPT + FAT32 ESP + explicit blank RSFS partition image generator (no external tools needed)
scripts/test_storage.py # QEMU/OVMF storage test matrix (ATA/UEFI NVMe/AHCI/USB, native NVMe, 512B/4Kn, errors, Boot Services)
scripts/mkvmware.sh   # generate VMware VMDK + VMX + boot ISO bundle
scripts/mkefiiso.py   # FAT16 El Torito EFI boot ISO generator (patches platform ID)
build.sh / run.sh / run-gui.sh
```

## License

RustOS is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version.

See [LICENSE](LICENSE) for the full text of GPL-3.0-or-later. The GNU coreutils-compatible commands are Rust implementations based on the behaviour and algorithms of GNU coreutils (Copyright © Free Software Foundation, Inc.) and are distributed under the same license.
