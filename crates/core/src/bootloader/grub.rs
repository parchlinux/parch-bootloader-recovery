use crate::chroot::ChrootSession;
use crate::config::GRUB_BOOTLOADER_ID;
use crate::error::{RecoveryError, Result};
use crate::firmware::{FirmwareInfo, FirmwareMode};

/// Build the `grub-install` argument list inside chroot.
pub fn build_install_args(
    firmware: &FirmwareInfo,
    parent_disk: &str,
    esp_mountpoint: Option<&str>,
) -> Result<Vec<String>> {
    match firmware.mode {
        FirmwareMode::Uefi => {
            let esp = esp_mountpoint.ok_or(RecoveryError::EspNotFound)?;
            Ok(vec![
                "grub-install".to_string(),
                format!("--target={}", firmware.grub_target),
                format!("--efi-directory={esp}"),
                format!("--bootloader-id={GRUB_BOOTLOADER_ID}"),
            ])
        }
        FirmwareMode::Bios => Ok(vec![
            "grub-install".to_string(),
            "--target=i386-pc".to_string(),
            parent_disk.to_string(),
        ]),
    }
}

pub fn reinstall<F>(
    session: &ChrootSession,
    parent_disk: &str,
    firmware: &FirmwareInfo,
    esp_mountpoint: Option<&str>,
    mut on_line: F,
) -> Result<String>
where
    F: FnMut(bool, String),
{
    let install_args = build_install_args(firmware, parent_disk, esp_mountpoint)?;
    let arg_refs: Vec<&str> = install_args.iter().map(String::as_str).collect();

    on_line(
        false,
        format!(
            "Installing GRUB ({}) with: {}",
            firmware.mode,
            install_args.join(" ")
        ),
    );
    session.run_streaming(&arg_refs, &mut on_line)?;

    on_line(false, "Regenerating /boot/grub/grub.cfg...".to_string());
    session.run_streaming(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"], &mut on_line)?;

    match firmware.mode {
        FirmwareMode::Uefi => Ok(format!(
            "GRUB (UEFI, bootloader-id={GRUB_BOOTLOADER_ID}) reinstalled and grub.cfg regenerated."
        )),
        FirmwareMode::Bios => Ok(format!(
            "GRUB (BIOS) reinstalled to {parent_disk} and grub.cfg regenerated."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_uefi_grub_command_with_parch_bootloader_id() {
        let fw = FirmwareInfo {
            mode: FirmwareMode::Uefi,
            arch: "x86_64".into(),
            grub_target: "x86_64-efi".into(),
            efi_vars_available: true,
            warning: None,
        };
        let args = build_install_args(&fw, "/dev/nvme0n1", Some("/boot/efi")).unwrap();
        assert_eq!(
            args,
            vec![
                "grub-install",
                "--target=x86_64-efi",
                "--efi-directory=/boot/efi",
                "--bootloader-id=Parch",
            ]
        );
    }

    #[test]
    fn uefi_grub_requires_esp_mountpoint() {
        let fw = FirmwareInfo {
            mode: FirmwareMode::Uefi,
            arch: "x86_64".into(),
            grub_target: "x86_64-efi".into(),
            efi_vars_available: true,
            warning: None,
        };
        assert!(matches!(
            build_install_args(&fw, "/dev/sda", None),
            Err(RecoveryError::EspNotFound)
        ));
    }

    #[test]
    fn builds_bios_grub_command_targeting_parent_disk() {
        let fw = FirmwareInfo {
            mode: FirmwareMode::Bios,
            arch: "x86_64".into(),
            grub_target: "i386-pc".into(),
            efi_vars_available: false,
            warning: None,
        };
        let args = build_install_args(&fw, "/dev/sda", None).unwrap();
        assert_eq!(args, vec!["grub-install", "--target=i386-pc", "/dev/sda"]);
    }
}
