use thiserror::Error;

use crate::bootloader::Bootloader;
use crate::firmware::FirmwareMode;

#[derive(Debug, Error)]
pub enum RecoveryError {
    #[error("This operation requires root privileges.")]
    NotRoot,

    #[error("Command failed: {command}\n{detail}")]
    CommandFailed { command: String, detail: String },

    #[error("Failed to parse JSON output from `{command}`: {source}")]
    JsonParse {
        command: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("I/O error on `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("No Arch-based GNU/Linux installations were found on this machine.")]
    NoInstallationsFound,

    #[error("Could not determine the parent disk for partition `{0}`.")]
    ParentDiskNotFound(String),

    #[error("Bootloader `{bootloader}` is not supported in {firmware} mode.")]
    UnsupportedForFirmware {
        bootloader: Bootloader,
        firmware: FirmwareMode,
    },

    #[error("Bootloader `{bootloader}` is not installed on the target system ({device}).")]
    BootloaderNotInstalled {
        bootloader: Bootloader,
        device: String,
    },

    #[error("No EFI System Partition (ESP) was found or selected for UEFI installation.")]
    EspNotFound,

    #[error("Invalid ESP mountpoint `{0}`. Expected one of /boot, /efi, or /boot/efi.")]
    InvalidEspMountpoint(String),

    #[error("Device `{0}` was not found.")]
    DeviceNotFound(String),
}

pub type Result<T> = std::result::Result<T, RecoveryError>;
