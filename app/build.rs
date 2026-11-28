// Bước build của Tauri: đọc tauri.conf.json, sinh quyền cho từng lệnh, nhúng biểu tượng và
// manifest "luôn chạy quyền Administrator" vào exe.
// Chỉ chạy khi build cho Windows (Tauri chỉ là phụ thuộc trên Windows).

include!("src/command_list.rs");

fn main() {
    println!("cargo:rerun-if-changed=pctool.manifest");
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=ui");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let windows =
        tauri_build::WindowsAttributes::new().app_manifest(include_str!("pctool.manifest"));
    let attrs = tauri_build::Attributes::new()
        .windows_attributes(windows)
        .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS));
    if let Err(e) = tauri_build::try_build(attrs) {
        panic!("Lỗi bước build Tauri: {e:#}");
    }
}
