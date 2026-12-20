use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{BIND_SOURCES, EFI_VARS_PATH, ESP_MOUNTPOINTS, MOUNT_ROOT, WORKDIR_PREFIX};
use crate::error::{RecoveryError, Result};
use crate::exec::CommandRunner;
use crate::firmware::FirmwareMode;

enum ResolvBackup {
    Symlink(PathBuf),
    File(Vec<u8>),
    Absent,
}

/// Manages the lifecycle of a target Parch root mount, bind-mounts, ESP mount,
/// and `/etc/resolv.conf` backup, guaranteeing cleanup in reverse order on drop.
pub struct ChrootSession {
    root: PathBuf,
    owned_root: bool,
    created_root_dir: bool,
    mounted_targets: Vec<PathBuf>,
    resolv_backup: Option<ResolvBackup>,
    runner: CommandRunner,
    cleaned_up: bool,
}

impl ChrootSession {
    /// Reuse an existing mountpoint or mount `device` (with optional btrfs `subvolume`).
    pub fn open<F>(
        device: &str,
        subvolume: Option<&str>,
        existing_mountpoint: Option<&str>,
        runner: CommandRunner,
        mut log: F,
    ) -> Result<Self>
    where
        F: FnMut(&str),
    {
        if let Some(mp) = existing_mountpoint {
            log(&format!("Using already-mounted root {device} at {mp}"));
            return Ok(Self {
                root: PathBuf::from(mp),
                owned_root: false,
                created_root_dir: false,
                mounted_targets: Vec::new(),
                resolv_backup: None,
                runner,
                cleaned_up: false,
            });
        }

        let safe_name = device.replace('/', "_");
        let root = PathBuf::from(MOUNT_ROOT).join(format!("{WORKDIR_PREFIX}{safe_name}"));
        let existed = root.exists();

        if !runner.dry_run {
            fs::create_dir_all(&root).map_err(|source| RecoveryError::Io {
                path: root.display().to_string(),
                source,
            })?;
        }

        let root_str = root.to_string_lossy().into_owned();
        if let Some(subvol) = subvolume {
            let opts = format!("subvol={subvol}");
            log(&format!(
                "Mounting {device} (subvol={subvol}) at {root_str}"
            ));
            if !runner.dry_run {
                runner.run_checked("mount", &["-o", &opts, device, &root_str])?;
            }
        } else {
            log(&format!("Mounting {device} at {root_str}"));
            if !runner.dry_run {
                runner.run_checked("mount", &[device, &root_str])?;
            }
        }

        Ok(Self {
            root,
            owned_root: true,
            created_root_dir: !existed,
            mounted_targets: Vec::new(),
            resolv_backup: None,
            runner,
            cleaned_up: false,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Bind-mount `/dev`, `/dev/pts`, `/proc`, `/sys`, `/run`, and (in UEFI mode)
    /// `/sys/firmware/efi/efivars`, then copy `/etc/resolv.conf`.
    pub fn prepare_binds<F>(&mut self, firmware: FirmwareMode, mut log: F) -> Result<()>
    where
        F: FnMut(&str),
    {
        for source in BIND_SOURCES {
            self.bind_mount(source, &mut log)?;
        }

        if firmware == FirmwareMode::Uefi
            && Path::new(EFI_VARS_PATH).is_dir()
            && let Err(err) = self.bind_mount(EFI_VARS_PATH, &mut log)
        {
            log(&format!(
                "Warning: could not bind-mount {EFI_VARS_PATH}: {err}"
            ));
        }

        self.backup_and_copy_resolv_conf(&mut log);
        Ok(())
    }

    fn bind_mount<F>(&mut self, source: &str, log: &mut F) -> Result<()>
    where
        F: FnMut(&str),
    {
        let rel = source.trim_start_matches('/');
        let target = self.root.join(rel);
        let target_str = target.to_string_lossy().into_owned();

        if self.runner.dry_run {
            log(&format!("[dry-run] mount --bind {source} {target_str}"));
            return Ok(());
        }

        if is_mountpoint(&self.runner, &target) {
            return Ok(());
        }

        fs::create_dir_all(&target).map_err(|source_err| RecoveryError::Io {
            path: target_str.clone(),
            source: source_err,
        })?;

        log(&format!("Bind-mounting {source} -> {target_str}"));
        self.runner
            .run_checked("mount", &["--bind", source, &target_str])?;
        self.mounted_targets.push(target);
        Ok(())
    }

    /// Return the in-chroot path of an already-mounted ESP (e.g. `/boot`, `/efi`, `/boot/efi`).
    pub fn existing_esp_mountpoint(&self) -> Option<String> {
        for mp in ESP_MOUNTPOINTS {
            let target = self.root.join(mp.trim_start_matches('/'));
            if is_mountpoint(&self.runner, &target) {
                return Some((*mp).to_string());
            }
        }
        None
    }

    /// Mount an EFI System Partition at `mountpoint` (must be `/boot`, `/efi`, or `/boot/efi`).
    pub fn mount_esp<F>(&mut self, esp_device: &str, mountpoint: &str, mut log: F) -> Result<String>
    where
        F: FnMut(&str),
    {
        let normalized = normalize_esp_mountpoint(mountpoint)?;
        let target = self.root.join(normalized.trim_start_matches('/'));
        let target_str = target.to_string_lossy().into_owned();

        if self.runner.dry_run {
            log(&format!("[dry-run] mount {esp_device} {target_str}"));
            return Ok(normalized.to_string());
        }

        if is_mountpoint(&self.runner, &target) {
            log(&format!("ESP mountpoint {normalized} is already mounted."));
            return Ok(normalized.to_string());
        }

        fs::create_dir_all(&target).map_err(|source| RecoveryError::Io {
            path: target_str.clone(),
            source,
        })?;

        log(&format!("Mounting EFI partition {esp_device} at {target_str}"));
        self.runner
            .run_checked("mount", &[esp_device, &target_str])?;
        self.mounted_targets.push(target);
        Ok(normalized.to_string())
    }

    /// Run a command inside the chroot, streaming stdout/stderr lines.
    pub fn run_streaming<F>(&self, command: &[&str], on_line: F) -> Result<()>
    where
        F: FnMut(bool, String),
    {
        let root_str = self.root.to_string_lossy().into_owned();
        let mut args = Vec::with_capacity(command.len() + 1);
        args.push(root_str.as_str());
        args.extend_from_slice(command);
        self.runner.run_streaming("chroot", &args, on_line)
    }

    fn backup_and_copy_resolv_conf<F>(&mut self, log: &mut F)
    where
        F: FnMut(&str),
    {
        if self.runner.dry_run {
            return;
        }

        let host_resolv = Path::new("/etc/resolv.conf");
        let Ok(content) = fs::read(host_resolv) else {
            return;
        };

        let target = self.root.join("etc/resolv.conf");
        let backup = match fs::symlink_metadata(&target) {
            Ok(meta) if meta.file_type().is_symlink() => {
                match fs::read_link(&target) {
                    Ok(link_target) => ResolvBackup::Symlink(link_target),
                    Err(_) => return,
                }
            }
            Ok(_) => match fs::read(&target) {
                Ok(bytes) => ResolvBackup::File(bytes),
                Err(_) => return,
            },
            Err(_) => ResolvBackup::Absent,
        };

        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }

        if matches!(backup, ResolvBackup::Symlink(_)) {
            let _ = fs::remove_file(&target);
        }

        if fs::write(&target, content).is_ok() {
            self.resolv_backup = Some(backup);
        } else {
            log("Warning: could not copy /etc/resolv.conf into chroot.");
        }
    }

    fn restore_resolv_conf(&mut self) {
        let Some(backup) = self.resolv_backup.take() else {
            return;
        };
        let target = self.root.join("etc/resolv.conf");
        match backup {
            ResolvBackup::Symlink(link_target) => {
                let _ = fs::remove_file(&target);
                let _ = std::os::unix::fs::symlink(link_target, &target);
            }
            ResolvBackup::File(bytes) => {
                let _ = fs::write(&target, bytes);
            }
            ResolvBackup::Absent => {
                let _ = fs::remove_file(&target);
            }
        }
    }

    /// Unmount everything mounted by this session in reverse order.
    pub fn cleanup(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;

        if self.runner.dry_run {
            self.mounted_targets.clear();
            return;
        }

        self.restore_resolv_conf();

        for target in self.mounted_targets.drain(..).rev() {
            unmount_with_fallback(&self.runner, &target);
        }

        if self.owned_root {
            unmount_with_fallback(&self.runner, &self.root);
            if self.created_root_dir {
                let _ = fs::remove_dir(&self.root);
            }
        }
    }
}

impl Drop for ChrootSession {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub fn is_mountpoint(runner: &CommandRunner, path: &Path) -> bool {
    let path_str = path.to_string_lossy();
    runner
        .run_capture("findmnt", &["-M", path_str.as_ref()])
        .map(|out| out.success)
        .unwrap_or(false)
}

fn unmount_with_fallback(runner: &CommandRunner, path: &Path) {
    let path_str = path.to_string_lossy();
    let res = runner.run_capture("umount", &[path_str.as_ref()]);
    if res.map(|o| !o.success).unwrap_or(true) {
        let _ = runner.run_capture("umount", &["-l", path_str.as_ref()]);
    }
}

pub fn normalize_esp_mountpoint(mp: &str) -> Result<&'static str> {
    let trimmed = mp.trim();
    let with_slash = if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    };
    let clean = with_slash.trim_end_matches('/');
    ESP_MOUNTPOINTS
        .iter()
        .copied()
        .find(|allowed| *allowed == clean)
        .ok_or_else(|| RecoveryError::InvalidEspMountpoint(mp.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_valid_esp_mountpoints() {
        assert_eq!(normalize_esp_mountpoint("/boot").unwrap(), "/boot");
        assert_eq!(normalize_esp_mountpoint("efi").unwrap(), "/efi");
        assert_eq!(normalize_esp_mountpoint("/boot/efi/").unwrap(), "/boot/efi");
    }

    #[test]
    fn rejects_invalid_esp_mountpoint() {
        assert!(normalize_esp_mountpoint("/mnt/random").is_err());
        assert!(normalize_esp_mountpoint("/").is_err());
    }
}
