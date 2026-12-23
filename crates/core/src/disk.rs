use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::bootloader::{BootloaderInfo, detect_bootloaders_in_root};
use crate::config::{BTRFS_SUBVOLUMES, ESP_PARTTYPE_GUID, SUPPORTED_FILESYSTEMS};
use crate::error::{RecoveryError, Result};
use crate::exec::CommandRunner;
use crate::firmware::FirmwareMode;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockPartition {
    pub path: String,
    pub fstype: String,
    pub parttype: Option<String>,
    pub pkname: Option<String>,
    pub mountpoints: Vec<String>,
    pub label: Option<String>,
    pub size: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartitionInfo {
    pub device: String,
    pub parent_disk: Option<String>,
    pub fstype: String,
    pub label: Option<String>,
    pub size: Option<String>,
    pub is_gpt_esp: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParchInstallation {
    pub device: String,
    pub parent_disk: Option<String>,
    pub fstype: String,
    pub subvolume: Option<String>,
    pub current_mountpoint: Option<String>,
    pub os_name: String,
    pub size: Option<String>,
    pub bootloaders: Vec<BootloaderInfo>,
}

#[derive(Debug, Deserialize)]
struct LsblkOutput {
    blockdevices: Vec<LsblkNode>,
}

#[derive(Debug, Deserialize)]
struct LsblkNode {
    path: Option<String>,
    fstype: Option<String>,
    #[serde(rename = "type")]
    dev_type: Option<String>,
    parttype: Option<String>,
    pkname: Option<String>,
    mountpoints: Option<Vec<Option<String>>>,
    mountpoint: Option<String>,
    label: Option<String>,
    size: Option<String>,
    #[serde(default)]
    children: Vec<LsblkNode>,
}

/// RAII guard for temporary read-only probe mounts during scanning.
struct TempMountGuard {
    path: PathBuf,
    mounted: bool,
}

impl TempMountGuard {
    fn new(prefix: &str) -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).map_err(|source| RecoveryError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Ok(Self {
            path,
            mounted: false,
        })
    }

    fn mount_ro(&mut self, runner: &CommandRunner, device: &str, extra_opts: Option<&str>) -> bool {
        let opts = match extra_opts {
            Some(extra) => format!("ro,{extra}"),
            None => "ro".to_string(),
        };
        let path_str = self.path.to_string_lossy();
        let ok = runner
            .run_capture("mount", &["-o", &opts, device, path_str.as_ref()])
            .map(|out| out.success)
            .unwrap_or(false);
        self.mounted = ok;
        ok
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempMountGuard {
    fn drop(&mut self) {
        if self.mounted {
            let runner = CommandRunner::default();
            let path_str = self.path.to_string_lossy();
            let _ = runner.run_capture("umount", &[path_str.as_ref()]);
            self.mounted = false;
        }
        let _ = fs::remove_dir(&self.path);
    }
}

pub fn list_partitions(runner: &CommandRunner) -> Result<Vec<BlockPartition>> {
    let out = runner.run_checked(
        "lsblk",
        &[
            "-J",
            "-o",
            "PATH,FSTYPE,TYPE,PARTTYPE,PKNAME,MOUNTPOINTS,LABEL,SIZE",
        ],
    )?;
    parse_lsblk_json(&out.stdout)
}

pub fn parse_lsblk_json(json_str: &str) -> Result<Vec<BlockPartition>> {
    let parsed: LsblkOutput =
        serde_json::from_str(json_str).map_err(|source| RecoveryError::JsonParse {
            command: "lsblk -J".to_string(),
            source,
        })?;
    let mut partitions = Vec::new();
    for node in &parsed.blockdevices {
        collect_partitions(node, &mut partitions);
    }
    Ok(partitions)
}

fn collect_partitions(node: &LsblkNode, out: &mut Vec<BlockPartition>) {
    if node.dev_type.as_deref() == Some("part")
        && let Some(path) = &node.path
    {
        let mut mountpoints: Vec<String> = node
            .mountpoints
            .as_ref()
            .map(|list| {
                list.iter()
                    .filter_map(|mp| mp.clone())
                    .filter(|mp| !mp.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        if mountpoints.is_empty()
            && let Some(mp) = &node.mountpoint
            && !mp.is_empty()
        {
            mountpoints.push(mp.clone());
        }

        // Prefer "/" first so mounted btrfs root subvolumes are checked before /var/log, /home, etc.
        mountpoints.sort_by_key(|mp| (mp != "/", mp.clone()));

        out.push(BlockPartition {
            path: path.clone(),
            fstype: node.fstype.clone().unwrap_or_default().to_lowercase(),
            parttype: node.parttype.clone().map(|s| s.to_lowercase()),
            pkname: node.pkname.clone(),
            mountpoints,
            label: node.label.clone(),
            size: node.size.clone(),
        });
    }

    for child in &node.children {
        collect_partitions(child, out);
    }
}

pub fn find_esp_partitions(partitions: &[BlockPartition]) -> Vec<PartitionInfo> {
    let mut esps: Vec<PartitionInfo> = partitions
        .iter()
        .filter(|p| p.fstype == "vfat")
        .map(|p| PartitionInfo {
            device: p.path.clone(),
            parent_disk: p.pkname.as_deref().map(format_disk_path),
            fstype: p.fstype.clone(),
            label: p.label.clone(),
            size: p.size.clone(),
            is_gpt_esp: p
                .parttype
                .as_deref()
                .map(|g| g.eq_ignore_ascii_case(ESP_PARTTYPE_GUID))
                .unwrap_or(false),
        })
        .collect();

    esps.sort_by_key(|e| (!e.is_gpt_esp, e.device.clone()));
    esps
}

pub fn find_boot_partitions(partitions: &[BlockPartition]) -> Vec<PartitionInfo> {
    partitions
        .iter()
        .filter(|p| SUPPORTED_FILESYSTEMS.contains(&p.fstype.as_str()))
        .map(|p| PartitionInfo {
            device: p.path.clone(),
            parent_disk: p.pkname.as_deref().map(format_disk_path),
            fstype: p.fstype.clone(),
            label: p.label.clone(),
            size: p.size.clone(),
            is_gpt_esp: false,
        })
        .collect()
}

pub fn format_disk_path(pkname: &str) -> String {
    if pkname.starts_with("/dev/") {
        pkname.to_string()
    } else {
        format!("/dev/{pkname}")
    }
}

pub fn get_parent_disk(runner: &CommandRunner, device: &str) -> Result<String> {
    let out = runner.run_checked("lsblk", &["-no", "PKNAME", device])?;
    let name = out
        .stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| RecoveryError::ParentDiskNotFound(device.to_string()))?;
    Ok(format_disk_path(name))
}

pub fn get_mountpoints(runner: &CommandRunner, device: &str) -> Vec<String> {
    let Ok(out) = runner.run_capture("findmnt", &["-n", "-o", "TARGET", device]) else {
        return Vec::new();
    };
    if !out.success {
        return Vec::new();
    }
    let mut mps: Vec<String> = out
        .stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    mps.sort_by_key(|mp| (mp != "/", mp.clone()));
    mps
}

/// Return the mountpoint of `device` holding an Arch-based root, preferring `/` on multi-subvolume btrfs.
pub fn get_mountpoint(runner: &CommandRunner, device: &str) -> Option<String> {
    let mps = get_mountpoints(runner, device);
    mps.iter()
        .find(|mp| is_arch_based_root(Path::new(mp)))
        .cloned()
        .or_else(|| mps.into_iter().next())
}

/// Detect an Arch-based GNU/Linux root purely by checking `usr/bin/pacman` and `etc/pacman.conf`.
pub fn is_arch_based_root(root: &Path) -> bool {
    root.join("usr/bin/pacman").is_file() && root.join("etc/pacman.conf").is_file()
}

/// Read a display name (`PRETTY_NAME` or `NAME`) from `os-release` inside `root` without
/// following an absolute symlink onto the running host.
pub fn read_os_name(root: &Path) -> String {
    let etc_path = root.join("etc/os-release");
    let usr_path = root.join("usr/lib/os-release");

    let candidate = match fs::symlink_metadata(&etc_path) {
        Ok(meta) if meta.file_type().is_symlink() => match fs::read_link(&etc_path) {
            Ok(target) if target.is_absolute() => {
                root.join(target.to_string_lossy().trim_start_matches('/'))
            }
            Ok(_) => etc_path,
            Err(_) => usr_path,
        },
        Ok(_) => etc_path,
        Err(_) => usr_path,
    };

    let Ok(content) = fs::read_to_string(candidate) else {
        return "Arch-based GNU/Linux".to_string();
    };

    let mut name = None;
    for raw in content.lines() {
        let Some((key, val)) = raw.trim().split_once('=') else {
            continue;
        };
        let cleaned = val.trim().trim_matches('"').trim_matches('\'');
        if cleaned.is_empty() {
            continue;
        }
        match key.trim() {
            "PRETTY_NAME" => return cleaned.to_string(),
            "NAME" => name = Some(cleaned.to_string()),
            _ => {}
        }
    }

    name.unwrap_or_else(|| "Arch-based GNU/Linux".to_string())
}

fn inspect_mounted_root(
    root: &Path,
    partition: &BlockPartition,
    subvolume: Option<String>,
    current_mountpoint: Option<String>,
    firmware: FirmwareMode,
) -> Option<ParchInstallation> {
    if !is_arch_based_root(root) {
        return None;
    }

    Some(ParchInstallation {
        device: partition.path.clone(),
        parent_disk: partition.pkname.as_deref().map(format_disk_path),
        fstype: partition.fstype.clone(),
        subvolume,
        current_mountpoint,
        os_name: read_os_name(root),
        size: partition.size.clone(),
        bootloaders: detect_bootloaders_in_root(root, firmware),
    })
}

pub fn scan_system<F>(
    runner: &CommandRunner,
    firmware: FirmwareMode,
    mut on_progress: F,
) -> Result<(Vec<ParchInstallation>, Vec<PartitionInfo>, Vec<PartitionInfo>)>
where
    F: FnMut(&str),
{
    let partitions = list_partitions(runner)?;
    let esps = find_esp_partitions(&partitions);
    let boot_partitions = find_boot_partitions(&partitions);
    let mut installations = Vec::new();

    for partition in &partitions {
        if !SUPPORTED_FILESYSTEMS.contains(&partition.fstype.as_str()) {
            continue;
        }

        on_progress(&format!("Scanning {} ({})...", partition.path, partition.fstype));

        let active_mounts = if !partition.mountpoints.is_empty() {
            partition.mountpoints.clone()
        } else {
            get_mountpoints(runner, &partition.path)
        };

        if !active_mounts.is_empty() {
            let mut found = false;
            for mp in &active_mounts {
                if let Some(install) =
                    inspect_mounted_root(Path::new(mp), partition, None, Some(mp.clone()), firmware)
                {
                    installations.push(install);
                    found = true;
                    break;
                }
            }
            if found || partition.fstype != "btrfs" {
                continue;
            }
        }

        {
            let mut guard = TempMountGuard::new("pbr-scan")?;
            if guard.mount_ro(runner, &partition.path, None)
                && let Some(install) =
                    inspect_mounted_root(guard.path(), partition, None, None, firmware)
            {
                installations.push(install);
                continue;
            }
        }

        if partition.fstype == "btrfs" {
            for subvol in BTRFS_SUBVOLUMES {
                let mut guard = TempMountGuard::new("pbr-scan-subvol")?;
                let opt = format!("subvol={subvol}");
                if guard.mount_ro(runner, &partition.path, Some(&opt))
                    && let Some(install) = inspect_mounted_root(
                        guard.path(),
                        partition,
                        Some((*subvol).to_string()),
                        None,
                        firmware,
                    )
                {
                    installations.push(install);
                    break;
                }
            }
        }
    }

    Ok((installations, esps, boot_partitions))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsblk_json_and_sorts_btrfs_root_first() {
        let sample = r#"{
            "blockdevices": [
                {
                    "path": "/dev/nvme0n1",
                    "type": "disk",
                    "children": [
                        {
                            "path": "/dev/nvme0n1p1",
                            "fstype": "vfat",
                            "type": "part",
                            "parttype": "C12A7328-F81F-11D2-BA4B-00A0C93EB93B",
                            "pkname": "nvme0n1",
                            "mountpoints": ["/boot/efi"],
                            "label": "EFI",
                            "size": "512M"
                        },
                        {
                            "path": "/dev/nvme0n1p2",
                            "fstype": "btrfs",
                            "type": "part",
                            "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                            "pkname": "nvme0n1",
                            "mountpoints": ["/var/log", "/home", "/"],
                            "label": "ParchLinux",
                            "size": "100G"
                        }
                    ]
                }
            ]
        }"#;

        let parts = parse_lsblk_json(sample).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1].mountpoints[0], "/");

        let esps = find_esp_partitions(&parts);
        assert_eq!(esps.len(), 1);
        assert!(esps[0].is_gpt_esp);
        assert_eq!(esps[0].parent_disk.as_deref(), Some("/dev/nvme0n1"));
    }

    #[test]
    fn detects_arch_root_by_pacman_binary_and_config() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pbr-pacman-check-{nanos}"));
        fs::create_dir_all(dir.join("usr/bin")).unwrap();
        fs::create_dir_all(dir.join("etc")).unwrap();

        assert!(!is_arch_based_root(&dir));

        fs::write(dir.join("etc/pacman.conf"), "[options]\n").unwrap();
        assert!(!is_arch_based_root(&dir));

        fs::write(dir.join("usr/bin/pacman"), "").unwrap();
        assert!(is_arch_based_root(&dir));

        let _ = fs::remove_dir_all(&dir);
    }
}
