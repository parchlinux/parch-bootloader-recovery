use std::fmt;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{EFI_SYS_PATH, EFI_VARS_PATH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirmwareMode {
    Uefi,
    Bios,
}

impl fmt::Display for FirmwareMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uefi => write!(f, "UEFI"),
            Self::Bios => write!(f, "Legacy BIOS"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirmwareInfo {
    pub mode: FirmwareMode,
    pub arch: String,
    pub grub_target: String,
    pub efi_vars_available: bool,
    pub warning: Option<String>,
}

pub fn grub_efi_target_for_arch(arch: &str) -> &'static str {
    match arch {
        "aarch64" => "arm64-efi",
        "x86" => "i386-efi",
        _ => "x86_64-efi",
    }
}

/// Detect whether the running host booted in UEFI or Legacy BIOS mode.
pub fn detect_firmware() -> FirmwareInfo {
    detect_firmware_at(
        Path::new(EFI_SYS_PATH),
        Path::new(EFI_VARS_PATH),
        std::env::consts::ARCH,
    )
}

pub fn detect_firmware_at(efi_sys: &Path, efi_vars: &Path, arch: &str) -> FirmwareInfo {
    let is_uefi = efi_sys.is_dir();

    if is_uefi {
        let efi_vars_available = efi_vars.is_dir();
        let efi_vars_non_empty = efi_vars_available
            && fs::read_dir(efi_vars)
                .map(|mut it| it.next().is_some())
                .unwrap_or(false);

        let warning = if !efi_vars_available {
            Some(
                "UEFI firmware detected, but /sys/firmware/efi/efivars is missing. \
                 Boot entry creation in NVRAM may fail."
                    .to_string(),
            )
        } else if !efi_vars_non_empty {
            Some(
                "efivars directory is empty (the efivarfs module may not be mounted). \
                 Ensure efivarfs is mounted before updating UEFI boot entries."
                    .to_string(),
            )
        } else {
            None
        };

        FirmwareInfo {
            mode: FirmwareMode::Uefi,
            arch: arch.to_string(),
            grub_target: grub_efi_target_for_arch(arch).to_string(),
            efi_vars_available: efi_vars_available && efi_vars_non_empty,
            warning,
        }
    } else {
        FirmwareInfo {
            mode: FirmwareMode::Bios,
            arch: arch.to_string(),
            grub_target: "i386-pc".to_string(),
            efi_vars_available: false,
            warning: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pbr-fw-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_bios_when_efi_dir_missing() {
        let missing = Path::new("/nonexistent/efi/path/for/test");
        let info = detect_firmware_at(missing, missing, "x86_64");
        assert_eq!(info.mode, FirmwareMode::Bios);
        assert_eq!(info.grub_target, "i386-pc");
        assert!(!info.efi_vars_available);
        assert!(info.warning.is_none());
    }

    #[test]
    fn detects_uefi_with_efivars_warning_when_empty() {
        let efi = unique_temp_dir("uefi");
        let vars = efi.join("efivars");
        fs::create_dir_all(&vars).unwrap();

        let info = detect_firmware_at(&efi, &vars, "x86_64");
        assert_eq!(info.mode, FirmwareMode::Uefi);
        assert_eq!(info.grub_target, "x86_64-efi");
        assert!(!info.efi_vars_available);
        assert!(info.warning.is_some());

        let _ = fs::remove_dir_all(&efi);
    }

    #[test]
    fn detects_uefi_with_populated_efivars_and_arm64_target() {
        let efi = unique_temp_dir("uefi-arm");
        let vars = efi.join("efivars");
        fs::create_dir_all(&vars).unwrap();
        fs::write(vars.join("BootCurrent-fake"), b"\x00\x00").unwrap();

        let info = detect_firmware_at(&efi, &vars, "aarch64");
        assert_eq!(info.mode, FirmwareMode::Uefi);
        assert_eq!(info.grub_target, "arm64-efi");
        assert!(info.efi_vars_available);
        assert!(info.warning.is_none());

        let _ = fs::remove_dir_all(&efi);
    }
}
