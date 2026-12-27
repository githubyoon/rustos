#!/usr/bin/env bash
# Boot RustOS in a graphical QEMU window (OVMF UEFI -> GPT/FAT32 -> BOOTX64.EFI).
#
# The UEFI GOP framebuffer is shown in the GTK window; the serial console is
# also attached to this terminal, so you can type in either place.
# Quit QEMU with the window's X button or Ctrl+C in this terminal.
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

# Prefer GTK's X11 backend (XWayland on Plasma/GNOME Wayland sessions).
# The vmmouse device reports the host pointer position as absolute
# coordinates while it is over the window, so no pointer grab is needed
# (and grabbing would switch QEMU to relative motion, which vmmouse ignores).
if [[ -n "${DISPLAY:-}" ]]; then
    export GDK_BACKEND=x11
fi
# Always display guest pixels 1:1 so `res WxH` shows the exact framebuffer size.
export GDK_SCALE=1
export GDK_DPI_SCALE=1

echo "Booting RustOS (UEFI GUI, $IMG)"
qemu-system-x86_64 \
    -machine pc \
    -m 512M \
    -vga std \
    -global VGA.vgamem_mb=64 \
    -display gtk,show-menubar=off,zoom-to-fit=off \
    -serial stdio \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$OVMF_VARS" \
    -drive format=raw,file="$IMG" \
    -net none
