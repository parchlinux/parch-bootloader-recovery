use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use parch_recovery_core::bootloader::Bootloader;
use parch_recovery_core::config::{HELPER_BIN_NAME, HELPER_SYSTEM_PATH};
use parch_recovery_core::protocol::{HelperEvent, LogLevel};

#[derive(Debug, Clone)]
pub struct RepairRequest {
    pub device: String,
    pub subvolume: Option<String>,
    pub bootloader: Bootloader,
    pub boot_device: Option<String>,
    pub esp_device: Option<String>,
    pub esp_mountpoint: Option<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub struct DiagnoseRequest {
    pub device: String,
    pub fstype: String,
    pub subvolume: Option<String>,
    pub boot_device: Option<String>,
    pub esp_device: Option<String>,
    pub esp_mountpoint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FixRequest {
    pub device: String,
    pub subvolume: Option<String>,
    pub boot_device: Option<String>,
    pub esp_device: Option<String>,
    pub esp_mountpoint: Option<String>,
    pub rebuild_initramfs: bool,
    pub remove_pacman_lock: bool,
    pub dry_run: bool,
}

pub enum BackendMessage {
    Event(HelperEvent),
    Finished,
}

pub fn locate_helper() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(HELPER_BIN_NAME);
        if sibling.is_file() {
            return sibling;
        }
    }

    let system_path = PathBuf::from(HELPER_SYSTEM_PATH);
    if system_path.is_file() {
        return system_path;
    }

    PathBuf::from(HELPER_BIN_NAME)
}

fn spawn_helper(helper_args: Vec<String>, needs_root: bool) -> Receiver<BackendMessage> {
    let (tx, rx) = mpsc::channel();
    let helper_path = locate_helper();
    let already_root = parch_recovery_core::is_root();

    thread::spawn(move || {
        let mut cmd = if needs_root && !already_root {
            let mut c = Command::new("pkexec");
            c.arg(&helper_path);
            c
        } else {
            Command::new(&helper_path)
        };

        cmd.args(&helper_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                let _ = tx.send(BackendMessage::Event(HelperEvent::Error {
                    message: format!(
                        "Failed to start helper `{}`: {err}",
                        helper_path.display()
                    ),
                }));
                let _ = tx.send(BackendMessage::Finished);
                return;
            }
        };

        let tx_err = tx.clone();
        let stderr_thread = child.stderr.take().map(|stderr| {
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let _ = tx_err.send(BackendMessage::Event(HelperEvent::Log {
                        level: LogLevel::Stderr,
                        message: line,
                    }));
                }
            })
        });

        let mut saw_terminal_event = false;
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                match serde_json::from_str::<HelperEvent>(&line) {
                    Ok(ev) => {
                        if matches!(
                            ev,
                            HelperEvent::ScanComplete { .. }
                                | HelperEvent::DiagnosticsComplete { .. }
                                | HelperEvent::RepairComplete { .. }
                                | HelperEvent::FixComplete { .. }
                                | HelperEvent::Error { .. }
                        ) {
                            saw_terminal_event = true;
                        }
                        if tx.send(BackendMessage::Event(ev)).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(BackendMessage::Event(HelperEvent::Log {
                            level: LogLevel::Stdout,
                            message: line,
                        }));
                    }
                }
            }
        }

        if let Some(handle) = stderr_thread {
            let _ = handle.join();
        }

        match child.wait() {
            Ok(status) => {
                if !saw_terminal_event && !status.success() {
                    let message = match status.code() {
                        Some(126) => "Authentication was cancelled.".to_string(),
                        Some(127) => {
                            "Authentication failed or pkexec could not execute the helper."
                                .to_string()
                        }
                        code => format!("Helper exited unexpectedly (code {code:?})."),
                    };
                    let _ = tx.send(BackendMessage::Event(HelperEvent::Error { message }));
                }
            }
            Err(err) => {
                if !saw_terminal_event {
                    let _ = tx.send(BackendMessage::Event(HelperEvent::Error {
                        message: format!("Failed waiting for helper: {err}"),
                    }));
                }
            }
        }

        let _ = tx.send(BackendMessage::Finished);
    });

    rx
}

pub fn run_scan() -> Receiver<BackendMessage> {
    spawn_helper(vec!["scan".to_string()], true)
}

fn push_mount_args(
    args: &mut Vec<String>,
    subvolume: Option<&str>,
    boot_device: Option<&str>,
    esp_device: Option<&str>,
    esp_mountpoint: Option<&str>,
) {
    if let Some(subvol) = subvolume {
        args.push("--subvolume".to_string());
        args.push(subvol.to_string());
    }
    if let Some(boot) = boot_device {
        args.push("--boot".to_string());
        args.push(boot.to_string());
    }
    if let Some(esp) = esp_device {
        args.push("--esp".to_string());
        args.push(esp.to_string());
    }
    if let Some(esp_mp) = esp_mountpoint {
        args.push("--esp-mountpoint".to_string());
        args.push(esp_mp.to_string());
    }
}

pub fn run_diagnose(req: &DiagnoseRequest) -> Receiver<BackendMessage> {
    let mut args = vec![
        "diagnose".to_string(),
        "--device".to_string(),
        req.device.clone(),
        "--fstype".to_string(),
        req.fstype.clone(),
    ];
    push_mount_args(
        &mut args,
        req.subvolume.as_deref(),
        req.boot_device.as_deref(),
        req.esp_device.as_deref(),
        req.esp_mountpoint.as_deref(),
    );
    spawn_helper(args, true)
}

pub fn run_fix(req: &FixRequest) -> Receiver<BackendMessage> {
    let mut args = vec![
        "fix".to_string(),
        "--device".to_string(),
        req.device.clone(),
    ];
    push_mount_args(
        &mut args,
        req.subvolume.as_deref(),
        req.boot_device.as_deref(),
        req.esp_device.as_deref(),
        req.esp_mountpoint.as_deref(),
    );
    if req.rebuild_initramfs {
        args.push("--rebuild-initramfs".to_string());
    }
    if req.remove_pacman_lock {
        args.push("--remove-pacman-lock".to_string());
    }
    if req.dry_run {
        args.push("--dry-run".to_string());
    }
    spawn_helper(args, !req.dry_run)
}

pub fn run_repair(req: &RepairRequest) -> Receiver<BackendMessage> {
    let mut args = vec![
        "repair".to_string(),
        "--device".to_string(),
        req.device.clone(),
        "--bootloader".to_string(),
        req.bootloader.as_cli_str().to_string(),
    ];
    push_mount_args(
        &mut args,
        req.subvolume.as_deref(),
        req.boot_device.as_deref(),
        req.esp_device.as_deref(),
        req.esp_mountpoint.as_deref(),
    );
    if req.dry_run {
        args.push("--dry-run".to_string());
    }
    spawn_helper(args, !req.dry_run)
}
