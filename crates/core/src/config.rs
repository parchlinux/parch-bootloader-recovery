pub const APP_ID: &str = "org.parchlinux.BootloaderRecovery";
pub const APP_NAME: &str = "Parch Bootloader Recovery";
pub const HELPER_BIN_NAME: &str = "parch-bootloader-helper";
pub const HELPER_SYSTEM_PATH: &str = "/usr/bin/parch-bootloader-helper";

pub const GRUB_BOOTLOADER_ID: &str = "Parch";

pub const MOUNT_ROOT: &str = "/mnt";
pub const WORKDIR_PREFIX: &str = "parch-bootloader-recovery-";

pub const EFI_SYS_PATH: &str = "/sys/firmware/efi";
pub const EFI_VARS_PATH: &str = "/sys/firmware/efi/efivars";

/// GPT Partition Type GUID for an EFI System Partition (ESP).
pub const ESP_PARTTYPE_GUID: &str = "c12a7328-f81f-11d2-ba4b-00a0c93eb93b";

/// Candidate root filesystems to scan for Parch Linux installations.
pub const SUPPORTED_FILESYSTEMS: &[&str] = &["ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs"];

/// Candidate btrfs subvolumes commonly used for the root filesystem.
pub const BTRFS_SUBVOLUMES: &[&str] = &["@", "/@", "ROOT"];

/// Common mountpoints for an EFI System Partition inside the target root.
pub const ESP_MOUNTPOINTS: &[&str] = &["/boot", "/efi", "/boot/efi"];

/// Virtual filesystems bind-mounted into the chroot.
pub const BIND_SOURCES: &[&str] = &["/dev", "/dev/pts", "/proc", "/sys", "/run"];
