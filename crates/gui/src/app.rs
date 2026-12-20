use gtk4::prelude::*;
use libadwaita as adw;
use parch_bootloader_core::config::APP_ID;

use crate::window;

pub fn build() -> adw::Application {
    let app = adw::Application::builder().application_id(APP_ID).build();

    app.connect_activate(|app| {
        window::build_and_present(app);
    });

    app
}
