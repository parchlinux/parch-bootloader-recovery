use std::io::{self, Write};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use parch_bootloader_core::bootloader::{
    Bootloader, ensure_bootloader_usable, reinstall_bootloader,
};
use parch_bootloader_core::chroot::{ChrootSession, normalize_esp_mountpoint};
use parch_bootloader_core::disk::{
    find_esp_partitions, get_mountpoint, get_parent_disk, list_partitions, scan_system,
};
use parch_bootloader_core::error::{RecoveryError, Result};
use parch_bootloader_core::exec::CommandRunner;
use parch_bootloader_core::firmware::{FirmwareMode, detect_firmware};
use parch_bootloader_core::is_root;
use parch_bootloader_core::protocol::{HelperEvent, LogLevel, ScanReport};

#[derive(Debug, Parser)]
#[command(
    name = "parch-bootloader-helper",
    version,
    about = "Privileged helper for Parch Bootloader Recovery"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Detect firmware mode, Parch Linux installations, installed bootloaders, and ESPs.
    Scan,

    /// Reinstall the selected bootloader on a Parch Linux installation.
    Repair {
        /// Root partition device path (e.g. /dev/nvme0n1p2).
        #[arg(long)]
        device: String,

        /// Optional btrfs subvolume (e.g. @).
        #[arg(long)]
        subvolume: Option<String>,

        /// Bootloader to reinstall: grub or refind.
        #[arg(long)]
        bootloader: Bootloader,

        /// Optional separate /boot partition device path.
        #[arg(long)]
        boot: Option<String>,

        /// EFI System Partition device path (required on UEFI if not already mounted).
        #[arg(long)]
        esp: Option<String>,

        /// ESP mountpoint inside the target root (/boot, /efi, or /boot/efi).
        #[arg(long)]
        esp_mountpoint: Option<String>,

        /// Log commands without modifying disks or NVRAM.
        #[arg(long)]
        dry_run: bool,
    },
}

