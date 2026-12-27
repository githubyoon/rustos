#!/usr/bin/env bash
# Build RustOS as a UEFI application (EFI/BOOT/BOOTX64.EFI) and package it
# into a GPT + FAT32 UEFI-bootable disk image (target/rustos-efi.img).
set -euo pipefail
cd "$(dirname "$0")"

PROFILE="debug"
for arg in "$@"; do
    case "$arg" in
        --release|-r) PROFILE="release" ;;
        --profile=*) PROFILE="${arg#--profile=}" ;;
    esac
done

rustup target add x86_64-unknown-uefi >/dev/null 2>&1 || true

cargo build --target x86_64-unknown-uefi "$@"

EFI_SRC="target/x86_64-unknown-uefi/${PROFILE}/rustos.efi"
ESP_DIR="target/esp"
BOOT_EFI="${ESP_DIR}/EFI/BOOT/BOOTX64.EFI"
IMG="target/rustos-efi.img"

mkdir -p "$(dirname "$BOOT_EFI")"
cp "$EFI_SRC" "$BOOT_EFI"
python3 scripts/mkimg.py "$BOOT_EFI" "$IMG"

echo
echo "Built: $BOOT_EFI"
echo "  size : $(stat -c %s "$BOOT_EFI") bytes"
echo "Built: $IMG"
echo "  size : $(stat -c %s "$IMG") bytes"
file "$BOOT_EFI" 2>/dev/null || true
