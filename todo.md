# Roadmap: a UEFI-independent RustOS

## Goal

Make RustOS an independent x86_64 operating system that boots and runs without
relying on UEFI firmware. The kernel must not link the `uefi` crate, retain UEFI
protocol pointers, call Boot Services or Runtime Services, or depend on UEFI
memory-map/device-path types. RustOS will own its bootloader, boot information,
memory management, and hardware drivers.

The current UEFI application remains as a temporary bring-up and regression path
until the native path reaches parity. Any optional UEFI loader kept later is only
a boot shim that exits Boot Services before entering the same UEFI-free kernel;
it is never required by the kernel or the default test path.

The previous storage roadmap (common block layer, UEFI Block I/O, ATA PIO,
native PCIe NVMe fallback, 4Kn adapter, safe GPT/RSFS discovery, diagnostics, and
the QEMU test matrix) is complete.

## Current UEFI dependencies

Inventory of the code that must be replaced or isolated:

- **Build target and entry**: `Cargo.toml` depends on `uefi = "0.42"` and builds
  for `x86_64-unknown-uefi`; `src/main.rs` uses `#[entry]`, UEFI status types,
  `ExitBootServices`, and UEFI memory-map entries.
- **Boot/display retention logic**: `src/main.rs` keeps Boot Services alive for
  `display::keeps_boot_services()`, `block::requires_boot_services()`, and
  `input::init()`. It also captures the firmware GDTR/IDTR and re-arms IRQs
  after firmware calls (`src/gop.rs` `with_firmware_tables`,
  `src/interrupts.rs` `rearm_irqs`).
- **Display**: `src/gop.rs` implements UEFI GOP probing, EDID protocols, and
  runtime `SetMode`; `src/display.rs` keeps GOP as a backend and reports
  `Backend::Gop`.
- **Input**: `src/input.rs` uses `EFI_USB_IO_PROTOCOL` for boot-protocol USB
  keyboards and mice.
- **Storage**: `src/block.rs` contains the `Backend::UefiBlockIo` backend,
  `LoadedImage`/device-path parsing, firmware DMA allocation, media-change
  handling, and the post-`ExitBootServices()` guard.
- **Images and launch scripts**: `build.sh`, `scripts/mkimg.py`,
  `scripts/mkefiiso.py`, `scripts/mkvmware.sh`, `run.sh`, `run-gui.sh`, and the
  OVMF-based cases in `scripts/test_storage.py` assume a FAT32 ESP and
  `EFI/BOOT/BOOTX64.EFI`.
- **Already native and reusable**: GDT/IDT/TSS, 8259 PIC/PIT timer, PS/2
  keyboard/mouse and vmmouse, COM1 serial, CMOS RTC, PCI config access,
  Bochs VBE and VMware SVGA modesetting, ATA PIO, native polling NVMe, the
  framebuffer GUI/shell, RSFS v1, accounts, and coreutils.

## Constraints

- Preserve `no_std`/`no_main`, RSFS v1 on-disk compatibility, 512-byte/4Kn
  handling, `CLOCK_OFFSET_SECS = -60`, GUI/shell behavior, and the built-in
  coreutils architecture.
- Never auto-format or partition an unrecognized disk; explicit root
  `format`/`mkfs` remains required.
- Keep kernel-context permission checks documented accurately; do not claim
  process isolation that does not exist.
- Do not expose passwords or password hashes in logs, tests, docs, or images.
- Keep the existing QEMU/OVMF storage tests as a regression lane until the
  native boot lane replaces it.
- Do not claim native support for hardware that has not been exercised in the
  test matrix; list unsupported display/input/storage classes explicitly.

## Target architecture

- **Kernel**: separate `x86_64-unknown-none` image built with an own linker
  script and `_start` entry; no `uefi` crate dependency or UEFI ABI types.
