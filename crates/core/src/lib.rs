pub mod bootloader;
pub mod chroot;
pub mod config;
pub mod diagnostics;
pub mod disk;
pub mod error;
pub mod exec;
pub mod firmware;
pub mod protocol;

pub use bootloader::{Bootloader, BootloaderInfo};
pub use chroot::ChrootSession;
pub use diagnostics::{CheckStatus, DiagnosticCheck, FixAction};
pub use disk::{ParchInstallation, PartitionInfo, scan_system};
pub use error::{RecoveryError, Result};
pub use exec::CommandRunner;
pub use firmware::{FirmwareInfo, FirmwareMode, detect_firmware};
pub use protocol::{HelperEvent, LogLevel, ScanReport};

/// Return true if the current process is running as root (euid 0).
pub fn is_root() -> bool {
    nix::unistd::geteuid().is_root()
}
