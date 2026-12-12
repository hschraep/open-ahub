fn main() {
    // tauri-build 2.8.0 emittiert KEINE rerun-if-changed-Anweisungen für
    // Icons/Config — ohne diese Zeilen läuft das Build-Skript bei einer
    // Icon-Änderung nicht erneut und cargo verlinkt die alte .ico-Ressource
    // (libresource.a) weiter in die EXE. Fund: 12.12.2026, Taskleisten-Icon.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=capabilities/default.json");
    tauri_build::build()
}