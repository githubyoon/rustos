# Storage support for real UEFI hardware

## Status

- The common block layer (`src/block.rs`), UEFI Block I/O backend, legacy ATA
  PIO backend, safe GPT/RSFS discovery, explicit root format, 512-byte/4Kn
  adapter, diagnostics, and USB HID boot input are implemented and covered by
  `scripts/test_storage.py`.
- The native PCIe NVMe polling fallback (`src/nvme.rs`) is implemented for
  controllers firmware does not expose as usable Block I/O, including
  post-`ExitBootServices()` operation and runtime hotplug discovery through
  `storage rescan`. Its controller/namespace/queue/IOMMU limits are documented
  in the READMEs.
- Native AHCI and USB mass-storage drivers remain unimplemented; those devices
  rely on firmware UEFI Block I/O.

## Goal

Boot RustOS on x86_64 UEFI PCs with storage that the firmware can expose,
including NVMe SSDs, SATA/AHCI disks, and USB mass-storage devices. Keep the
current QEMU/legacy ATA path working. Do not describe this as support for every
PC: firmware behavior and controller compatibility vary, and non-UEFI systems
and unsupported hardware still need separate drivers.

## Current constraints

- `src/rsfs.rs` calls `src/ata.rs` directly for sector I/O.
- `src/ata.rs` implements primary-master legacy ATA PIO through ports `0x1F0`
  and `0x3F6`; it does not drive NVMe or AHCI controllers.
- RSFS and GPT handling currently assume 512-byte sectors.
- Real-hardware GOP keeps UEFI Boot Services alive for runtime display mode
  changes. UEFI Block I/O protocols are Boot Services protocols and must not be
  called after `ExitBootServices()`.
- Formatting or initializing an unrecognized physical disk automatically
  would risk destroying user data. Real-hardware storage discovery must be
  read-only until the user explicitly chooses a prepared RustOS volume.

## Implementation plan

### 1. Add a block-device interface

- Add a small kernel block layer, for example `src/block.rs`, with operations
  for device identity, logical block size/capacity, exact reads, exact writes,
  flush, and error reporting.
- Make RSFS depend on this interface instead of `crate::ata` directly.
- Preserve RSFS v1 on-disk format. Initially accept 512-byte logical blocks;
  then add a 512-byte-sector adapter over larger physical/logical blocks so
  4Kn devices can be supported without changing RSFS metadata layout.
- Keep ATA PIO as one backend so the existing QEMU image and legacy systems
  continue to work.

### 2. Use UEFI Block I/O for firmware-supported devices

- Before changing the boot flow, inspect the UEFI `LoadedImage` device path
  and enumerate `BlockIo` handles. Prefer the device RustOS was loaded from,
  while allowing a user-selected disk when the boot medium is not the data
  disk.
- Add a UEFI Block I/O backend for firmware-managed NVMe, AHCI/SATA, and USB
  mass-storage devices. This is the fastest way to cover many current PCs
  without immediately writing three controller drivers.
- Respect each device's `MediaId`, `BlockSize`, `LastBlock`, read-only state,
  and flush support. Handle removable media changes and firmware I/O errors.
- Keep Boot Services alive for as long as this backend is used. Never retain
  a Block I/O function pointer and call it after `ExitBootServices()`.
- If the kernel needs to exit Boot Services on a path, select a native driver
  for that path before exit or report storage as unavailable; do not call UEFI
  Block I/O afterward.

### 3. Make disk and RSFS selection safe

- Scan GPT through the selected block backend and locate the RustOS RSFS
  partition GUID. Do not assume the boot disk is the only disk or that it is
  the legacy primary master.
- Add a `disk`/`storage` diagnostic showing detected devices, bus/backend,
  block size, capacity, and why a device was skipped. Do not print sensitive
  data.
- On real hardware, never auto-format a whole disk or create a partition just
  because an RSFS partition was not found. Mount an existing RSFS partition;
  require an explicit, clearly identified user action before initializing one.
- Keep the QEMU development image behavior available as an explicit test/dev
  path, not as the default policy for unknown physical disks.

### 4. Add native drivers where firmware coverage is not enough

- Implement a PCI NVMe driver for systems whose UEFI firmware does not expose
  the controller as usable Block I/O: PCI class discovery, BAR mapping, admin
  and I/O queues, Identify Controller/Namespace, queue doorbells, timeouts,
  completion handling, and read/write/flush commands.
- Start with polling and bounded queue sizes; add DMA mapping and cache
  coherency rules that work with UEFI memory maps and IOMMU-enabled systems.
- Add native AHCI only if firmware Block I/O coverage proves insufficient:
  controller/port discovery, command lists/tables, DMA, reset/timeouts, and
  read/write/flush.
- Add native USB mass-storage (xHCI + USB BOT/UAS) only as a later project.
  Prefer firmware Block I/O for USB boot and data devices first; USB host
  controllers and device protocols make full native support substantially
  larger than the current kernel.
- Keep native-driver scope explicitly x86_64 UEFI and document controller,
  namespace, queue, and IOMMU limitations. “All modern hardware” is not a
  testable guarantee; report exact supported classes and tested devices.

### 5. Verify progressively

- Preserve existing QEMU OVMF + IDE/ATA boot and RSFS read/write behavior.
- Add QEMU OVMF configurations for NVMe, AHCI/SATA, and USB storage, including
  a boot disk separate from the RSFS data disk.
- Test 512-byte and 4Kn media, read-only media, missing RSFS partition,
  removable-media changes, I/O failures, and flush behavior.
- Test UEFI Block I/O before and after the relevant boot-services boundary;
  confirm no firmware protocol is called after `ExitBootServices()`.
- On physical UEFI machines, verify boot, display/GOP, keyboard, device
  discovery, RSFS mount, and persistent read/write separately. Record model,
  firmware version, controller mode, and test result. USB keyboards may still
  need a separate USB HID driver because current input handling is PS/2 based.

## Completion criteria

- RSFS uses the common block layer and the legacy QEMU path remains compatible.
- Firmware-exposed NVMe, AHCI/SATA, and USB Block I/O devices can be selected
  safely, with 512-byte RSFS access and a defined 4Kn strategy.
- Missing/unsupported storage produces a useful diagnostic and never formats
  an unknown physical disk automatically.
- Native-driver support is claimed only for hardware that passes the recorded
  QEMU and physical-device verification matrix.
