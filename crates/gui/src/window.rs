use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use parch_recovery_core::bootloader::Bootloader;
use parch_recovery_core::config::{APP_ID, APP_NAME, ESP_MOUNTPOINTS};
use parch_recovery_core::diagnostics::{CheckStatus, DiagnosticCheck, FixAction};
use parch_recovery_core::disk::{ParchInstallation, PartitionInfo};
use parch_recovery_core::firmware::{FirmwareInfo, FirmwareMode};
use parch_recovery_core::protocol::{HelperEvent, LogLevel, ScanReport};

use crate::backend::{self, BackendMessage, DiagnoseRequest, FixRequest, RepairRequest};

const UI_PREFIX: &str = "/org/parchlinux/Recovery/ui";
const PARCH_WEBSITE_URL: &str = "https://parchlinux.com";
const PARCH_FORUM_URL: &str = "https://forum.parchlinux.com";
const ISSUE_URL: &str = "https://github.com/ParchLinux/parch-grub-fixer/issues";

#[derive(Default)]
struct AppState {
    firmware: Option<FirmwareInfo>,
    installations: Vec<ParchInstallation>,
    esp_partitions: Vec<PartitionInfo>,
    boot_partitions: Vec<PartitionInfo>,
    selected_installation: Option<usize>,
    selected_bootloader: Option<Bootloader>,
    dynamic_install_rows: Vec<adw::ActionRow>,
    dynamic_bootloader_rows: Vec<adw::ActionRow>,
    dynamic_health_rows: Vec<adw::ActionRow>,
    pending_fixes: Vec<FixAction>,
    dry_run: bool,
    scanning: bool,
    diagnosing: bool,
    repairing: bool,
}

#[derive(Clone)]
struct Widgets {
    window: adw::ApplicationWindow,
    nav_view: adw::NavigationView,

    // Scan page
    scan_page: adw::NavigationPage,
    refresh_button: gtk4::Button,
    empty_retry_button: gtk4::Button,
    error_retry_button: gtk4::Button,
    firmware_warning_banner: adw::Banner,
    scan_stack: gtk4::Stack,
    scan_error_status: adw::StatusPage,
    firmware_row: adw::ActionRow,
    firmware_badge: gtk4::Label,
    installations_group: adw::PreferencesGroup,

    // Repair page
    repair_page: adw::NavigationPage,
    bootloader_warning_banner: adw::Banner,
    target_os_row: adw::ActionRow,
    target_firmware_row: adw::ActionRow,
    bootloaders_group: adw::PreferencesGroup,
    boot_partition_row: adw::ComboRow,
    esp_group: adw::PreferencesGroup,
    esp_partition_row: adw::ComboRow,
    esp_mountpoint_row: adw::ComboRow,
    health_group: adw::PreferencesGroup,
    check_health_button: gtk4::Button,
    fix_issues_button: gtk4::Button,
    repair_button: gtk4::Button,

    // Progress page
    progress_page: adw::NavigationPage,
    progress_window_title: adw::WindowTitle,
    progress_icon_stack: gtk4::Stack,
    progress_title_label: gtk4::Label,
    progress_subtitle_label: gtk4::Label,
    progress_bar: gtk4::ProgressBar,
    log_view: gtk4::TextView,
    log_scroll: gtk4::ScrolledWindow,
    progress_back_button: gtk4::Button,
    progress_done_button: gtk4::Button,
}

fn escape(text: &str) -> String {
    glib::markup_escape_text(text).into()
}