- **Bootloader**: own x86_64 loader (stage 1 in the MBR/El Torito image, stage 2
  in a dedicated BIOS boot partition or reserved LBA range) that loads the
  kernel, collects E820 memory, sets a linear framebuffer, locates the ACPI
  RSDP, and enters long mode with a versioned `BootInfo` structure.
- **BootInfo contract**: magic/version, E820 entries with sanitized usable
  ranges, kernel/module/framebuffer/ACPI reserved ranges, framebuffer base/
  width/height/stride/pixel format, RSDP address, boot drive, and optional
  command line. No UEFI descriptors or handles.
- **Default images**: BIOS-bootable GPT disk image (protective MBR + stage 1 +
  stage 2 + kernel + RSFS partition) and BIOS El Torito ISO, with an equivalent
  QEMU launch that does not load OVMF.

## Implementation plan

### Phase 0 — Lock the boot contract and preserve regressions

- [ ] Define the `BootInfo` and memory-map structures in a shared no-UEFI
      module or crate with explicit field sizes, alignment, versioning, and
      validation in the kernel.
- [ ] Write a short boot-protocol document covering real-mode handoff, load
      addresses, long-mode page tables, stack, register/segment state, and
      `BootInfo` ownership.
- [ ] Keep the current UEFI build and `scripts/test_storage.py` passing while
      the native path is developed; mark the UEFI lane as legacy/optional once
      the native lane is green.

### Phase 1 — Make the kernel firmware-agnostic

- [ ] Convert the kernel to the `x86_64-unknown-none` target with a linker
      script, `_start` assembly/runtime entry, `.bss` clearing, stack setup,
      SSE/FPU enablement, and `kernel_main(&BootInfo) -> !`.
- [ ] Replace `#[entry] fn main` and UEFI memory-map capture with `BootInfo`
      parsing. Update `mem`/`memmap` diagnostics to report native E820/reserved
      memory types and remove `MemoryType` names.
- [ ] Add a temporary `loader/uefi-shim` (or equivalent separate build target)
      only if needed for bring-up: it gathers memory/RSDP/framebuffer, calls
      `ExitBootServices`, builds `BootInfo`, and jumps to the kernel. The
      kernel crate must not depend on `uefi`.
- [ ] Remove `gop::capture_firmware_tables`, `with_firmware_tables`, and
      `interrupts::rearm_irqs` once no kernel code makes firmware calls.
- [ ] Add a build/check guard that fails if the kernel crate has `uefi` in its
      dependency tree or source imports.

### Phase 2 — Implement the native bootloader

- [ ] Build a real-mode stage 1 that loads stage 2 using INT 13h LBA extensions
      with a bounded retry/error report; stage 2 may be in a dedicated BIOS
      boot partition or reserved LBA range.
- [ ] Change to unreal mode (or use bounce buffers) to load the kernel image
      above 1 MiB from a build-generated LBA manifest; avoid requiring a
      filesystem driver in the boot path initially. A read-only FAT32 reader can
      be added later if runtime kernel replacement is needed.
- [ ] Collect an E820 memory map with fallbacks, reserve the bootloader/kernel/
      framebuffer/ACPI ranges, and pass it through `BootInfo`.
- [ ] Initialize a VESA VBE linear framebuffer (32bpp preferred, configurable
      resolution with safe fallbacks), collect basic EDID/DDC if available, and
      record the mode in `BootInfo`.
- [ ] Locate the ACPI RSDP in EBDA/BIOS memory and pass its physical address.
- [ ] Enter protected mode, enable PAE, build initial long-mode page tables
      (identity/direct map covering RAM, kernel, framebuffer, and ACPI), set up a
      kernel stack, and jump to the kernel entry with interrupts disabled.
- [ ] Implement the BIOS El Torito no-emulation ISO path and the disk image
      builder path using the same loader/kernel blobs.
- [ ] Add clear diagnostics when BIOS/VBE/E820/long-mode requirements are not
      met; halt rather than triple-fault silently.

### Phase 3 — Own memory and platform state

