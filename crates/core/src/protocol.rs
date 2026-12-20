use serde::{Deserialize, Serialize};

use crate::bootloader::Bootloader;
use crate::disk::{EspPartition, ParchInstallation};
use crate::firmware::FirmwareInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanReport {
    pub firmware: FirmwareInfo,
    pub installations: Vec<ParchInstallation>,
    pub esp_partitions: Vec<EspPartition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepairRequest {
    pub device: String,
    pub subvolume: Option<String>,
    pub bootloader: Bootloader,
    pub esp_device: Option<String>,
    pub esp_mountpoint: Option<String>,
    pub dry_run: bool,
}

/// JSON-line events emitted by `parch-bootloader-helper` and consumed by the GUI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HelperEvent {
    Log {
        level: LogLevel,
        message: String,
    },
    Progress {
        step: String,
        fraction: Option<f64>,
    },
    ScanComplete {
        report: ScanReport,
    },
    RepairComplete {
        bootloader: Bootloader,
        device: String,
        message: String,
    },
    Error {
        message: String,
    },
}
