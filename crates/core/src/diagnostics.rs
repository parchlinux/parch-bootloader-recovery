use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::chroot::ChrootSession;
use crate::error::Result;

const MIN_INITRAMFS_BYTES: u64 = 1024 * 1024; // 1 MiB sanity threshold

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixAction {
    RebuildInitramfs,
    RemovePacmanLock,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticCheck {
    pub id: String,
    pub title: String,
    pub status: CheckStatus,
    pub detail: String,
    pub fix: Option<FixAction>,
}

/// Resolve an absolute symlink inside a mounted target root without escaping onto the host.
fn exists_in_root(root: &Path, rel: &str) -> bool {
    let path = root.join(rel.trim_start_matches('/'));
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => match fs::read_link(&path) {
            Ok(target) if target.is_absolute() => {
                root.join(target.to_string_lossy().trim_start_matches('/')).exists()
            }
            Ok(target) => path
                .parent()
                .map(|p| p.join(target).exists())
                .unwrap_or(false),
            Err(_) => false,
        },
        Ok(_) => true,
        Err(_) => false,
    }
}

/// Run common software/boot health checks for causes of kernel panic on an Arch-based root.
pub fn run_checks(root: &Path, fstype: &str, subvolume: Option<&str>) -> Vec<DiagnosticCheck> {
    let mut checks = Vec::new();

    checks.push(check_init_binary(root));
    checks.push(check_pacman_lock(root));
    checks.extend(check_kernels_and_initramfs(root));
    checks.push(check_mkinitcpio_hooks(root));
    checks.push(check_fstab(root));

    if fstype == "btrfs"
        && let Some(sv) = subvolume
    {
        checks.push(check_btrfs_subvol_in_grub(root, sv));
    }

    checks
}

fn check_init_binary(root: &Path) -> DiagnosticCheck {
    let ok = exists_in_root(root, "sbin/init")
        || exists_in_root(root, "usr/bin/init")
        || exists_in_root(root, "usr/lib/systemd/systemd");

    if ok {
        DiagnosticCheck {
            id: "init_binary".into(),
            title: "Init binary (systemd)".into(),
            status: CheckStatus::Ok,
            detail: "System init binary is present.".into(),
            fix: None,
        }
    } else {
        DiagnosticCheck {
            id: "init_binary".into(),
            title: "Init binary (systemd)".into(),
            status: CheckStatus::Error,
            detail: "Missing /sbin/init or systemd — can cause 'No working init found' kernel panic."
                .into(),
            fix: None,
        }
    }
}

fn check_pacman_lock(root: &Path) -> DiagnosticCheck {
    let lock = root.join("var/lib/pacman/db.lck");
    if lock.exists() {
        DiagnosticCheck {
            id: "pacman_lock".into(),
            title: "Pacman transaction lock".into(),
            status: CheckStatus::Warn,
            detail: "Found /var/lib/pacman/db.lck — likely from an interrupted update.".into(),
            fix: Some(FixAction::RemovePacmanLock),
        }
    } else {
        DiagnosticCheck {
            id: "pacman_lock".into(),
            title: "Pacman transaction lock".into(),
            status: CheckStatus::Ok,
            detail: "No stale pacman lock file detected.".into(),
            fix: None,
        }
    }
}

