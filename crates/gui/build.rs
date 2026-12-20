use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let ui_src_dir = PathBuf::from("data/ui");
    let ui_out_dir = out_dir.join("ui");
    fs::create_dir_all(&ui_out_dir).expect("failed to create OUT_DIR/ui");

    let blp_files = [
        "window.blp",
        "scan_page.blp",
        "repair_page.blp",
        "progress_page.blp",
    ];

    for file in &blp_files {
        println!("cargo:rerun-if-changed=data/ui/{file}");
    }

    let mut args = vec![
        "batch-compile".to_string(),
        ui_out_dir.to_string_lossy().into_owned(),
        ui_src_dir.to_string_lossy().into_owned(),
    ];
    for file in &blp_files {
        args.push(ui_src_dir.join(file).to_string_lossy().into_owned());
    }

    let status = Command::new("blueprint-compiler")
        .args(&args)
        .status()
        .expect("failed to run blueprint-compiler (is blueprint-compiler installed?)");
    assert!(status.success(), "blueprint-compiler failed with {status}");

    let gresource_xml_path = out_dir.join("resources.gresource.xml");
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<gresources>
  <gresource prefix="/org/parchlinux/BootloaderRecovery/ui">
    <file compressed="true" preprocess="xml-stripblanks" alias="window.ui">ui/window.ui</file>
    <file compressed="true" preprocess="xml-stripblanks" alias="scan_page.ui">ui/scan_page.ui</file>
    <file compressed="true" preprocess="xml-stripblanks" alias="repair_page.ui">ui/repair_page.ui</file>
    <file compressed="true" preprocess="xml-stripblanks" alias="progress_page.ui">ui/progress_page.ui</file>
  </gresource>
</gresources>
"#;
    fs::write(&gresource_xml_path, xml).expect("failed to write resources.gresource.xml");

    glib_build_tools::compile_resources(
        &[out_dir.to_string_lossy().as_ref()],
        &gresource_xml_path.to_string_lossy(),
        "parch_bootloader_recovery.gresource",
    );
}
