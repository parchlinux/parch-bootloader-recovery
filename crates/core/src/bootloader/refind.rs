use crate::bootloader::Bootloader;
use crate::chroot::ChrootSession;
use crate::error::{RecoveryError, Result};
use crate::firmware::{FirmwareInfo, FirmwareMode};

pub fn reinstall<F>(
    session: &ChrootSession,
    firmware: &FirmwareInfo,
    esp_mountpoint: Option<&str>,
    mut on_line: F,
) -> Result<String>
where
    F: FnMut(bool, String),
{
    if firmware.mode != FirmwareMode::Uefi {
        return Err(RecoveryError::UnsupportedForFirmware {
            bootloader: Bootloader::Refind,
            firmware: firmware.mode,
        });
    }

    let esp = esp_mountpoint.ok_or(RecoveryError::EspNotFound)?;

    on_line(
        false,
        format!("Installing rEFInd (UEFI) using ESP mounted at {esp}..."),
    );

    session.run_streaming(&["refind-install", "--yes"], &mut on_line)?;

    // Check if refind_linux.conf exists in /boot (informational only).
    if !session.root().join("boot/refind_linux.conf").exists() {
        on_line(
            true,
            "Note: /boot/refind_linux.conf was not found. rEFInd will auto-detect kernels, \
             or you can review boot options after reboot."
                .to_string(),
        );
    }

    Ok(format!(
        "rEFInd (UEFI) reinstalled using ESP at {esp}."
    ))
}
