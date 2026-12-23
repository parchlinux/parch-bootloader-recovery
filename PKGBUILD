# Maintainer: Parch Linux Team
pkgname=parch-bootloader-recovery
pkgver=0.1.0
pkgrel=5
pkgdesc="Detect Arch-based GNU/Linux installations and reinstall GRUB or rEFInd"
arch=('x86_64' 'aarch64')
url="https://github.com/ParchLinux/parch-grub-fixer"
license=('GPL-3.0-or-later')
depends=(
  'gtk4'
  'libadwaita'
  'polkit'
  'util-linux'
  'hicolor-icon-theme'
)
makedepends=(
  'rust'
  'cargo'
  'blueprint-compiler'
  'glib2'
  'pkgconf'
)
optdepends=(
  'grub: Reinstall GRUB bootloader (UEFI and Legacy BIOS)'
  'refind: Reinstall rEFInd UEFI boot manager'
  'efibootmgr: Manage UEFI NVRAM boot entries'
)
options=('!lto')

prepare() {
  cd "$startdir"
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  cd "$startdir"
  cargo build --frozen --release --bins --workspace
}

check() {
  cd "$startdir"
  cargo test --frozen --workspace
}

package() {
  cd "$startdir"
  install -Dm755 target/release/parch-bootloader-gui "$pkgdir/usr/bin/parch-bootloader-gui"
  install -Dm755 target/release/parch-bootloader-helper "$pkgdir/usr/bin/parch-bootloader-helper"
  ln -s parch-bootloader-gui "$pkgdir/usr/bin/parch-bootloader-recovery"

  install -Dm644 data/org.parchlinux.BootloaderRecovery.svg \
    "$pkgdir/usr/share/icons/hicolor/scalable/apps/org.parchlinux.BootloaderRecovery.svg"
  install -Dm644 data/org.parchlinux.BootloaderRecovery.desktop \
    "$pkgdir/usr/share/applications/org.parchlinux.BootloaderRecovery.desktop"
  install -Dm644 data/org.parchlinux.BootloaderRecovery.policy \
    "$pkgdir/usr/share/polkit-1/actions/org.parchlinux.BootloaderRecovery.policy"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
