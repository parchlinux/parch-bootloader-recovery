# parch-bootloader-recovery

A GRUB/refind bootloader recovery tool for Arch based distros , written in rust , structured as a Cargo workspace with a
GTK4 + Libadwaita + Blueprint frontend and a separate privileged helper.

![PBF Screenshot](images/screenshot.png)

## Workspace Crates

- **`crates/core` (`parch-bootloader-core`)**: Firmware detection (`UEFI` /
  `Legacy BIOS` + `efivars`), `lsblk -J` and `etc/fstab` parsing, Arch-based
  GNU/Linux root discovery (including multi-mountpoint `btrfs` subvolumes),
  installed bootloader detection, RAII `chroot` session management, and
  GRUB / rEFInd reinstallation.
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

Run the GUI (build the full workspace first so the sibling `parch-bootloader-helper` binary is available):

```sh
cargo build --workspace
cargo run
```

Run in dry-run mode (preview commands without modifying disks or NVRAM):

```sh
parch-bootloader-recovery --dry-run
```

## Install with `makepkg`

```sh
makepkg -si
parch-bootloader-recovery
```

Installed paths:

- `/usr/bin/parch-bootloader-gui` (and symlink `/usr/bin/parch-bootloader-recovery`)
- `/usr/bin/parch-bootloader-helper`
- `/usr/share/icons/hicolor/scalable/apps/org.parchlinux.BootloaderRecovery.svg`
- `/usr/share/applications/org.parchlinux.BootloaderRecovery.desktop`
- `/usr/share/polkit-1/actions/org.parchlinux.BootloaderRecovery.policy`

This project is licensed under GPL3
