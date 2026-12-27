# RustOS Agent Guide

## Project

- RustOS is a `no_std`, `no_main` x86_64 OS that boots as `EFI/BOOT/BOOTX64.EFI`.
- The kernel, shell, GUI, apps, and RSFS filesystem are in `src/`. The UEFI entry point and boot sequence are in `src/main.rs`.
- Display paths include Bochs VBE, VMware SVGA II, and UEFI GOP. Keep all three paths working.
- The shell and coreutils are in-kernel; RustOS does not spawn separate command processes.
- The project is GPL-3.0-or-later. Keep the English README and its Korean, Japanese, Simplified Chinese, Spanish, French, and German translations in sync when documenting user-facing changes.

## Important Behavior to Preserve

- Preserve UEFI boot, VMware SVGA/GOP/VBE mode switching, GUI apps, shell behavior, and RSFS v1 disk compatibility.
- Do not change `CLOCK_OFFSET_SECS` from `-60` unless the user explicitly asks.
- Do not run `format` or otherwise erase the user's RSFS data. `scripts/mkimg.py` is intended to preserve the existing RSFS partition when rebuilding the image.
- The first boot on an uninitialized RSFS volume runs the account setup GUI. Accounts are stored in `/etc/passwd`; the current session is root. `useradd` creates account records and can create a home directory. User switching and per-user permission enforcement are not implemented.
- Never print or log password values or hashes. Do not put credentials into test output, README files, or shell transcripts.
- Some coreutils commands cannot provide process, device-node, symlink, or SELinux behavior because the kernel lacks those facilities. Keep unsupported behavior explicit and do not claim complete GNU compatibility.

## Code Layout

- `src/rsfs.rs`: RSFS metadata, disk I/O, directory and file operations. Preserve the on-disk v1 layout and existing-file compatibility.
- `src/users.rs`: persistent account records and account ID allocation.
- `src/gui.rs`: desktop and first-boot setup UI. `src/apps.rs` and `src/files_app.rs` hold built-in apps.
- `src/shell.rs`: command parsing, console input, pipeline capture, and redirection.
- `src/coreutils/mod.rs`: coreutils dispatch, shared helpers, command names, and common commands.
- `src/coreutils/fs.rs`, `text.rs`, `hash.rs`, `hashes.rs`, `extra.rs`, `more.rs`: command implementations grouped by function.
- Prefer existing `alloc` and `no_std` patterns. Check that new code does not depend on `std` APIs or unsupported floating-point helpers.

## Build and Verification

- Build the release UEFI image with `./build.sh --release`.
- The project expects a warning-free release build.
- `./run-gui.sh` starts the QEMU GUI when a graphical check is needed.
- For serial-driven QEMU checks, existing helper scripts and batches may be available under `/tmp/opencode`; treat those as local test fixtures, not project source.
- Verify targeted behavior in QEMU when a change affects boot, GUI input, persistent RSFS data, shell parsing, or command output. Use a copied disk image for destructive or stateful checks.
- Do not add dependencies or broad refactors for a small feature. Keep the existing UI and shell workflows intact.

## Change Workflow

- Read the relevant code and preserve established style before editing.
- Keep changes focused and update the multilingual README when a user-facing command or boot flow changes.
- Run `git diff --check` before committing. Do not commit generated build output unless the task requires it.
- The project owner has requested that completed changes be committed and pushed to `origin main`, and that `/home/user/rustos_snapshot/` be refreshed. Keep that workflow unless the user steers otherwise.
