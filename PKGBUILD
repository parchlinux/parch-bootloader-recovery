# Maintainer: Parch Linux Team
pkgname=parch-recovery
pkgver=0.1.0
pkgrel=1
pkgdesc="Detect Arch-based GNU/Linux installations, diagnose kernel-panic boot issues, and reinstall GRUB or rEFInd"
arch=('x86_64' 'aarch64')
url="https://github.com/ParchLinux/parch-bootloader-recovery"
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
  'mkinitcpio: Rebuild initramfs images during recovery'
)
conflicts=('parch-bootloader-recovery')
replaces=('parch-bootloader-recovery')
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
  install -Dm755 target/release/parch-recovery-gui "$pkgdir/usr/bin/parch-recovery-gui"
  install -Dm755 target/release/parch-recovery-helper "$pkgdir/usr/bin/parch-recovery-helper"
  ln -s parch-recovery-gui "$pkgdir/usr/bin/parch-recovery"

  install -Dm644 data/org.parchlinux.Recovery.svg \
    "$pkgdir/usr/share/icons/hicolor/scalable/apps/org.parchlinux.Recovery.svg"
  install -Dm644 data/org.parchlinux.Recovery.desktop \
    "$pkgdir/usr/share/applications/org.parchlinux.Recovery.desktop"
  install -Dm644 data/org.parchlinux.Recovery.policy \
    "$pkgdir/usr/share/polkit-1/actions/org.parchlinux.Recovery.policy"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
