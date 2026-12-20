mod app;
mod backend;
mod window;

use gtk4::gio;
use gtk4::prelude::*;

fn main() -> gtk4::glib::ExitCode {
    gio::resources_register_include!("parch_bootloader_recovery.gresource")
        .expect("Failed to register compiled Blueprint resources");

    app::build().run()
}