fn check_kernels_and_initramfs(root: &Path) -> Vec<DiagnosticCheck> {
    let modules_dir = root.join("usr/lib/modules");
    let has_mkinitcpio = root.join("usr/bin/mkinitcpio").is_file();
    let mut pkgbases = Vec::new();

    if let Ok(entries) = fs::read_dir(&modules_dir) {
        for entry in entries.flatten() {
            let pkgbase_file = entry.path().join("pkgbase");
            if let Ok(name) = fs::read_to_string(pkgbase_file) {
                let name = name.trim().to_string();
                if !name.is_empty() && !pkgbases.contains(&name) {
                    pkgbases.push(name);
                }
            }
        }
    }

    if pkgbases.is_empty() {
        return vec![DiagnosticCheck {
            id: "kernels".into(),
            title: "Kernel & modules".into(),
            status: CheckStatus::Error,
            detail: "No installed kernel modules found in /usr/lib/modules.".into(),
            fix: None,
        }];
    }

    let mut missing_vmlinuz = Vec::new();
    let mut bad_initramfs = Vec::new();

    for pkgbase in &pkgbases {
        let vmlinuz = root.join(format!("boot/vmlinuz-{pkgbase}"));
        if !vmlinuz.is_file() {
            missing_vmlinuz.push(pkgbase.clone());
        }

        let initramfs = root.join(format!("boot/initramfs-{pkgbase}.img"));
        let initramfs_ok = fs::metadata(&initramfs)
            .map(|m| m.is_file() && m.len() >= MIN_INITRAMFS_BYTES)
            .unwrap_or(false);
        if !initramfs_ok {
            bad_initramfs.push(pkgbase.clone());
        }
    }

    let kernel_check = if missing_vmlinuz.is_empty() {
        DiagnosticCheck {
            id: "kernel_modules".into(),
            title: "Kernel & modules".into(),
            status: CheckStatus::Ok,
            detail: format!("Found matching kernel image(s): {}", pkgbases.join(", ")),
            fix: None,
        }
    } else {
        DiagnosticCheck {
            id: "kernel_modules".into(),
            title: "Kernel & modules".into(),
            status: CheckStatus::Error,
            detail: format!(
                "Missing /boot/vmlinuz-* for: {} — reinstall the kernel package from chroot.",
                missing_vmlinuz.join(", ")
            ),
            fix: None,
        }
    };

    let initramfs_check = if bad_initramfs.is_empty() {
        DiagnosticCheck {
            id: "initramfs".into(),
            title: "Initramfs image".into(),
            status: CheckStatus::Ok,
            detail: "All kernel initramfs images exist and look healthy.".into(),
            fix: None,
        }
    } else {
        DiagnosticCheck {
            id: "initramfs".into(),
            title: "Initramfs image".into(),
            status: CheckStatus::Error,
            detail: format!(
                "Missing or invalid initramfs for: {} — can cause 'VFS: Unable to mount root fs'.",
                bad_initramfs.join(", ")
            ),
            fix: has_mkinitcpio.then_some(FixAction::RebuildInitramfs),
        }
    };

    vec![kernel_check, initramfs_check]
}

pub fn hooks_contain_required(conf: &str) -> bool {
    for raw in conf.lines() {
        let line = raw.trim();
        if line.starts_with('#') || !line.starts_with("HOOKS=") {
            continue;
        }
        let tokens: Vec<&str> = line
            .trim_start_matches("HOOKS=")
            .trim_matches(|c: char| matches!(c, '(' | ')' | '"' | '\''))
            .split_whitespace()
            .collect();
        let has_fs = tokens.contains(&"filesystems");
        let has_storage = tokens.contains(&"block") || tokens.contains(&"udev");
        return has_fs && has_storage;
    }
    false
}

fn check_mkinitcpio_hooks(root: &Path) -> DiagnosticCheck {
    let conf_path = root.join("etc/mkinitcpio.conf");
    let Ok(content) = fs::read_to_string(&conf_path) else {
        return DiagnosticCheck {
            id: "mkinitcpio_hooks".into(),
            title: "mkinitcpio hooks".into(),
            status: CheckStatus::Warn,
            detail: "/etc/mkinitcpio.conf was not found (skipping hook check).".into(),
            fix: None,
        };
    };

    if hooks_contain_required(&content) {
        DiagnosticCheck {
            id: "mkinitcpio_hooks".into(),
            title: "mkinitcpio hooks".into(),
            status: CheckStatus::Ok,
            detail: "Required storage and filesystem hooks are configured.".into(),
            fix: None,
        }
    } else {
        DiagnosticCheck {
            id: "mkinitcpio_hooks".into(),
            title: "mkinitcpio hooks".into(),
            status: CheckStatus::Warn,
            detail: "HOOKS in /etc/mkinitcpio.conf may be missing 'filesystems' or 'block'/'udev'."
                .into(),
            fix: None,
        }
    }
}

