# parch-bootloader-recovery

A Rust rewrite of `parch-grub-fixer` structured as a Cargo workspace with a
GTK4 + Libadwaita + Blueprint frontend and a separate privileged helper.

## Workspace Crates

- **`crates/core` (`parch-bootloader-core`)**: Firmware detection (`UEFI` /
  `Legacy BIOS` + `efivars`), `lsblk -J` and `etc/fstab` parsing, Parch Linux
  root discovery (including `btrfs` subvolumes), installed bootloader
  detection, RAII `chroot` session management, and GRUB / rEFInd reinstallation.
- **`crates/helper` (`parch-bootloader-helper`)**: Privileged CLI helper
  invoked via `pkexec` with JSON-line events (`scan` and `repair`).
- **`crates/gui` (`parch-bootloader-gui`)**: Unprivileged GTK4 + Libadwaita
  desktop app whose UI is authored in Blueprint (`.blp`) and compiled into a
  `GResource` by `build.rs`.

## Bootloader Rules

- **UEFI**: Supports `GRUB` (`--bootloader-id=Parch`) and `rEFInd` — only if
  already installed on the selected Parch Linux installation.
- **Legacy BIOS**: Supports `GRUB` (`--target=i386-pc`) only — only if already
  installed on the selected Parch Linux installation.

## Requirements

- Rust toolchain (edition 2024)
- `gtk4`, `libadwaita`, `blueprint-compiler`, `glib-compile-resources`
- `util-linux` (`lsblk`, `findmnt`, `mount`, `umount`) and `polkit` (`pkexec`)

## Build & Test

```sh
cargo build --workspace
cargo test --workspace
```

Run the GUI (automatically locates the sibling `parch-bootloader-helper` binary):

```sh
./target/debug/parch-bootloader-gui
```

## Packaging Notes

For system installation:

- Install `parch-bootloader-gui` and `parch-bootloader-helper` to `/usr/bin/`.
- Install `data/org.parchlinux.BootloaderRecovery.policy` to
  `/usr/share/polkit-1/actions/`.
- Install `data/org.parchlinux.BootloaderRecovery.desktop` to
  `/usr/share/applications/`.
