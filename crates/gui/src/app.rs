use gtk4::prelude::*;
use libadwaita as adw;
use parch_bootloader_core::config::APP_ID;

use crate::window;

pub fn build(dry_run: bool) -> adw::Application {
    let app = adw::Application::builder().application_id(APP_ID).build();

    app.connect_startup(|_| {
        gtk4::Window::set_default_icon_name(APP_ID);
    });

    app.connect_activate(move |app| {
        window::build_and_present(app, dry_run);
    });

    app
}