- [ ] Build a physical frame allocator from `BootInfo` (usable RAM minus kernel,
      bootloader, framebuffer, ACPI, and MMIO reservations); replace the fixed
      BSS heap as the primary allocator or grow the heap from allocated frames.
- [ ] Own the page tables and map MMIO regions with appropriate cacheability
      (`PCD`/`PWT` initially, PAT/MTRR later). Add W^X/NX and guard pages where
      applicable.
- [ ] Parse ACPI RSDP -> RSDT/XSDT -> FADT/MADT in the kernel (keep the parser
      small and bounds-checked) for reset/shutdown and platform discovery.
- [ ] Keep legacy PIC/PIT as the baseline; add ACPI timer/APIC timer and
      IOAPIC support afterward for hardware where legacy interfaces are absent.
- [ ] Make RTC time keep using CMOS natively; verify no firmware runtime service
      is required for time.

### Phase 4 — Native display path

- [ ] Keep Bochs VBE and VMware SVGA direct modesetting and add a generic
      bootloader-provided linear framebuffer backend as the baseline for
      machines without either native controller driver.
- [ ] Remove `src/gop.rs`, `Backend::Gop`, GOP EDID protocol calls, and
      Boot Services retention from display mode switching. `res` must report
      whether runtime mode switching is supported by the active native backend.
- [ ] Display the framebuffer mode/pixel format from `BootInfo`; support
      32bpp XRGB/BGRX first and reject unsupported layouts clearly.
- [ ] Document that arbitrary UEFI-only GPUs need native GPU modesetting drivers
      (Intel/AMD/NVIDIA) beyond the bootloader framebuffer; do not claim support
      until implemented and verified. An optional loader may set a GOP mode at
      boot and hand off the framebuffer, but the kernel must never call GOP.
- [ ] Verify GUI, console, `res` mode changes, and pixel format on QEMU stdvga,
      VMware SVGA, and a generic VBE framebuffer path.

### Phase 5 — Native USB HID input

- [ ] Implement native xHCI initialization: PCI enumeration/BAR mapping, MMIO
      capability/operational registers, command ring, event ring, scratchpad
      handling, port reset/enable, device slots, address-device, and EP0
      control transfers with timeouts/error recovery.
- [ ] Add USB descriptor parsing and HID boot-protocol keyboards/mice
      (class 3/subclass 1/protocol 1/2), including interrupt-IN polling or
      interrupt-driven completion into the existing keyboard/mouse rings.
- [ ] Support hotplug/reset and report device identity in `usb` diagnostics.
- [ ] Remove `EFI_USB_IO_PROTOCOL` usage from `src/input.rs` and the
      `input_needs_bs` Boot Services gate. Keep PS/2/vmmouse working as the
      fallback.
- [ ] Add native EHCI/OHCI/UHCI only if required by tested hardware; record
      controller coverage in the compatibility matrix.

### Phase 6 — Native storage completion

- [ ] Extract the shared PCI enumerator/BAR/bridge-window logic used by native
      NVMe and reuse it for AHCI, xHCI, and display devices; document legacy
      config-space access and polling-first interrupt strategy.
- [ ] Implement native AHCI: controller reset, port discovery, command
      list/table, DMA identify/read/write/flush, timeouts, error recovery, and
      removable/hotplug rescan.
- [ ] Implement USB mass storage over native xHCI (bulk-only transport first,
      UAS only if needed), including SCSI READ/WRITE/INQUIRY/READ CAPACITY,
      timeouts, reset/recovery, and removable-media changes.
- [ ] Remove the UEFI Block I/O backend from `src/block.rs`: device-path
      parsing, `LoadedImage` boot identity, firmware DMA allocation, media
      change protocol handling, `Backend::UefiBlockIo`, `requires_boot_services`,
      `on_boot_services_exit`, and the `BootServicesExited` error path.
- [ ] Use `BootInfo` boot-drive information for boot-device preference instead
      of UEFI loaded-image device paths. Keep the common 512-byte block layer,
      4Kn RMW adapter, explicit root format, diagnostics, and RSFS v1 format.
