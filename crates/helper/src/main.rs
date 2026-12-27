use std::io::{self, Write};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use parch_recovery_core::bootloader::{Bootloader, ensure_bootloader_usable, reinstall_bootloader};
use parch_recovery_core::chroot::{ChrootSession, normalize_esp_mountpoint};
use parch_recovery_core::diagnostics::{rebuild_initramfs, remove_pacman_lock, run_checks};
use parch_recovery_core::disk::{
    find_esp_partitions, get_mountpoint, get_parent_disk, list_partitions, scan_system,
};
use parch_recovery_core::error::{RecoveryError, Result};
use parch_recovery_core::exec::CommandRunner;
use parch_recovery_core::firmware::{FirmwareMode, detect_firmware};
use parch_recovery_core::is_root;
use parch_recovery_core::protocol::{HelperEvent, LogLevel, ScanReport};

#[derive(Debug, Parser)]
#[command(
    name = "parch-recovery-helper",
    version,
    about = "Privileged helper for Parch Recovery"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Detect firmware mode, Arch-based GNU/Linux installations, installed bootloaders, and ESPs.
    Scan,

    /// Check common software/boot causes of kernel panic on a selected installation.
    Diagnose {
        #[arg(long)]
        device: String,

        #[arg(long)]
        fstype: String,

        #[arg(long)]
        subvolume: Option<String>,

        #[arg(long)]
        boot: Option<String>,

        #[arg(long)]
        esp: Option<String>,

        #[arg(long)]
        esp_mountpoint: Option<String>,
    },

    /// Apply safe recovery fixes (remove stale pacman lock, rebuild initramfs).
    Fix {
        #[arg(long)]
        device: String,

        #[arg(long)]
        subvolume: Option<String>,

        #[arg(long)]
        boot: Option<String>,

        #[arg(long)]
        esp: Option<String>,

        #[arg(long)]
        esp_mountpoint: Option<String>,

        #[arg(long)]
        rebuild_initramfs: bool,

        #[arg(long)]
        remove_pacman_lock: bool,

        #[arg(long)]
        dry_run: bool,
    },

    /// Reinstall the selected bootloader on an Arch-based GNU/Linux installation.
    Repair {
        #[arg(long)]
        device: String,

        #[arg(long)]
        subvolume: Option<String>,

        #[arg(long)]
        bootloader: Bootloader,

        #[arg(long)]
        boot: Option<String>,

        #[arg(long)]
        esp: Option<String>,

        #[arg(long)]
        esp_mountpoint: Option<String>,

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
    let (installations, esp_partitions, boot_partitions) =
        scan_system(&runner, firmware.mode, |msg| {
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

    if let Some(found) = esps
        .iter()
        .find(|e| e.is_gpt_esp && e.parent_disk.as_deref() == Some(parent_disk))
    {
        return Some(found.device.clone());
    }

    let gpt_esps: Vec<_> = esps.iter().filter(|e| e.is_gpt_esp).collect();
    if gpt_esps.len() == 1 {
        return Some(gpt_esps[0].device.clone());
    }

    None
}

#[allow(clippy::too_many_arguments)]
fn mount_boot_and_esp(
    session: &mut ChrootSession,
    runner: &CommandRunner,
    parent_disk: &str,
    firmware_mode: FirmwareMode,
    boot_device: Option<&str>,
    esp_device: Option<&str>,
    esp_mountpoint: Option<&str>,
    require_esp: bool,
) -> Result<Option<String>> {
    if let Some(boot_dev) = boot_device
        && !boot_dev.trim().is_empty()
    {
        emit_progress("Mounting separate /boot partition...", Some(0.35));
        session.mount_boot(boot_dev.trim(), |msg| emit_log(LogLevel::Info, msg))?;
    }

    if firmware_mode != FirmwareMode::Uefi {
        return Ok(None);
    }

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
        return Ok(Some(existing));
    }

    let Some(esp_dev) = resolve_esp_for_uefi(runner, parent_disk, esp_device) else {
        if require_esp {
            return Err(RecoveryError::EspNotFound);
        }
        return Ok(None);
    };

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

    let mounted = session.mount_esp(&esp_dev, target_mp, |msg| emit_log(LogLevel::Info, msg))?;
    Ok(Some(mounted))
}

#[allow(clippy::too_many_arguments)]
fn run_diagnose(
    device: &str,
    fstype: &str,
    subvolume: Option<&str>,
    boot_device: Option<&str>,
    esp_device: Option<&str>,
    esp_mountpoint: Option<&str>,
) -> Result<()> {
    if !is_root() {
        return Err(RecoveryError::NotRoot);
    }

    let runner = CommandRunner::new(false);
    let firmware = detect_firmware();
    let parent_disk = get_parent_disk(&runner, device)?;
    let existing_mp = get_mountpoint(&runner, device);

    let mut session = ChrootSession::open(
        device,
        subvolume,
        existing_mp.as_deref(),
        runner.clone(),
        |msg| emit_log(LogLevel::Info, msg),
    )?;

    let _ = mount_boot_and_esp(
        &mut session,
        &runner,
        &parent_disk,
        firmware.mode,
        boot_device,
        esp_device,
        esp_mountpoint,
        false,
    )?;

    emit_progress("Running boot health checks...", Some(0.8));
    let checks = run_checks(session.root(), fstype, subvolume);
    session.cleanup();

    emit_progress("Checks complete", Some(1.0));
    emit(&HelperEvent::DiagnosticsComplete { checks });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_fix(
    device: &str,
    subvolume: Option<&str>,
    boot_device: Option<&str>,
    esp_device: Option<&str>,
    esp_mountpoint: Option<&str>,
    do_rebuild_initramfs: bool,
    do_remove_pacman_lock: bool,
    dry_run: bool,
) -> Result<()> {
    if !dry_run && !is_root() {
        return Err(RecoveryError::NotRoot);
    }

    let runner = CommandRunner::new(dry_run);
    let firmware = detect_firmware();
    let parent_disk = get_parent_disk(&runner, device)?;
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

    let _ = mount_boot_and_esp(
        &mut session,
        &runner,
        &parent_disk,
        firmware.mode,
        boot_device,
        esp_device,
        esp_mountpoint,
        false,
    )?;

    emit_progress("Preparing chroot bind mounts...", Some(0.55));
    session.prepare_binds(firmware.mode, |msg| emit_log(LogLevel::Info, msg))?;

    let mut actions_done = Vec::new();

    if do_remove_pacman_lock {
        emit_progress("Removing stale pacman lock...", Some(0.65));
        remove_pacman_lock(session.root(), dry_run, |is_err, line| {
            emit_log(if is_err { LogLevel::Stderr } else { LogLevel::Stdout }, line);
        })?;
        actions_done.push("removed stale pacman lock");
    }

    if do_rebuild_initramfs {
        emit_progress("Rebuilding initramfs (mkinitcpio -P)...", Some(0.8));
        rebuild_initramfs(&session, |is_err, line| {
            emit_log(if is_err { LogLevel::Stderr } else { LogLevel::Stdout }, line);
        })?;
        actions_done.push("rebuilt initramfs");
    }

    emit_progress("Cleaning up mounts...", Some(0.95));
    session.cleanup();

    let message = if actions_done.is_empty() {
        "No fixes were selected.".to_string()
    } else {
        format!("Recovery complete: {}.", actions_done.join(", "))
    };
    emit_progress("Done", Some(1.0));
    emit(&HelperEvent::FixComplete {
        device: device.to_string(),
        message,
    });
    Ok(())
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

    ensure_bootloader_usable(session.root(), device, bootloader, firmware.mode, dry_run)?;

    let mounted_esp = mount_boot_and_esp(
        &mut session,
        &runner,
        &parent_disk,
        firmware.mode,
        boot_device,
        esp_device,
        esp_mountpoint,
        true,
    )?;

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
        Commands::Diagnose {
            device,
            fstype,
            subvolume,
            boot,
            esp,
            esp_mountpoint,
        } => run_diagnose(
            &device,
            &fstype,
            subvolume.as_deref(),
            boot.as_deref(),
            esp.as_deref(),
            esp_mountpoint.as_deref(),
        ),
        Commands::Fix {
            device,
            subvolume,
            boot,
            esp,
            esp_mountpoint,
            rebuild_initramfs,
            remove_pacman_lock,
            dry_run,
        } => run_fix(
            &device,
            subvolume.as_deref(),
            boot.as_deref(),
            esp.as_deref(),
            esp_mountpoint.as_deref(),
            rebuild_initramfs,
            remove_pacman_lock,
            dry_run,
        ),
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