fn load_widgets(app: &adw::Application) -> Widgets {
    let win_builder = gtk4::Builder::from_resource(&format!("{UI_PREFIX}/window.ui"));
    let scan_builder = gtk4::Builder::from_resource(&format!("{UI_PREFIX}/scan_page.ui"));
    let repair_builder = gtk4::Builder::from_resource(&format!("{UI_PREFIX}/repair_page.ui"));
    let progress_builder = gtk4::Builder::from_resource(&format!("{UI_PREFIX}/progress_page.ui"));

    let window: adw::ApplicationWindow = win_builder.object("window").expect("window missing");
    window.set_application(Some(app));

    let nav_view: adw::NavigationView = win_builder.object("nav_view").expect("nav_view missing");
    let scan_page: adw::NavigationPage = scan_builder.object("scan_page").expect("scan_page missing");
    let repair_page: adw::NavigationPage = repair_builder
        .object("repair_page")
        .expect("repair_page missing");
    let progress_page: adw::NavigationPage = progress_builder
        .object("progress_page")
        .expect("progress_page missing");

    nav_view.add(&scan_page);

    Widgets {
        window,
        nav_view,

        scan_page,
        refresh_button: scan_builder
            .object("refresh_button")
            .expect("refresh_button missing"),
        empty_retry_button: scan_builder
            .object("empty_retry_button")
            .expect("empty_retry_button missing"),
        error_retry_button: scan_builder
            .object("error_retry_button")
            .expect("error_retry_button missing"),
        firmware_warning_banner: scan_builder
            .object("firmware_warning_banner")
            .expect("firmware_warning_banner missing"),
        scan_stack: scan_builder.object("scan_stack").expect("scan_stack missing"),
        scan_error_status: scan_builder
            .object("scan_error_status")
            .expect("scan_error_status missing"),
        firmware_row: scan_builder
            .object("firmware_row")
            .expect("firmware_row missing"),
        firmware_badge: scan_builder
            .object("firmware_badge")
            .expect("firmware_badge missing"),
        installations_group: scan_builder
            .object("installations_group")
            .expect("installations_group missing"),

        repair_page,
        bootloader_warning_banner: repair_builder
            .object("bootloader_warning_banner")
            .expect("bootloader_warning_banner missing"),
        target_os_row: repair_builder
            .object("target_os_row")
            .expect("target_os_row missing"),
        target_firmware_row: repair_builder
            .object("target_firmware_row")
            .expect("target_firmware_row missing"),
        bootloaders_group: repair_builder
            .object("bootloaders_group")
            .expect("bootloaders_group missing"),
        boot_partition_row: repair_builder
            .object("boot_partition_row")
            .expect("boot_partition_row missing"),
        esp_group: repair_builder.object("esp_group").expect("esp_group missing"),
        esp_partition_row: repair_builder
            .object("esp_partition_row")
            .expect("esp_partition_row missing"),
        esp_mountpoint_row: repair_builder
            .object("esp_mountpoint_row")
            .expect("esp_mountpoint_row missing"),
        health_group: repair_builder
            .object("health_group")
            .expect("health_group missing"),
        check_health_button: repair_builder
            .object("check_health_button")
            .expect("check_health_button missing"),
        fix_issues_button: repair_builder
            .object("fix_issues_button")
            .expect("fix_issues_button missing"),
        repair_button: repair_builder
            .object("repair_button")
            .expect("repair_button missing"),

        progress_page,
        progress_window_title: progress_builder
            .object("progress_window_title")
            .expect("progress_window_title missing"),
        progress_icon_stack: progress_builder
            .object("progress_icon_stack")
            .expect("progress_icon_stack missing"),
        progress_title_label: progress_builder
            .object("progress_title_label")
            .expect("progress_title_label missing"),
        progress_subtitle_label: progress_builder
            .object("progress_subtitle_label")
            .expect("progress_subtitle_label missing"),
        progress_bar: progress_builder
            .object("progress_bar")
            .expect("progress_bar missing"),
        log_view: progress_builder.object("log_view").expect("log_view missing"),
        log_scroll: progress_builder
            .object("log_scroll")
            .expect("log_scroll missing"),
        progress_back_button: progress_builder
            .object("progress_back_button")
            .expect("progress_back_button missing"),
        progress_done_button: progress_builder
            .object("progress_done_button")
            .expect("progress_done_button missing"),
    }
}

