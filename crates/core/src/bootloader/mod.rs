pub mod grub;
pub mod refind;

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::chroot::ChrootSession;
use crate::error::{RecoveryError, Result};
use crate::firmware::{FirmwareInfo, FirmwareMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bootloader {
    Grub,
    Refind,
}

impl Bootloader {
    pub const ALL: [Bootloader; 2] = [Bootloader::Grub, Bootloader::Refind];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Grub => "GRUB",
            Self::Refind => "rEFInd",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Grub => "Reinstall GRUB and regenerate grub.cfg",
            Self::Refind => "Reinstall rEFInd UEFI boot manager",
        }
    }

    pub fn supports_firmware(self, mode: FirmwareMode) -> bool {
        match self {
            Self::Grub => true,
            Self::Refind => mode == FirmwareMode::Uefi,
        }
    }

    pub fn as_cli_str(self) -> &'static str {
        match self {
            Self::Grub => "grub",
            Self::Refind => "refind",
        }
    }
}

impl fmt::Display for Bootloader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

impl std::str::FromStr for Bootloader {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "grub" => Ok(Self::Grub),
            "refind" => Ok(Self::Refind),
            other => Err(format!("Unknown bootloader `{other}`. Expected `grub` or `refind`.")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootloaderInfo {
    pub kind: Bootloader,
    pub display_name: String,
    pub description: String,
    pub installed: bool,
    pub supported_by_firmware: bool,
    pub available: bool,
    pub reason: Option<String>,
}

/// Check if a binary exists inside the target root filesystem.
pub fn target_has_binary(root: &Path, name: &str) -> bool {
    const DIRS: &[&str] = &["usr/bin", "usr/sbin", "bin", "sbin"];
    DIRS.iter().any(|dir| root.join(dir).join(name).exists())
}

/// Return whether the given bootloader is installed in the target root filesystem.
pub fn is_installed_in_root(root: &Path, bootloader: Bootloader) -> bool {
    match bootloader {
        Bootloader::Grub => {
            target_has_binary(root, "grub-install") && target_has_binary(root, "grub-mkconfig")
        }
        Bootloader::Refind => target_has_binary(root, "refind-install"),
    }
}

/// Inspect the target root and report compatibility + installation status for every
/// supported bootloader.
pub fn detect_bootloaders_in_root(root: &Path, firmware: FirmwareMode) -> Vec<BootloaderInfo> {
    Bootloader::ALL
        .into_iter()
        .map(|kind| {
            let supported_by_firmware = kind.supports_firmware(firmware);
            let installed = is_installed_in_root(root, kind);
            let available = supported_by_firmware && installed;

            let reason = if !supported_by_firmware {
                Some(format!("{} requires UEFI firmware", kind.display_name()))
            } else if !installed {
                Some(format!(
                    "{} is not installed on this system",
                    kind.display_name()
                ))
            } else {
                None
            };

            BootloaderInfo {
                kind,
                display_name: kind.display_name().to_string(),
                description: kind.description().to_string(),
                installed,
                supported_by_firmware,
                available,
                reason,
            }
        })
        .collect()
}

/// Validate that a bootloader can be reinstalled on the target root under the given firmware mode.
pub fn ensure_bootloader_usable(
    root: &Path,
    device: &str,
    bootloader: Bootloader,
    firmware: FirmwareMode,
    dry_run: bool,
) -> Result<()> {
    if !bootloader.supports_firmware(firmware) {
        return Err(RecoveryError::UnsupportedForFirmware {
            bootloader,
            firmware,
        });
    }
    if !dry_run && !is_installed_in_root(root, bootloader) {
        return Err(RecoveryError::BootloaderNotInstalled {
            bootloader,
            device: device.to_string(),
        });
    }
    Ok(())
}

/// Reinstall the requested bootloader inside an already-prepared chroot session.
pub fn reinstall_bootloader<F>(
    session: &ChrootSession,
    parent_disk: &str,
    bootloader: Bootloader,
    firmware: &FirmwareInfo,
    esp_mountpoint: Option<&str>,
    on_line: F,
) -> Result<String>
where
    F: FnMut(bool, String),
{
    match bootloader {
        Bootloader::Grub => grub::reinstall(session, parent_disk, firmware, esp_mountpoint, on_line),
        Bootloader::Refind => refind::reinstall(session, firmware, esp_mountpoint, on_line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_root(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pbr-bl-{tag}-{nanos}"));
        fs::create_dir_all(dir.join("usr/bin")).unwrap();
        dir
    }

    #[test]
    fn bios_only_allows_grub_even_if_refind_installed() {
        let root = make_temp_root("bios");
        fs::write(root.join("usr/bin/grub-install"), "").unwrap();
        fs::write(root.join("usr/bin/grub-mkconfig"), "").unwrap();
        fs::write(root.join("usr/bin/refind-install"), "").unwrap();

        let list = detect_bootloaders_in_root(&root, FirmwareMode::Bios);
        let grub = list.iter().find(|b| b.kind == Bootloader::Grub).unwrap();
        let refind = list.iter().find(|b| b.kind == Bootloader::Refind).unwrap();

        assert!(grub.available);
        assert!(refind.installed);
        assert!(!refind.supported_by_firmware);
        assert!(!refind.available);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn uefi_hides_refind_when_not_installed() {
        let root = make_temp_root("uefi-grub-only");
        fs::write(root.join("usr/bin/grub-install"), "").unwrap();
        fs::write(root.join("usr/bin/grub-mkconfig"), "").unwrap();

        let list = detect_bootloaders_in_root(&root, FirmwareMode::Uefi);
        let grub = list.iter().find(|b| b.kind == Bootloader::Grub).unwrap();
        let refind = list.iter().find(|b| b.kind == Bootloader::Refind).unwrap();

        assert!(grub.available);
        assert!(!refind.installed);
        assert!(refind.supported_by_firmware);
        assert!(!refind.available);

        let _ = fs::remove_dir_all(&root);
    }
}
