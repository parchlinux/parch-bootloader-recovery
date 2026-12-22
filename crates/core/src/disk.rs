use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::bootloader::{BootloaderInfo, detect_bootloaders_in_root};
use crate::config::{BTRFS_SUBVOLUMES, ESP_MOUNTPOINTS, ESP_PARTTYPE_GUID, SUPPORTED_FILESYSTEMS};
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
    pub uuid: Option<String>,
    pub partuuid: Option<String>,
    pub size: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EspPartition {
    pub device: String,
    pub parent_disk: Option<String>,
    pub label: Option<String>,
    pub uuid: Option<String>,
    pub partuuid: Option<String>,
    pub size: Option<String>,
    pub is_gpt_esp: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EspHint {
    pub device: Option<String>,
    pub mountpoint: String,
    pub source_spec: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParchInstallation {
    pub device: String,
    pub parent_disk: Option<String>,
    pub fstype: String,
    pub subvolume: Option<String>,
    pub current_mountpoint: Option<String>,
    pub os_name: String,
    pub os_version: Option<String>,
    pub size: Option<String>,
    pub label: Option<String>,
    pub esp_hint: Option<EspHint>,
    pub bootloaders: Vec<BootloaderInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsRelease {
    pub id: Option<String>,
    pub id_like: Option<String>,
    pub pretty_name: Option<String>,
    pub name: Option<String>,
    pub version_id: Option<String>,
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
    uuid: Option<String>,
    partuuid: Option<String>,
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
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}"));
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

/// List all disk partitions via `lsblk -J`.
pub fn list_partitions(runner: &CommandRunner) -> Result<Vec<BlockPartition>> {
    let out = runner.run_checked(
        "lsblk",
        &[
            "-J",
            "-o",
            "PATH,FSTYPE,TYPE,PARTTYPE,PKNAME,MOUNTPOINTS,LABEL,UUID,PARTUUID,SIZE",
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

        // Prefer "/" first so mounted btrfs root subvolumes are inspected before /var/log, /home, etc.
        mountpoints.sort_by_key(|mp| (mp != "/", mp.clone()));

        out.push(BlockPartition {
            path: path.clone(),
            fstype: node.fstype.clone().unwrap_or_default().to_lowercase(),
            parttype: node.parttype.clone().map(|s| s.to_lowercase()),
            pkname: node.pkname.clone(),
            mountpoints,
            label: node.label.clone(),
            uuid: node.uuid.clone(),
            partuuid: node.partuuid.clone(),
            size: node.size.clone(),
        });
    }

    for child in &node.children {
        collect_partitions(child, out);
    }
}

pub fn find_esp_partitions(partitions: &[BlockPartition]) -> Vec<EspPartition> {
    let mut esps: Vec<EspPartition> = partitions
        .iter()
        .filter(|p| p.fstype == "vfat")
        .map(|p| {
            let is_gpt_esp = p
                .parttype
                .as_deref()
                .map(|g| g.eq_ignore_ascii_case(ESP_PARTTYPE_GUID))
                .unwrap_or(false);
            EspPartition {
                device: p.path.clone(),
                parent_disk: p.pkname.as_deref().map(format_disk_path),
                label: p.label.clone(),
                uuid: p.uuid.clone(),
                partuuid: p.partuuid.clone(),
                size: p.size.clone(),
                is_gpt_esp,
            }
        })
        .collect();

    // Sort true GPT ESPs first.
    esps.sort_by_key(|e| (!e.is_gpt_esp, e.device.clone()));
    esps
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

/// Return the mountpoint of `device` that looks like a GNU/Linux root filesystem
/// (contains `os-release`), preferring `/` on multi-subvolume btrfs mounts.
pub fn get_mountpoint(runner: &CommandRunner, device: &str) -> Option<String> {
    let mps = get_mountpoints(runner, device);
    mps.iter()
        .find(|mp| read_os_release_from_root(Path::new(mp)).is_some())
        .cloned()
        .or_else(|| mps.into_iter().next())
}

pub fn parse_os_release(content: &str) -> OsRelease {
    let mut result = OsRelease {
        id: None,
        id_like: None,
        pretty_name: None,
        name: None,
        version_id: None,
    };

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let cleaned = val.trim().trim_matches('"').trim_matches('\'').to_string();
        match key.trim() {
            "ID" => result.id = Some(cleaned.to_lowercase()),
            "ID_LIKE" => result.id_like = Some(cleaned.to_lowercase()),
            "PRETTY_NAME" => result.pretty_name = Some(cleaned),
            "NAME" => result.name = Some(cleaned),
            "VERSION_ID" => result.version_id = Some(cleaned),
            _ => {}
        }
    }

    result
}

/// Read `os-release` from a mounted root directory without following an absolute
/// symlink onto the running host's `/usr/lib/os-release`.
pub fn read_os_release_from_root(root: &Path) -> Option<OsRelease> {
    let etc_path = root.join("etc/os-release");
    let usr_path = root.join("usr/lib/os-release");

    let candidate = if let Ok(meta) = fs::symlink_metadata(&etc_path) {
        if meta.file_type().is_symlink() {
            if let Ok(target) = fs::read_link(&etc_path) {
                if target.is_absolute() {
                    let rel = target.to_string_lossy();
                    root.join(rel.trim_start_matches('/'))
                } else {
                    etc_path
                }
            } else {
                usr_path
            }
        } else {
            etc_path
        }
    } else {
        usr_path
    };

    let content = fs::read_to_string(candidate).ok()?;
    Some(parse_os_release(&content))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FstabEspEntry {
    pub spec: String,
    pub mountpoint: String,
}

/// Find an ESP-like mount entry (`/boot/efi`, `/efi`, or `/boot`) inside `etc/fstab`.
pub fn parse_fstab_esp(content: &str) -> Option<FstabEspEntry> {
    let mut best: Option<(usize, FstabEspEntry)> = None;

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let spec = cols[0];
        let mp = cols[1].trim_end_matches('/');
        let fstype = cols[2].to_lowercase();

        // Prefer vfat entries and more specific mountpoints (/boot/efi > /efi > /boot).
        let rank = match (mp, fstype.as_str()) {
            ("/boot/efi", "vfat") => 0,
            ("/efi", "vfat") => 1,
            ("/boot", "vfat") => 2,
            ("/boot/efi", _) => 3,
            ("/efi", _) => 4,
            _ => continue,
        };

        if best.as_ref().map(|(r, _)| rank < *r).unwrap_or(true) {
            best = Some((
                rank,
                FstabEspEntry {
                    spec: spec.to_string(),
                    mountpoint: mp.to_string(),
                },
            ));
        }
    }

    best.map(|(_, entry)| entry)
}

fn resolve_fstab_spec(spec: &str, partitions: &[BlockPartition]) -> Option<String> {
    if let Some(uuid) = spec.strip_prefix("UUID=") {
        let uuid = uuid.trim().trim_matches('"');
        return partitions
            .iter()
            .find(|p| p.uuid.as_deref().map(|u| u.eq_ignore_ascii_case(uuid)).unwrap_or(false))
            .map(|p| p.path.clone());
    }
    if let Some(partuuid) = spec.strip_prefix("PARTUUID=") {
        let partuuid = partuuid.trim().trim_matches('"');
        return partitions
            .iter()
            .find(|p| {
                p.partuuid
                    .as_deref()
                    .map(|u| u.eq_ignore_ascii_case(partuuid))
                    .unwrap_or(false)
            })
            .map(|p| p.path.clone());
    }
    if let Some(label) = spec.strip_prefix("LABEL=") {
        let label = label.trim().trim_matches('"');
        return partitions
            .iter()
            .find(|p| p.label.as_deref() == Some(label))
            .map(|p| p.path.clone());
    }
    if spec.starts_with("/dev/") {
        return partitions
            .iter()
            .find(|p| p.path == spec)
            .map(|p| p.path.clone());
    }
    None
}

pub fn is_arch_based_release(os: &OsRelease) -> bool {
    if matches!(os.id.as_deref(), Some("arch") | Some("parch")) {
        return true;
    }
    os.id_like
        .as_deref()
        .map(|like| like.split_whitespace().any(|tok| tok == "arch"))
        .unwrap_or(false)
}

/// Return true when `root` looks like an Arch-based GNU/Linux installation
/// (via `os-release` ID/ID_LIKE or presence of `pacman`).
pub fn is_arch_based_root(root: &Path, os: &OsRelease) -> bool {
    is_arch_based_release(os)
        || root.join("etc/pacman.conf").is_file()
        || root.join("usr/bin/pacman").is_file()
}

fn inspect_mounted_root(
    root: &Path,
    partition: &BlockPartition,
    subvolume: Option<String>,
    current_mountpoint: Option<String>,
    all_partitions: &[BlockPartition],
    firmware: FirmwareMode,
) -> Option<ParchInstallation> {
    let os = read_os_release_from_root(root)?;
    if !is_arch_based_root(root, &os) {
        return None;
    }

    let os_name = os
        .pretty_name
        .or(os.name)
        .or(os.id)
        .unwrap_or_else(|| "GNU/Linux".to_string());

    let esp_hint = fs::read_to_string(root.join("etc/fstab"))
        .ok()
        .and_then(|fstab| parse_fstab_esp(&fstab))
        .map(|entry| {
            let resolved = resolve_fstab_spec(&entry.spec, all_partitions);
            EspHint {
                device: resolved,
                mountpoint: entry.mountpoint,
                source_spec: entry.spec,
            }
        });

    let bootloaders = detect_bootloaders_in_root(root, firmware);

    Some(ParchInstallation {
        device: partition.path.clone(),
        parent_disk: partition.pkname.as_deref().map(format_disk_path),
        fstype: partition.fstype.clone(),
        subvolume,
        current_mountpoint,
        os_name,
        os_version: os.version_id,
        size: partition.size.clone(),
        label: partition.label.clone(),
        esp_hint,
        bootloaders,
    })
}

/// Scan all local partitions and return detected Parch Linux installations along
/// with candidate EFI System Partitions.
pub fn scan_system<F>(
    runner: &CommandRunner,
    firmware: FirmwareMode,
    mut on_progress: F,
) -> Result<(Vec<ParchInstallation>, Vec<EspPartition>)>
where
    F: FnMut(&str),
{
    let partitions = list_partitions(runner)?;
    let esps = find_esp_partitions(&partitions);
    let mut installations = Vec::new();

    for partition in &partitions {
        if !SUPPORTED_FILESYSTEMS.contains(&partition.fstype.as_str()) {
            continue;
        }

        on_progress(&format!("Scanning {} ({})...", partition.path, partition.fstype));

        // 1. Check every active mountpoint for this partition (important for btrfs, where
        //    /var/log, /home, /swap, and / can all share the same block device).
        let active_mounts = if !partition.mountpoints.is_empty() {
            partition.mountpoints.clone()
        } else {
            get_mountpoints(runner, &partition.path)
        };

        if !active_mounts.is_empty() {
            let mut found = false;
            for mp in &active_mounts {
                if let Some(install) = inspect_mounted_root(
                    Path::new(mp),
                    partition,
                    None,
                    Some(mp.clone()),
                    &partitions,
                    firmware,
                ) {
                    installations.push(install);
                    found = true;
                    break;
                }
            }
            if found {
                continue;
            }
            // For non-btrfs partitions that are already mounted without os-release, skip.
            // For btrfs, continue below to probe subvolumes (e.g. only /home may be mounted).
            if partition.fstype != "btrfs" {
                continue;
            }
        }

        // 2. Try default read-only mount (top-level for btrfs).
        {
            let mut guard = TempMountGuard::new("pbr-scan")?;
            if guard.mount_ro(runner, &partition.path, None)
                && let Some(install) = inspect_mounted_root(
                    guard.path(),
                    partition,
                    None,
                    None,
                    &partitions,
                    firmware,
                )
            {
                installations.push(install);
                continue;
            }
        }

        // 3. For btrfs, always probe standard subvolumes even if top-level mount succeeded.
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
                        &partitions,
                        firmware,
                    )
                {
                    installations.push(install);
                    break;
                }
            }
        }
    }

    // Attach fallback ESP hints? No, keep esp_hint strictly from fstab; UI chooses ESP
    // from `esps` (preferring same disk and `is_gpt_esp`) when fstab didn't specify one.
    let _ = ESP_MOUNTPOINTS;

    Ok((installations, esps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsblk_json_with_nested_children() {
        let sample = r#"{
            "blockdevices": [
                {
                    "path": "/dev/nvme0n1",
                    "fstype": null,
                    "type": "disk",
                    "parttype": null,
                    "pkname": null,
                    "mountpoints": [null],
                    "label": null,
                    "uuid": null,
                    "partuuid": null,
                    "size": "512G",
                    "children": [
                        {
                            "path": "/dev/nvme0n1p1",
                            "fstype": "vfat",
                            "type": "part",
                            "parttype": "C12A7328-F81F-11D2-BA4B-00A0C93EB93B",
                            "pkname": "nvme0n1",
                            "mountpoints": [null],
                            "label": "EFI",
                            "uuid": "ABCD-1234",
                            "partuuid": "1111-2222",
                            "size": "512M"
                        },
                        {
                            "path": "/dev/nvme0n1p2",
                            "fstype": "btrfs",
                            "type": "part",
                            "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                            "pkname": "nvme0n1",
                            "mountpoints": ["/mnt/test"],
                            "label": "parch",
                            "uuid": "aaaa-bbbb",
                            "partuuid": "3333-4444",
                            "size": "100G"
                        }
                    ]
                }
            ]
        }"#;

        let parts = parse_lsblk_json(sample).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].path, "/dev/nvme0n1p1");
        assert_eq!(parts[1].fstype, "btrfs");
        assert_eq!(parts[1].mountpoints, vec!["/mnt/test"]);

        let esps = find_esp_partitions(&parts);
        assert_eq!(esps.len(), 1);
        assert!(esps[0].is_gpt_esp);
        assert_eq!(esps[0].parent_disk.as_deref(), Some("/dev/nvme0n1"));
    }

    #[test]
    fn sorts_btrfs_root_mountpoint_first() {
        let sample = r#"{
            "blockdevices": [
                {
                    "path": "/dev/nvme0n1p2",
                    "fstype": "btrfs",
                    "type": "part",
                    "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                    "pkname": "nvme0n1",
                    "mountpoints": ["/var/log", "/var/cache", "/home", "/swap", "/"],
                    "label": "ParchLinux",
                    "uuid": "7ca01fdf-95ab-4094-9339-6ba663b39e04",
                    "partuuid": "6476f16b-8c4c-43eb-9994-02e05c8b20f5",
                    "size": "475.9G"
                }
            ]
        }"#;

        let parts = parse_lsblk_json(sample).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].mountpoints[0], "/");
    }

    #[test]
    fn detects_arch_based_releases_and_rejects_others() {
        let parch = parse_os_release("NAME=\"Parch Linux\"\nID=parch\n");
        assert!(is_arch_based_release(&parch));

        let arch = parse_os_release("NAME=\"Arch Linux\"\nID=arch\n");
        assert!(is_arch_based_release(&arch));

        let endeavour = parse_os_release("NAME=\"EndeavourOS\"\nID=endeavouros\nID_LIKE=arch\n");
        assert!(is_arch_based_release(&endeavour));

        let multi = parse_os_release("NAME=\"Custom\"\nID=custom\nID_LIKE=\"arch linux\"\n");
        assert!(is_arch_based_release(&multi));

        let fedora = parse_os_release("PRETTY_NAME=\"Fedora Linux 42\"\nID=fedora\n");
        assert!(!is_arch_based_release(&fedora));

        let ubuntu = parse_os_release("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n");
        assert!(!is_arch_based_release(&ubuntu));

        let false_substr = parse_os_release("NAME=\"Other\"\nID=other\nID_LIKE=research\n");
        assert!(!is_arch_based_release(&false_substr));
    }

    #[test]
    fn detects_arch_derivative_by_pacman_conf() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pbr-arch-pacman-{nanos}"));
        fs::create_dir_all(dir.join("etc")).unwrap();
        fs::write(dir.join("etc/pacman.conf"), "[options]\n").unwrap();

        let custom = parse_os_release("NAME=\"My Arch Spin\"\nID=myspin\n");
        assert!(!is_arch_based_release(&custom));
        assert!(is_arch_based_root(&dir, &custom));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_os_release_quoted_and_unquoted() {
        let content = r#"
NAME="Parch Linux"
PRETTY_NAME="Parch Linux Rolling"
ID=parch
VERSION_ID="2026.12"
"#;
        let os = parse_os_release(content);
        assert_eq!(os.id.as_deref(), Some("parch"));
        assert_eq!(os.pretty_name.as_deref(), Some("Parch Linux Rolling"));
        assert_eq!(os.version_id.as_deref(), Some("2026.12"));
    }

    #[test]
    fn parses_fstab_esp_prefers_vfat_boot_efi() {
        let fstab = r#"
# /etc/fstab
UUID=1111-2222 / btrfs rw,subvol=@ 0 0
UUID=ABCD-1234 /boot vfat rw,relatime 0 2
"#;
        let esp = parse_fstab_esp(fstab).unwrap();
        assert_eq!(esp.mountpoint, "/boot");
        assert_eq!(esp.spec, "UUID=ABCD-1234");
    }

    #[test]
    fn ignores_non_vfat_boot_in_fstab() {
        let fstab = r#"
UUID=1111-2222 / ext4 rw 0 1
UUID=9999-8888 /boot ext4 rw 0 2
"#;
        assert!(parse_fstab_esp(fstab).is_none());
    }
}
