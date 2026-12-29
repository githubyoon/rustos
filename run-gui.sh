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

# Pass the host primary monitor resolution to QEMU stdvga so OVMF GOP matches
# the real display instead of defaulting to 1280x800. Override with RUSTOS_RES=WxH
# or disable with RUSTOS_RES=default.
VGA_GEOM_ARGS=()
RES_SPEC="${RUSTOS_RES:-auto}"
if [[ "$RES_SPEC" == "auto" ]]; then
    if command -v xrandr >/dev/null 2>&1 && [[ -n "${DISPLAY:-}" ]]; then
        detected="$(xrandr --current 2>/dev/null | awk '/ connected primary / {for (i=1;i<=NF;i++) if ($i ~ /^[0-9]+x[0-9]+\+/) {sub(/\+.*/, "", $i); print $i; exit}}' || true)"
        if [[ -z "${detected:-}" ]]; then
            detected="$(xrandr --current 2>/dev/null | awk '/ connected / {for (i=1;i<=NF;i++) if ($i ~ /^[0-9]+x[0-9]+\+/) {sub(/\+.*/, "", $i); print $i; exit}}' || true)"
        fi
        RES_SPEC="${detected:-}"
    fi
    if [[ -z "$RES_SPEC" || "$RES_SPEC" == "auto" ]]; then
        # On Wayland, xrandr may be unavailable or show no outputs. Prefer the
        # connected internal panel, then any other connected DRM output.
        for connector in /sys/class/drm/card*-*; do
            [[ -r "$connector/status" && "$(cat "$connector/status")" == connected ]] || continue
            [[ "$(basename "$connector")" == *eDP-* && -s "$connector/modes" ]] || continue
            RES_SPEC="$(head -n 1 "$connector/modes")"
            break
        done
        if [[ -z "$RES_SPEC" || "$RES_SPEC" == "auto" ]]; then
            for connector in /sys/class/drm/card*-*; do
                [[ -r "$connector/status" && "$(cat "$connector/status")" == connected ]] || continue
                [[ -s "$connector/modes" ]] || continue
                RES_SPEC="$(head -n 1 "$connector/modes")"
                break
            done
        fi
    fi
fi
if [[ "$RES_SPEC" =~ ^([0-9]+)[xX]([0-9]+)$ ]]; then
    gw="${BASH_REMATCH[1]}"
    gh="${BASH_REMATCH[2]}"
    # Bochs VBE requires width to be a multiple of 8 and supports up to 5120x2880 with 64 MiB VRAM.
    gw=$(( (gw / 8) * 8 ))
    if (( gw >= 640 && gh >= 480 && gw <= 5120 && gh <= 2880 )); then
        VGA_GEOM_ARGS=(-global "VGA.xres=${gw}" -global "VGA.yres=${gh}")
    fi
fi

echo "Booting RustOS (UEFI GUI, $IMG${VGA_GEOM_ARGS:+, display ${gw}x${gh}})"
qemu-system-x86_64 \
    -machine pc \
    -m 512M \
    -vga std \
    -global VGA.vgamem_mb=64 \
    "${VGA_GEOM_ARGS[@]}" \
    -display gtk,show-menubar=off,zoom-to-fit=off \
    -serial stdio \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$OVMF_VARS" \
    -drive format=raw,file="$IMG" \
    -net none