fn emit(event: &HelperEvent) {
    if let Ok(line) = serde_json::to_string(event) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

fn emit_log(level: LogLevel, message: impl Into<String>) {
    emit(&HelperEvent::Log {
        level,
        message: message.into(),
    });
}

fn emit_progress(step: impl Into<String>, fraction: Option<f64>) {
    emit(&HelperEvent::Progress {
        step: step.into(),
        fraction,
    });
}

fn run_scan() -> Result<()> {
    if !is_root() {
        return Err(RecoveryError::NotRoot);
    }

    emit_progress("Detecting firmware mode...", Some(0.1));
    let firmware = detect_firmware();
    emit_log(
        LogLevel::Info,
        format!("Firmware detected: {} ({})", firmware.mode, firmware.arch),
    );
    if let Some(warning) = &firmware.warning {
        emit_log(LogLevel::Warn, warning.clone());
    }

    emit_progress("Scanning disk partitions...", Some(0.35));
    let runner = CommandRunner::new(false);
    let (installations, esp_partitions, boot_partitions) = scan_system(&runner, firmware.mode, |msg| {
        emit_log(LogLevel::Info, msg.to_string());
    })?;

    emit_progress("Scan complete", Some(1.0));
    emit(&HelperEvent::ScanComplete {
        report: ScanReport {
            firmware,
            installations,
            esp_partitions,
            boot_partitions,
        },
    });
    Ok(())
}

fn resolve_esp_for_uefi(
    runner: &CommandRunner,
    parent_disk: &str,
    requested_esp: Option<&str>,
) -> Option<String> {
    if let Some(esp) = requested_esp
        && !esp.trim().is_empty()
    {
        return Some(esp.trim().to_string());
    }

    let partitions = list_partitions(runner).ok()?;
    let esps = find_esp_partitions(&partitions);

    // Prefer a true GPT ESP on the same parent disk.
    if let Some(found) = esps
        .iter()
        .find(|e| e.is_gpt_esp && e.parent_disk.as_deref() == Some(parent_disk))
    {
        return Some(found.device.clone());
    }

    // Fallback to any single true GPT ESP on the system.
    let gpt_esps: Vec<_> = esps.iter().filter(|e| e.is_gpt_esp).collect();
    if gpt_esps.len() == 1 {
        return Some(gpt_esps[0].device.clone());
    }

    None
}

fn run_repair(
    device: &str,
    subvolume: Option<&str>,
    bootloader: Bootloader,
    boot_device: Option<&str>,
    esp_device: Option<&str>,
    esp_mountpoint: Option<&str>,
    dry_run: bool,
) -> Result<()> {
    if !dry_run && !is_root() {
        return Err(RecoveryError::NotRoot);
    }

    let runner = CommandRunner::new(dry_run);
    let firmware = detect_firmware();
    emit_log(
        LogLevel::Info,
        format!("Firmware mode: {} ({})", firmware.mode, firmware.arch),
    );
    if let Some(warning) = &firmware.warning {
        emit_log(LogLevel::Warn, warning.clone());
    }

    if !bootloader.supports_firmware(firmware.mode) {
        return Err(RecoveryError::UnsupportedForFirmware {
            bootloader,
            firmware: firmware.mode,
        });
    }

    emit_progress("Resolving parent disk...", Some(0.1));
    let parent_disk = get_parent_disk(&runner, device)?;
    emit_log(LogLevel::Info, format!("Parent disk for {device}: {parent_disk}"));

    emit_progress("Preparing target root mount...", Some(0.25));
    let existing_mp = if dry_run {
        None
    } else {
        get_mountpoint(&runner, device)
    };

    let mut session = ChrootSession::open(
        device,
        subvolume,
        existing_mp.as_deref(),
        runner.clone(),
        |msg| emit_log(LogLevel::Info, msg),
    )?;

    // Strictly ensure bootloader is installed on the target system before mounting/installing.
    ensure_bootloader_usable(session.root(), device, bootloader, firmware.mode, dry_run)?;

    // Mount order: root -> optional separate /boot -> ESP (UEFI) -> chroot bind-mounts.
    if let Some(boot_dev) = boot_device
        && !boot_dev.trim().is_empty()
    {
        emit_progress("Mounting separate /boot partition...", Some(0.35));
        session.mount_boot(boot_dev.trim(), |msg| emit_log(LogLevel::Info, msg))?;
    }

    let mounted_esp = if firmware.mode == FirmwareMode::Uefi {
        emit_progress("Checking EFI System Partition...", Some(0.5));
        let requested_mp = match esp_mountpoint {
            Some(mp) => Some(normalize_esp_mountpoint(mp)?),
            None => None,
        };

        if let Some(existing) = session.existing_esp_mountpoint()
            && requested_mp.is_none_or(|mp| mp == existing)
            && boot_device.is_none_or(|_| existing != "/boot")
        {
            emit_log(
                LogLevel::Info,
                format!("Using already-mounted ESP at {existing}"),
            );
            Some(existing)
        } else {
            let esp_dev = resolve_esp_for_uefi(&runner, &parent_disk, esp_device)
                .ok_or(RecoveryError::EspNotFound)?;
            let target_mp = match requested_mp {
                Some(mp) => mp,
                None if boot_device.is_some() => "/boot/efi",
                None => "/boot",
            };
            if boot_device.is_some() && target_mp == "/boot" {
                return Err(RecoveryError::InvalidEspMountpoint(
                    "/boot (conflicts with separate /boot partition — choose /boot/efi or /efi)"
                        .to_string(),
                ));
            }
            let mounted = session.mount_esp(&esp_dev, target_mp, |msg| {
                emit_log(LogLevel::Info, msg)
            })?;
            Some(mounted)
        }
    } else {
        None
    };

    emit_progress("Preparing chroot bind mounts...", Some(0.65));
    session.prepare_binds(firmware.mode, |msg| emit_log(LogLevel::Info, msg))?;

    emit_progress(
        format!("Reinstalling {}...", bootloader.display_name()),
        Some(0.75),
    );
    let summary = reinstall_bootloader(
        &session,
        &parent_disk,
        bootloader,
        &firmware,
        mounted_esp.as_deref(),
        |is_stderr, line| {
            emit_log(
                if is_stderr {
                    LogLevel::Stderr
                } else {
                    LogLevel::Stdout
                },
                line,
            );
        },
    )?;

    emit_progress("Cleaning up mounts...", Some(0.95));
    session.cleanup();

    emit_progress("Done", Some(1.0));
    emit(&HelperEvent::RepairComplete {
        bootloader,
        device: device.to_string(),
        message: summary,
    });
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Scan => run_scan(),
        Commands::Repair {
            device,
            subvolume,
            bootloader,
            boot,
            esp,
            esp_mountpoint,
            dry_run,
        } => run_repair(
            &device,
            subvolume.as_deref(),
            bootloader,
            boot.as_deref(),
            esp.as_deref(),
            esp_mountpoint.as_deref(),
            dry_run,
        ),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            emit(&HelperEvent::Error {
                message: err.to_string(),
            });
            ExitCode::FAILURE
        }
    }
}