fn check_fstab(root: &Path) -> DiagnosticCheck {
    let fstab = root.join("etc/fstab");
    let ok = fs::read_to_string(&fstab)
        .map(|s| s.lines().any(|l| !l.trim().is_empty() && !l.trim().starts_with('#')))
        .unwrap_or(false);

    if ok {
        DiagnosticCheck {
            id: "fstab".into(),
            title: "Filesystem table (/etc/fstab)".into(),
            status: CheckStatus::Ok,
            detail: "/etc/fstab is present and non-empty.".into(),
            fix: None,
        }
    } else {
        DiagnosticCheck {
            id: "fstab".into(),
            title: "Filesystem table (/etc/fstab)".into(),
            status: CheckStatus::Warn,
            detail: "/etc/fstab is missing or has no active entries.".into(),
            fix: None,
        }
    }
}

fn check_btrfs_subvol_in_grub(root: &Path, subvol: &str) -> DiagnosticCheck {
    let grub_cfg = root.join("boot/grub/grub.cfg");
    let Ok(content) = fs::read_to_string(&grub_cfg) else {
        return DiagnosticCheck {
            id: "btrfs_subvol".into(),
            title: "btrfs subvolume in grub.cfg".into(),
            status: CheckStatus::Warn,
            detail: "/boot/grub/grub.cfg not found; reinstall GRUB to regenerate it.".into(),
            fix: None,
        };
    };

    let needle = format!("subvol={subvol}");
    if content.contains(&needle) {
        DiagnosticCheck {
            id: "btrfs_subvol".into(),
            title: "btrfs subvolume in grub.cfg".into(),
            status: CheckStatus::Ok,
            detail: format!("grub.cfg references `{needle}`."),
            fix: None,
        }
    } else {
        DiagnosticCheck {
            id: "btrfs_subvol".into(),
            title: "btrfs subvolume in grub.cfg".into(),
            status: CheckStatus::Warn,
            detail: format!(
                "grub.cfg does not reference `{needle}` — reinstall GRUB to regenerate it."
            ),
            fix: None,
        }
    }
}

/// Remove a stale `/var/lib/pacman/db.lck` file inside the target root.
pub fn remove_pacman_lock<F>(root: &Path, dry_run: bool, mut on_line: F) -> Result<()>
where
    F: FnMut(bool, String),
{
    let lock = root.join("var/lib/pacman/db.lck");
    if !lock.exists() {
        on_line(false, "No stale /var/lib/pacman/db.lck found.".into());
        return Ok(());
    }

    if dry_run {
        on_line(false, format!("[dry-run] rm {}", lock.display()));
        return Ok(());
    }

    fs::remove_file(&lock).map_err(|source| crate::error::RecoveryError::Io {
        path: lock.display().to_string(),
        source,
    })?;
    on_line(false, "Removed stale /var/lib/pacman/db.lck.".into());
    Ok(())
}

/// Rebuild all initramfs images inside the prepared chroot via `mkinitcpio -P`.
pub fn rebuild_initramfs<F>(session: &ChrootSession, mut on_line: F) -> Result<()>
where
    F: FnMut(bool, String),
{
    on_line(false, "Rebuilding initramfs images (mkinitcpio -P)...".into());
    session.run_streaming(&["mkinitcpio", "-P"], &mut on_line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn validates_mkinitcpio_hooks() {
        let good = "HOOKS=(base udev autodetect modconf block filesystems fsck)\n";
        assert!(hooks_contain_required(good));

        let bad_no_fs = "HOOKS=(base udev block)\n";
        assert!(!hooks_contain_required(bad_no_fs));

        let commented = "#HOOKS=(base udev block filesystems)\n";
        assert!(!hooks_contain_required(commented));
    }

    #[test]
    fn detects_missing_init_and_stale_pacman_lock() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pbr-diag-{nanos}"));
        fs::create_dir_all(dir.join("var/lib/pacman")).unwrap();
        fs::write(dir.join("var/lib/pacman/db.lck"), "").unwrap();

        let checks = run_checks(&dir, "ext4", None);
        let init = checks.iter().find(|c| c.id == "init_binary").unwrap();
        let lock = checks.iter().find(|c| c.id == "pacman_lock").unwrap();

        assert_eq!(init.status, CheckStatus::Error);
        assert_eq!(lock.status, CheckStatus::Warn);
        assert_eq!(lock.fix, Some(FixAction::RemovePacmanLock));

        let _ = fs::remove_dir_all(&dir);
    }
}
