#!/usr/bin/env bash
# Boot RustOS in headless QEMU (OVMF UEFI -> GPT/FAT32 -> BOOTX64.EFI).
#
# Quit QEMU with Ctrl+A then X (or type `shutdown` in the shell).
set -euo pipefail
cd "$(dirname "$0")"

IMG="target/rustos-efi.img"
[[ -f "$IMG" ]] || ./build.sh

OVMF_CODE=""
OVMF_VARS_SRC=""
for pair in \
    "/usr/share/edk2/x64/OVMF_CODE.4m.fd:/usr/share/edk2/x64/OVMF_VARS.4m.fd" \
    "/usr/share/OVMF/OVMF_CODE_4M.fd:/usr/share/OVMF/OVMF_VARS_4M.fd" \
    "/usr/share/OVMF/OVMF_CODE.fd:/usr/share/OVMF/OVMF_VARS.fd" \
    "/usr/share/edk2-ovmf/x64/OVMF_CODE.fd:/usr/share/edk2-ovmf/x64/OVMF_VARS.fd"; do
    code="${pair%%:*}"
    vars="${pair#*:}"
    if [[ -f "$code" && -f "$vars" ]]; then
        OVMF_CODE="$code"
        OVMF_VARS_SRC="$vars"
        break
    fi
done

if [[ -z "$OVMF_CODE" ]]; then
    echo "error: OVMF firmware not found (install edk2-ovmf / ovmf)" >&2
    exit 1
fi

OVMF_VARS="target/OVMF_VARS.fd"
mkdir -p target
[[ -f "$OVMF_VARS" ]] || cp "$OVMF_VARS_SRC" "$OVMF_VARS"

echo "Booting RustOS (UEFI/OVMF, $IMG)"
qemu-system-x86_64 \
    -machine pc \
    -m 512M \
    -vga std \
    -global VGA.vgamem_mb=64 \
    -display none \
    -serial stdio \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$OVMF_VARS" \
    -drive format=raw,file="$IMG" \
    -net none
