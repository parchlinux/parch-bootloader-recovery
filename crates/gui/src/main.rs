mod app;
mod backend;
mod window;

use gtk4::gio;
use gtk4::prelude::*;

fn main() -> gtk4::glib::ExitCode {
    let mut dry_run = false;
    let mut gtk_args = Vec::new();

    for (idx, arg) in std::env::args().enumerate() {
        if idx > 0 && arg == "--dry-run" {
            dry_run = true;
            continue;
        }
        if idx > 0 && (arg == "-h" || arg == "--help") {
            println!("Usage: parch-bootloader-recovery [OPTIONS]\n");
            println!("Options:");
            println!("      --dry-run  Preview repair commands without modifying disks or NVRAM");
            println!("  -h, --help     Print help");
            return gtk4::glib::ExitCode::SUCCESS;
        }
        gtk_args.push(arg);
    }

    gio::resources_register_include!("parch_bootloader_recovery.gresource")
        .expect("Failed to register compiled Blueprint resources");

    app::build(dry_run).run_with_args(&gtk_args)
}
