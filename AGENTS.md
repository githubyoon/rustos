# Repository Guidelines

## Project Structure

RustOS is a `no_std`, `no_main` x86_64 operating system packaged as a UEFI application. `src/main.rs` owns boot and initialization; `src/gui.rs`, `src/apps.rs`, and `src/files_app.rs` implement the desktop and apps; `src/shell.rs` implements the in-kernel shell. RSFS lives in `src/rsfs.rs`, account storage in `src/users.rs`, and built-in coreutils in `src/coreutils/` (`fs.rs`, `text.rs`, `hash.rs`, `hashes.rs`, `extra.rs`, and `more.rs`). There is no separate userspace process model or in-repository automated test suite.

## Build and Run

- `./build.sh --release` builds the optimized UEFI image at `target/rustos-efi.img`; release builds should have zero warnings.
- `./run-gui.sh` launches the QEMU desktop.
- For behavior changes, verify the affected boot, GUI, shell, RSFS, or command path in QEMU. Use a copied image for stateful checks.
- Run `git diff --check` before committing. Do not commit generated `target/` files unless requested.

## Code Style and Architecture

Follow existing Rust formatting and naming: `snake_case` functions/modules, `UpperCamelCase` types, and focused command handlers. Keep the kernel `no_std`; use existing `alloc` and shared helpers rather than adding dependencies for small changes. Coreutils are built-ins dispatched by `src/coreutils/mod.rs`, not standalone programs.

Preserve UEFI boot and all Bochs VBE, VMware SVGA, and GOP display paths; GUI and shell behavior; and RSFS v1 compatibility. Do not change `CLOCK_OFFSET_SECS = -60` or erase RSFS data unless explicitly requested. First boot on an uninitialized volume opens the account setup GUI and starts later sessions as the first user. Root commands use the root-password-authenticated `sudo`, which caches successful authentication for 15 minutes per account; `sudo su root` opens a root shell, while direct `su root` is refused for regular users. Never expose passwords or password hashes in logs, tests, or documentation. Accounts and RSFS owner/group/other permission checks remain kernel context without process isolation; document that limit accurately. Unsupported coreutils facilities should report their limits clearly.

## Documentation and Changes

Document user-facing changes in the English README and its Korean, Japanese, Simplified Chinese, Spanish, French, and German translations. Keep changes focused and explain any compatibility limits.

Recent commits use short imperative subjects such as `Add ...`, `Expand ...`, and `Improve ...`; follow that pattern. Include a concise change summary and relevant QEMU verification in pull requests. The project owner requests completed changes be committed and pushed to `origin main`, with `/home/user/rustos_snapshot/` refreshed.