pub fn build_and_present(app: &adw::Application, dry_run: bool) {
    let w = load_widgets(app);
    let state = Rc::new(RefCell::new(AppState {
        dry_run,
        ..AppState::default()
    }));

    if dry_run {
        w.window.set_title(Some("Parch Recovery (Dry Run)"));
        w.scan_page.set_title("Parch Recovery (Dry Run)");
        w.repair_page.set_title("Configure Repair (Dry Run)");
        w.repair_button.set_label("Preview Bootloader Repair");
    }

    register_window_actions(&w);

    // Wire scan / refresh triggers.
    {
        let w_cb = w.clone();
        let state_cb = state.clone();
        w.refresh_button
            .connect_clicked(move |_| start_scan(&w_cb, &state_cb));
    }
    {
        let w_cb = w.clone();
        let state_cb = state.clone();
        w.empty_retry_button
            .connect_clicked(move |_| start_scan(&w_cb, &state_cb));
    }
    {
        let w_cb = w.clone();
        let state_cb = state.clone();
        w.error_retry_button
            .connect_clicked(move |_| start_scan(&w_cb, &state_cb));
    }

    // Automatically switch ESP mountpoint away from "/boot" if a separate /boot is chosen.
    {
        let esp_mp_row = w.esp_mountpoint_row.clone();
        w.boot_partition_row.connect_selected_notify(move |row| {
            if row.selected() > 0 && esp_mp_row.selected() == 0 {
                // Index 2 is "/boot/efi" in ESP_MOUNTPOINTS.
                esp_mp_row.set_selected(2);
            }
        });
    }

    // Wire boot health check & fix buttons.
    {
        let w_cb = w.clone();
        let state_cb = state.clone();
        w.check_health_button
            .connect_clicked(move |_| start_diagnose(&w_cb, &state_cb));
    }
    {
        let w_cb = w.clone();
        let state_cb = state.clone();
        w.fix_issues_button
            .connect_clicked(move |_| confirm_and_start_fix(&w_cb, &state_cb));
    }

    // Wire repair button.
    {
        let w_cb = w.clone();
        let state_cb = state.clone();
        w.repair_button
            .connect_clicked(move |_| confirm_and_start_repair(&w_cb, &state_cb));
    }

    // Wire progress page buttons.
    {
        let w_cb = w.clone();
        w.progress_back_button.connect_clicked(move |_| {
            w_cb.nav_view.pop();
        });
    }
    {
        let w_cb = w.clone();
        let state_cb = state.clone();
        w.progress_done_button.connect_clicked(move |_| {
            w_cb.nav_view.pop_to_page(&w_cb.scan_page);
            start_scan(&w_cb, &state_cb);
        });
    }

    w.window.present();
    start_scan(&w, &state);
}

fn register_window_actions(w: &Widgets) {
    let forum_action = gio::SimpleAction::new("forum", None);
    {
        let window = w.window.clone();
        forum_action.connect_activate(move |_, _| {
            let launcher = gtk4::UriLauncher::new(PARCH_FORUM_URL);
            launcher.launch(Some(&window), gio::Cancellable::NONE, |_| {});
        });
    }
    w.window.add_action(&forum_action);

    let about_action = gio::SimpleAction::new("about", None);
    {
        let window = w.window.clone();
        about_action.connect_activate(move |_, _| {
            let about = adw::AboutDialog::builder()
                .application_name(APP_NAME)
                .application_icon(APP_ID)
                .developer_name("Parch Linux Team")
                .version(env!("CARGO_PKG_VERSION"))
                .comments("Detect Arch-based GNU/Linux installations and reinstall GRUB or rEFInd.")
                .website(PARCH_WEBSITE_URL)
                .support_url(PARCH_FORUM_URL)
                .issue_url(ISSUE_URL)
                .license_type(gtk4::License::Gpl30)
                .build();
            about.add_link("Parch Forum", PARCH_FORUM_URL);
            about.present(Some(&window));
        });
    }
    w.window.add_action(&about_action);
}

fn firmware_subtitle(mode: FirmwareMode) -> &'static str {
    match mode {
        FirmwareMode::Uefi => "GRUB (bootloader-id=Parch) and rEFInd supported if installed",
        FirmwareMode::Bios => "Legacy BIOS — GRUB only",
    }
}