- [ ] Keep `storage rescan` safe: never auto-format unknown disks; report
      unsupported controllers or missing BAR resources clearly.

### Phase 7 — Native power and reset

- [ ] Implement ACPI shutdown (FADT S5) and reset (ACPI reset register, then
      port 0xCF9, 8042 reset, triple-fault fallback), with clear failure
      diagnostics.
- [ ] Remove hardcoded QEMU PM1a assumptions as the primary path; retain them
      only as documented fallbacks if useful.
- [ ] Verify `shutdown`, `reboot`, and `halt` on both `-machine pc` and
      `-machine q35` without OVMF.

### Phase 8 — Build, images, tests, and documentation

- [ ] Restructure Cargo into kernel and bootloader targets (plus an optional
      isolated UEFI shim only if retained). Update `.cargo/config.toml`,
      `rust-toolchain.toml`, `build.sh`, and linker script accordingly.
- [ ] Replace `mkimg.py` with a native GPT/BIOS image builder and replace
      `mkefiiso.py` with a BIOS El Torito ISO builder; keep an optional
      EFI-compatible image only if the compatibility loader is kept.
- [ ] Update `run.sh` / `run-gui.sh` to boot without OVMF by default, with
      explicit legacy flags if UEFI compatibility testing is still needed.
- [ ] Update `scripts/mkvmware.sh` to produce a BIOS VM by default (if VMware
      supports the chosen boot layout) and document any UEFI compatibility
      variant separately.
- [ ] Refactor `scripts/test_storage.py` (or add a native boot suite) so the
      default matrix uses the native loader and runs without OVMF. Cover:
      boot from raw disk and ISO on pc/q35; E820/memory/heap/framebuffer; shell
      and GUI; ATA PIO, NVMe 512B/4Kn/hotplug, native AHCI, USB mass storage,
      read-only 2Kn media, removable media, I/O/flush error injection; native
      USB HID keyboard/mouse; VBE/SVGA and generic framebuffer display;
      `shutdown`/`reboot`; and host-side RSFS verification.
- [ ] Keep the existing UEFI regression lane green while both paths share code,
      then mark it optional once the native suite covers all features.
- [ ] Update all seven READMEs (English, Korean, Japanese, Simplified Chinese,
      Spanish, French, German) with the native boot flow, new build/run
      commands, image formats, hardware coverage, and remaining limits.
- [ ] Update `AGENTS.md`/developer notes after the target and build layout
      change, preserving the existing RSFS, security, and commit conventions.

## Completion criteria

- [ ] The default kernel builds for `x86_64-unknown-none` and has no `uefi`
      crate dependency, UEFI imports, UEFI ABI types, Boot Services calls,
      Runtime Services calls, or firmware protocol pointers.
- [ ] The native bootloader boots RustOS from a disk image and ISO without
      OVMF/UEFI on QEMU `pc` and `q35`, supplies E820/ACPI/framebuffer boot
      information, and enters long mode cleanly.
- [ ] `mem`/`memmap`, heap allocation, GUI/console, native display backends,
      input, storage, `format`/`mkfs`, RSFS v1 mounting, users, and coreutils
      work on the native boot path.
- [ ] Native storage covers ATA PIO, NVMe (including 512B/4Kn and rescan), AHCI,
      and USB mass storage to the extent claimed in the compatibility matrix;
      no firmware Block I/O path remains in the default kernel.
- [ ] Native input covers PS/2 and the tested USB HID controllers without
      `EFI_USB_IO_PROTOCOL`; display has no UEFI GOP dependency; poweroff/reset
      uses native ACPI/legacy paths.
- [ ] Missing hardware or unsupported boot capabilities produce actionable
      diagnostics, never automatic disk formatting, and never a silent claim of
      support.
- [ ] The native test suite passes, the legacy UEFI regression path is either
      passing or explicitly moved to an optional compatibility target, all
      seven READMEs are updated, and `git diff --check` is clean with zero
      release-build warnings.
