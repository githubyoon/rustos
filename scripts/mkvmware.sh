#!/usr/bin/env bash
# Package the existing RustOS UEFI build for VMware Workstation:
#   target/vmware/RustOS/RustOS.vmdk  (IDE disk converted from rustos-efi.img)
#   target/vmware/RustOS/RustOS.vmx   (UEFI VM, 512 MiB RAM, serial -> serial.log)
#   target/rustos.iso                 (UEFI El Torito bootable ISO)
#   target/vmware/RustOS/RustOS.iso   (copy for convenience)
#
# Run ./build.sh --release first.  The bundle attaches the VMDK to ide0:0
# because that path works with the kernel's legacy ATA PIO backend without
# relying on firmware Block I/O or keeping Boot Services alive.  Firmware-
# exposed SATA/NVMe/USB/SCSI disks may work through UEFI Block I/O depending on
# the virtual controller and firmware.  A native NVMe polling fallback handles
# controllers firmware does not expose as usable Block I/O (VMware NVMe remains
# unverified), while native AHCI/SCSI drivers are not implemented; use
# `disk`/`storage` to check detection.
set -euo pipefail
cd "$(dirname "$0")/.."

IMG="target/rustos-efi.img"
EFI="target/esp/EFI/BOOT/BOOTX64.EFI"
OUT_DIR="target/vmware/RustOS"
ISO="target/rustos.iso"

if [[ ! -f "$IMG" || ! -f "$EFI" ]]; then
    echo "error: $IMG or $EFI not found; run ./build.sh --release first" >&2
    exit 1
fi
command -v qemu-img >/dev/null 2>&1 || {
    echo "error: qemu-img not found (install qemu / qemu-utils)" >&2
    exit 1
}

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"

echo "Converting $IMG -> $OUT_DIR/RustOS.vmdk (IDE monolithicSparse)"
qemu-img convert -f raw -O vmdk \
    -o adapter_type=ide,subformat=monolithicSparse \
    "$IMG" "$OUT_DIR/RustOS.vmdk"

cat > "$OUT_DIR/RustOS.vmx" <<'EOF'
.encoding = "UTF-8"
config.version = "8"
virtualHW.version = "21"
displayName = "RustOS"
guestOS = "other-64"
firmware = "efi"
uefi.secureBoot.enabled = "FALSE"
memsize = "512"
numvcpus = 1
pciBridge0.present = "TRUE"
pciBridge4.present = "TRUE"
pciBridge4.virtualDev = "pcieRootPort"
pciBridge4.functions = "8"
pciBridge5.present = "TRUE"
pciBridge5.virtualDev = "pcieRootPort"
pciBridge5.functions = "8"
pciBridge6.present = "TRUE"
pciBridge6.virtualDev = "pcieRootPort"
pciBridge6.functions = "8"
pciBridge7.present = "TRUE"
pciBridge7.virtualDev = "pcieRootPort"
pciBridge7.functions = "8"
vmci0.present = "TRUE"
hpet0.present = "TRUE"
nvram = "RustOS.nvram"
ide0:0.present = "TRUE"
ide0:0.fileName = "RustOS.vmdk"
ide0:0.deviceType = "disk"
ide1:0.present = "FALSE"
floppy0.present = "FALSE"
ethernet0.present = "FALSE"
usb.present = "TRUE"
ehci.present = "TRUE"
sound.present = "FALSE"
svga.autodetect = "FALSE"
svga.vramSize = "67108864"
svga.maxWidth = "5120"
svga.maxHeight = "2880"
mks.enable3d = "FALSE"
serial0.present = "TRUE"
serial0.fileType = "file"
serial0.fileName = "serial.log"
serial0.tryNoRxLoss = "FALSE"
tools.syncTime = "FALSE"
EOF

echo "Building UEFI bootable ISO -> $ISO"
python3 scripts/mkefiiso.py "$EFI" "$ISO" "RUSTOS"
cp "$ISO" "$OUT_DIR/RustOS.iso"

echo
echo "VMware bundle:"
ls -lh "$OUT_DIR/RustOS.vmx" "$OUT_DIR/RustOS.vmdk" "$OUT_DIR/RustOS.iso" "$ISO"