fn start_scan(w: &Widgets, state: &Rc<RefCell<AppState>>) {
    {
        let mut st = state.borrow_mut();
        if st.scanning {
            return;
        }
        st.scanning = true;
    }

    w.refresh_button.set_sensitive(false);
    w.firmware_warning_banner.set_revealed(false);
    w.scan_stack.set_visible_child_name("loading");

    let rx = backend::run_scan();
    let w = w.clone();
    let state = state.clone();

    glib::timeout_add_local(Duration::from_millis(40), move || loop {
        match rx.try_recv() {
            Ok(BackendMessage::Event(HelperEvent::ScanComplete { report })) => {
                apply_scan_report(&w, &state, report);
            }
            Ok(BackendMessage::Event(HelperEvent::Error { message })) => {
                w.scan_error_status.set_description(Some(&message));
                w.scan_stack.set_visible_child_name("error");
            }
            Ok(BackendMessage::Event(_)) => {}
            Ok(BackendMessage::Finished) => {
                state.borrow_mut().scanning = false;
                w.refresh_button.set_sensitive(true);
                return glib::ControlFlow::Break;
            }
            Err(TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => {
                state.borrow_mut().scanning = false;
                w.refresh_button.set_sensitive(true);
                return glib::ControlFlow::Break;
            }
        }
    });
}

fn apply_scan_report(w: &Widgets, state: &Rc<RefCell<AppState>>, report: ScanReport) {
    // Clear previous rows.
    {
        let mut st = state.borrow_mut();
        for row in st.dynamic_install_rows.drain(..) {
            w.installations_group.remove(&row);
        }
        st.firmware = Some(report.firmware.clone());
        st.installations = report.installations;
        st.esp_partitions = report.esp_partitions;
        st.boot_partitions = report.boot_partitions;
    }

    // Firmware banner & row.
    match &report.firmware.warning {
        Some(warn) => {
            w.firmware_warning_banner.set_title(warn);
            w.firmware_warning_banner.set_revealed(true);
        }
        None => w.firmware_warning_banner.set_revealed(false),
    }

    let fw_title = format!("{} ({})", report.firmware.mode, report.firmware.arch);
    w.firmware_row.set_title(&escape(&fw_title));
    w.firmware_row
        .set_subtitle(&escape(firmware_subtitle(report.firmware.mode)));
    w.firmware_badge
        .set_label(if report.firmware.mode == FirmwareMode::Uefi {
            "UEFI"
        } else {
            "BIOS"
        });

    let count = state.borrow().installations.len();
    if count == 0 {
        w.scan_stack.set_visible_child_name("empty");
        return;
    }

    // Populate installation rows.
    let mut new_rows = Vec::with_capacity(count);
    for idx in 0..count {
        let install = state.borrow().installations[idx].clone();
        let row = adw::ActionRow::new();

        row.set_title(&escape(&install.os_name));

        let mut parts = vec![install.device.clone(), install.fstype.clone()];
        if let Some(subvol) = &install.subvolume {
            parts.push(format!("subvol={subvol}"));
        }
        if let Some(size) = &install.size {
            parts.push(size.clone());
        }
        if let Some(mp) = &install.current_mountpoint {
            parts.push(format!("mounted at {mp}"));
        }

        let available_names: Vec<&str> = install
            .bootloaders
            .iter()
            .filter(|b| b.available)
            .map(|b| b.kind.display_name())
            .collect();
        let bl_summary = if available_names.is_empty() {
            "no compatible bootloader installed".to_string()
        } else {
            format!("available: {}", available_names.join(", "))
        };
        parts.push(bl_summary);

        row.set_subtitle(&escape(&parts.join(" • ")));
        row.set_activatable(true);
        row.add_prefix(&gtk4::Image::from_icon_name("drive-harddisk-system-symbolic"));
        row.add_suffix(&gtk4::Image::from_icon_name("go-next-symbolic"));

        let w_click = w.clone();
        let state_click = state.clone();
        row.connect_activated(move |_| {
            open_repair_page(&w_click, &state_click, idx);
        });

        w.installations_group.add(&row);
        new_rows.push(row);
    }

    state.borrow_mut().dynamic_install_rows = new_rows;
    w.scan_stack.set_visible_child_name("results");
}

fn open_repair_page(w: &Widgets, state: &Rc<RefCell<AppState>>, install_idx: usize) {
    let (firmware, install, esps, boots) = {
        let mut st = state.borrow_mut();
        st.selected_installation = Some(install_idx);
        st.selected_bootloader = None;
        st.pending_fixes.clear();
        for row in st.dynamic_bootloader_rows.drain(..) {
            w.bootloaders_group.remove(&row);
        }
        for row in st.dynamic_health_rows.drain(..) {
            w.health_group.remove(&row);
        }
        w.fix_issues_button.set_visible(false);
        w.check_health_button.set_sensitive(true);
        (
            st.firmware.clone(),
            st.installations[install_idx].clone(),
            st.esp_partitions.clone(),
            st.boot_partitions.clone(),
        )
    };

    let Some(firmware) = firmware else {
        return;
    };

    let mut os_sub = vec![install.device.clone(), install.fstype.clone()];
    if let Some(subvol) = &install.subvolume {
        os_sub.push(format!("subvol={subvol}"));
    }
    w.target_os_row.set_title(&escape(&install.os_name));
    w.target_os_row.set_subtitle(&escape(&os_sub.join(" • ")));

    w.target_firmware_row
        .set_title(&escape(&format!("{} ({})", firmware.mode, firmware.arch)));
    w.target_firmware_row
        .set_subtitle(&escape(firmware_subtitle(firmware.mode)));

    // Build bootloader radio rows strictly from compatibility + installation status.
    let mut radio_root: Option<gtk4::CheckButton> = None;
    let mut first_available: Option<(Bootloader, gtk4::CheckButton)> = None;
    let mut new_rows = Vec::new();

    for info in &install.bootloaders {
        let row = adw::ActionRow::new();
        row.set_title(&escape(info.kind.display_name()));

        let subtitle = if info.available {
            match info.kind {
                Bootloader::Grub if firmware.mode == FirmwareMode::Uefi => {
                    "Installed • Reinstall GRUB (UEFI, --bootloader-id=Parch) and regenerate grub.cfg"
                        .to_string()
                }
                Bootloader::Grub => {
                    "Installed • Reinstall GRUB (BIOS i386-pc) and regenerate grub.cfg".to_string()
                }
                Bootloader::Refind => {
                    "Installed • Reinstall rEFInd UEFI boot manager".to_string()
                }
            }
        } else {
            info.reason
                .clone()
                .unwrap_or_else(|| "Unavailable".to_string())
        };
        row.set_subtitle(&escape(&subtitle));

        let check = gtk4::CheckButton::new();
        check.set_valign(gtk4::Align::Center);
        if let Some(group) = &radio_root {
            check.set_group(Some(group));
        } else {
            radio_root = Some(check.clone());
        }

        check.set_sensitive(info.available);
        row.set_sensitive(info.available);
        row.add_prefix(&check);
        if info.available {
            row.set_activatable_widget(Some(&check));
            let kind = info.kind;
            let state_toggle = state.clone();
            check.connect_toggled(move |btn| {
                if btn.is_active() {
                    state_toggle.borrow_mut().selected_bootloader = Some(kind);
                }
            });
            if first_available.is_none() {
                first_available = Some((info.kind, check.clone()));
            }
        }

        w.bootloaders_group.add(&row);
        new_rows.push(row);
    }

    state.borrow_mut().dynamic_bootloader_rows = new_rows;

    if let Some((kind, btn)) = first_available {
        btn.set_active(true);
        state.borrow_mut().selected_bootloader = Some(kind);
        w.bootloader_warning_banner.set_revealed(false);
        w.repair_button.set_sensitive(true);
    } else {
        w.bootloader_warning_banner
            .set_title("No compatible bootloader is installed on this GNU/Linux installation.");
        w.bootloader_warning_banner.set_revealed(true);
        w.repair_button.set_sensitive(false);
    }

    // Populate optional separate /boot partition selector (excluding the chosen root).
    {
        let mut labels = vec!["None (part of root)".to_string()];
        for part in boots.iter().filter(|b| b.device != install.device) {
            let mut desc = vec![part.device.clone(), part.fstype.clone()];
            if let Some(size) = &part.size {
                desc.push(size.clone());
            }
            if let Some(label) = &part.label
                && !label.is_empty()
            {
                desc.push(label.clone());
            }
            labels.push(desc.join(" • "));
        }
        let model = gtk4::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        w.boot_partition_row.set_model(Some(&model));
        w.boot_partition_row.set_selected(0);
    }

    // Configure ESP selector for UEFI mode.
    if firmware.mode == FirmwareMode::Uefi {
        w.esp_group.set_visible(true);

        let mut labels = Vec::new();
        for esp in &esps {
            let mut desc = vec![esp.device.clone()];
            if let Some(size) = &esp.size {
                desc.push(size.clone());
            }
            if let Some(label) = &esp.label
                && !label.is_empty()
            {
                desc.push(label.clone());
            }
            desc.push(if esp.is_gpt_esp {
                "GPT ESP".to_string()
            } else {
                "FAT32".to_string()
            });
            labels.push(desc.join(" • "));
        }

        let model = gtk4::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        w.esp_partition_row.set_model(Some(&model));

        // Pick best default ESP: same-disk GPT ESP -> first GPT ESP -> first FAT32.
        let best_idx = esps
            .iter()
            .position(|e| e.is_gpt_esp && e.parent_disk == install.parent_disk)
            .or_else(|| esps.iter().position(|e| e.is_gpt_esp))
            .or(if esps.is_empty() { None } else { Some(0) });

        if let Some(idx) = best_idx {
            w.esp_partition_row.set_selected(idx as u32);
        }

        // Default ESP mountpoint to /boot/efi (safest when /boot may be separate or root).
        w.esp_mountpoint_row.set_selected(2);

        if esps.is_empty() {
            w.bootloader_warning_banner
                .set_title("No FAT32 EFI System Partition (ESP) was detected on this machine.");
            w.bootloader_warning_banner.set_revealed(true);
            w.repair_button.set_sensitive(false);
        }
    } else {
        w.esp_group.set_visible(false);
    }

    w.nav_view.push(&w.repair_page);
}

fn selected_mount_options(
    w: &Widgets,
    st: &AppState,
    firmware: &FirmwareInfo,
    install: &ParchInstallation,
) -> (Option<String>, Option<String>, Option<String>) {
    let boot_sel = w.boot_partition_row.selected() as usize;
    let boot_device = if boot_sel == 0 {
        None
    } else {
        st.boot_partitions
            .iter()
            .filter(|b| b.device != install.device)
            .nth(boot_sel - 1)
            .map(|b| b.device.clone())
    };

    let (esp_device, esp_mountpoint) = if firmware.mode == FirmwareMode::Uefi {
        let sel_idx = w.esp_partition_row.selected() as usize;
        let esp_dev = st.esp_partitions.get(sel_idx).map(|e| e.device.clone());
        let mp_idx = w.esp_mountpoint_row.selected() as usize;
        let esp_mp = ESP_MOUNTPOINTS.get(mp_idx).copied().unwrap_or("/boot/efi");
        (esp_dev, Some(esp_mp.to_string()))
    } else {
        (None, None)
    };

    (boot_device, esp_device, esp_mountpoint)
}

fn start_diagnose(w: &Widgets, state: &Rc<RefCell<AppState>>) {
    let req = {
        let mut st = state.borrow_mut();
        if st.diagnosing {
            return;
        }
        let Some(firmware) = st.firmware.clone() else {
            return;
        };
        let Some(install) = st.selected_installation.and_then(|i| st.installations.get(i)).cloned()
        else {
            return;
        };
        let (boot_device, esp_device, esp_mountpoint) =
            selected_mount_options(w, &st, &firmware, &install);
        st.diagnosing = true;
        st.pending_fixes.clear();
        for row in st.dynamic_health_rows.drain(..) {
            w.health_group.remove(&row);
        }
        DiagnoseRequest {
            device: install.device,
            fstype: install.fstype,
            subvolume: install.subvolume,
            boot_device,
            esp_device,
            esp_mountpoint,
        }
    };

    w.check_health_button.set_sensitive(false);
    w.check_health_button.set_label("Checking…");
    w.fix_issues_button.set_visible(false);

    let rx = backend::run_diagnose(&req);
    let w = w.clone();
    let state = state.clone();

    glib::timeout_add_local(Duration::from_millis(40), move || loop {
        match rx.try_recv() {
            Ok(BackendMessage::Event(HelperEvent::DiagnosticsComplete { checks })) => {
                apply_diagnostics(&w, &state, checks);
            }
            Ok(BackendMessage::Event(HelperEvent::Error { message })) => {
                let row = adw::ActionRow::new();
                row.set_title("Health check failed");
                row.set_subtitle(&escape(&message));
                row.add_prefix(&gtk4::Image::from_icon_name("dialog-error-symbolic"));
                w.health_group.add(&row);
                state.borrow_mut().dynamic_health_rows.push(row);
            }
            Ok(BackendMessage::Event(_)) => {}
            Ok(BackendMessage::Finished) => {
                state.borrow_mut().diagnosing = false;
                w.check_health_button.set_sensitive(true);
                w.check_health_button.set_label("Check Health");
                return glib::ControlFlow::Break;
            }
            Err(TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => {
                state.borrow_mut().diagnosing = false;
                w.check_health_button.set_sensitive(true);
                w.check_health_button.set_label("Check Health");
                return glib::ControlFlow::Break;
            }
        }
    });
}

fn apply_diagnostics(w: &Widgets, state: &Rc<RefCell<AppState>>, checks: Vec<DiagnosticCheck>) {
    let mut fixes = Vec::new();
    let mut rows = Vec::new();

    for check in checks {
        let row = adw::ActionRow::new();
        row.set_title(&escape(&check.title));
        row.set_subtitle(&escape(&check.detail));

        let icon = match check.status {
            CheckStatus::Ok => "emblem-ok-symbolic",
            CheckStatus::Warn => "dialog-warning-symbolic",
            CheckStatus::Error => "dialog-error-symbolic",
        };
        let img = gtk4::Image::from_icon_name(icon);
        match check.status {
            CheckStatus::Ok => img.add_css_class("success"),
            CheckStatus::Warn => img.add_css_class("warning"),
            CheckStatus::Error => img.add_css_class("error"),
        }
        row.add_prefix(&img);

        if let Some(fix) = check.fix
            && !fixes.contains(&fix)
        {
            fixes.push(fix);
        }

        w.health_group.add(&row);
        rows.push(row);
    }

    w.fix_issues_button.set_visible(!fixes.is_empty());
    let mut st = state.borrow_mut();
    st.pending_fixes = fixes;
    st.dynamic_health_rows = rows;
}

fn confirm_and_start_fix(w: &Widgets, state: &Rc<RefCell<AppState>>) {
    let req = {
        let st = state.borrow();
        let Some(firmware) = st.firmware.as_ref() else {
            return;
        };
        let Some(install) = st.selected_installation.and_then(|i| st.installations.get(i)) else {
            return;
        };
        let rebuild_initramfs = st.pending_fixes.contains(&FixAction::RebuildInitramfs);
        let remove_pacman_lock = st.pending_fixes.contains(&FixAction::RemovePacmanLock);
        if !rebuild_initramfs && !remove_pacman_lock {
            return;
        }
        let (boot_device, esp_device, esp_mountpoint) =
            selected_mount_options(w, &st, firmware, install);
        FixRequest {
            device: install.device.clone(),
            subvolume: install.subvolume.clone(),
            boot_device,
            esp_device,
            esp_mountpoint,
            rebuild_initramfs,
            remove_pacman_lock,
            dry_run: st.dry_run,
        }
    };

    if req.dry_run {
        start_fix(w, state, req);
        return;
    }

    let mut items = Vec::new();
    if req.remove_pacman_lock {
        items.push("• Remove stale /var/lib/pacman/db.lck");
    }
    if req.rebuild_initramfs {
        items.push("• Rebuild initramfs images (mkinitcpio -P)");
    }

    let dialog = adw::AlertDialog::new(
        Some("Apply Recovery Fixes?"),
        Some(&format!(
            "The following actions will run on {}:\n\n{}",
            req.device,
            items.join("\n")
        )),
    );
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("apply", "Apply Fixes");
    dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    let w_cb = w.clone();
    let state_cb = state.clone();
    dialog.connect_response(Some("apply"), move |_, _| {
        start_fix(&w_cb, &state_cb, req.clone());
    });

    dialog.present(Some(&w.window));
}

fn start_fix(w: &Widgets, state: &Rc<RefCell<AppState>>, req: FixRequest) {
    {
        let mut st = state.borrow_mut();
        if st.repairing {
            return;
        }
        st.repairing = true;
    }

    w.log_view.buffer().set_text("");
    w.progress_bar.set_fraction(0.0);
    w.progress_icon_stack.set_visible_child_name("running");
    w.progress_back_button.set_visible(false);
    w.progress_done_button.set_visible(false);

    let mode_label = if req.dry_run { "Dry Run Fixes" } else { "Applying Fixes" };
    w.progress_window_title.set_title(mode_label);
    w.progress_window_title.set_subtitle(&req.device);
    w.progress_title_label
        .set_label(&format!("{mode_label} on {}…", req.device));
    w.progress_subtitle_label
        .set_label("Waiting for helper output…");

    w.nav_view.push(&w.progress_page);

    let rx = backend::run_fix(&req);
    drive_progress_stream(w.clone(), state.clone(), rx);
}

fn build_repair_request(w: &Widgets, state: &Rc<RefCell<AppState>>) -> Option<RepairRequest> {
    let st = state.borrow();
    let firmware = st.firmware.as_ref()?;
    let install = st.installations.get(st.selected_installation?)?;
    let bootloader = st.selected_bootloader?;
    let (boot_device, esp_device, esp_mountpoint) =
        selected_mount_options(w, &st, firmware, install);

    Some(RepairRequest {
        device: install.device.clone(),
        subvolume: install.subvolume.clone(),
        bootloader,
        boot_device,
        esp_device,
        esp_mountpoint,
        dry_run: st.dry_run,
    })
}

fn confirm_and_start_repair(w: &Widgets, state: &Rc<RefCell<AppState>>) {
    let Some(req) = build_repair_request(w, state) else {
        return;
    };

    if req.dry_run {
        start_repair(w, state, req);
        return;
    }

    let boot_note = match &req.boot_device {
        Some(dev) => format!("\n/boot: {dev}"),
        None => String::new(),
    };
    let esp_note = match (&req.esp_device, &req.esp_mountpoint) {
        (Some(dev), Some(mp)) => format!("\nESP: {dev} (mounted at {mp})"),
        _ => String::new(),
    };
    let subvol_note = match &req.subvolume {
        Some(sv) => format!(" (subvol={sv})"),
        None => String::new(),
    };
    let body = format!(
        "This will reinstall {} on {}{subvol_note}.{boot_note}{esp_note}\n\nMake sure no other tool is modifying this disk.",
        req.bootloader.display_name(),
        req.device,
    );

    let dialog = adw::AlertDialog::new(
        Some(&format!("Reinstall {}?", req.bootloader.display_name())),
        Some(&body),
    );
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("reinstall", "Reinstall");
    dialog.set_response_appearance("reinstall", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    let w_cb = w.clone();
    let state_cb = state.clone();
    dialog.connect_response(Some("reinstall"), move |_, _| {
        start_repair(&w_cb, &state_cb, req.clone());
    });

    dialog.present(Some(&w.window));
}

fn append_log(w: &Widgets, prefix: &str, message: &str) {
    let buffer = w.log_view.buffer();
    let mut end = buffer.end_iter();
    let line = if prefix.is_empty() {
        format!("{message}\n")
    } else {
        format!("[{prefix}] {message}\n")
    };
    buffer.insert(&mut end, &line);

    let scroll = w.log_scroll.clone();
    glib::idle_add_local_once(move || {
        let adj = scroll.vadjustment();
        adj.set_value(adj.upper());
    });
}

fn start_repair(w: &Widgets, state: &Rc<RefCell<AppState>>, req: RepairRequest) {
    {
        let mut st = state.borrow_mut();
        if st.repairing {
            return;
        }
        st.repairing = true;
    }

    w.log_view.buffer().set_text("");
    w.progress_bar.set_fraction(0.0);
    w.progress_icon_stack.set_visible_child_name("running");
    w.progress_back_button.set_visible(false);
    w.progress_done_button.set_visible(false);

    let mode_label = if req.dry_run { "Dry Run" } else { "Repairing" };
    w.progress_window_title
        .set_title(&format!("{mode_label} {}", req.bootloader.display_name()));
    w.progress_window_title.set_subtitle(&req.device);
    w.progress_title_label.set_label(&format!(
        "{mode_label} {} on {}…",
        req.bootloader.display_name(),
        req.device
    ));
    w.progress_subtitle_label
        .set_label("Waiting for helper output…");

    w.nav_view.push(&w.progress_page);

    let rx = backend::run_repair(&req);
    drive_progress_stream(w.clone(), state.clone(), rx);
}

fn drive_progress_stream(
    w: Widgets,
    state: Rc<RefCell<AppState>>,
    rx: std::sync::mpsc::Receiver<BackendMessage>,
) {
    glib::timeout_add_local(Duration::from_millis(40), move || loop {
        match rx.try_recv() {
            Ok(BackendMessage::Event(ev)) => match ev {
                HelperEvent::Log { level, message } => {
                    let prefix = match level {
                        LogLevel::Info => "info",
                        LogLevel::Warn => "warn",
                        LogLevel::Error => "error",
                        LogLevel::Stdout => "",
                        LogLevel::Stderr => "stderr",
                    };
                    append_log(&w, prefix, &message);
                }
                HelperEvent::Progress { step, fraction } => {
                    w.progress_subtitle_label.set_label(&step);
                    if let Some(f) = fraction {
                        w.progress_bar.set_fraction(f.clamp(0.0, 1.0));
                    }
                }
                HelperEvent::RepairComplete {
                    bootloader,
                    device,
                    message,
                } => {
                    w.progress_icon_stack.set_visible_child_name("success");
                    w.progress_bar.set_fraction(1.0);
                    w.progress_window_title.set_title("Repair Complete");
                    w.progress_window_title.set_subtitle(&device);
                    w.progress_title_label
                        .set_label(&format!("{} Reinstalled", bootloader.display_name()));
                    w.progress_subtitle_label.set_label(&message);
                    append_log(&w, "done", &message);
                    w.progress_back_button.set_visible(true);
                    w.progress_done_button.set_visible(true);
                }
                HelperEvent::FixComplete { device, message } => {
                    w.progress_icon_stack.set_visible_child_name("success");
                    w.progress_bar.set_fraction(1.0);
                    w.progress_window_title.set_title("Recovery Complete");
                    w.progress_window_title.set_subtitle(&device);
                    w.progress_title_label.set_label("Fixes Applied");
                    w.progress_subtitle_label.set_label(&message);
                    append_log(&w, "done", &message);
                    w.progress_back_button.set_visible(true);
                    w.progress_done_button.set_visible(true);
                }
                HelperEvent::Error { message } => {
                    w.progress_icon_stack.set_visible_child_name("error");
                    w.progress_window_title.set_title("Operation Failed");
                    w.progress_title_label.set_label("Recovery Operation Failed");
                    w.progress_subtitle_label.set_label(&message);
                    append_log(&w, "error", &message);
                    w.progress_back_button.set_visible(true);
                }
                HelperEvent::ScanComplete { .. } | HelperEvent::DiagnosticsComplete { .. } => {}
            },
            Ok(BackendMessage::Finished) => {
                state.borrow_mut().repairing = false;
                return glib::ControlFlow::Break;
            }
            Err(TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => {
                state.borrow_mut().repairing = false;
                w.progress_back_button.set_visible(true);
                return glib::ControlFlow::Break;
            }
        }
    });
}
