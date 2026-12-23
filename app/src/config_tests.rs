//! Kiểm tra cấu hình an toàn của cửa sổ và giao diện (chạy được trên mọi máy).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::COMMANDS;

fn app_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_json(rel: &str) -> Value {
    let text = std::fs::read_to_string(app_dir().join(rel)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn ui_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&app_dir().join("ui"), &mut out);
    out
}

#[test]
fn window_only_loads_bundled_ui_with_strict_csp() {
    let conf = read_json("tauri.conf.json");
    assert_eq!(conf["build"]["frontendDist"], "ui");
    assert!(
        conf["build"].get("devUrl").is_none(),
        "không nạp giao diện từ máy chủ"
    );
    assert_eq!(conf["app"]["withGlobalTauri"], true);
    let csp = conf["app"]["security"]["csp"].as_str().unwrap();
    for must in [
        "default-src 'self'",
        "script-src 'self'",
        "object-src 'none'",
        "connect-src ipc: http://ipc.localhost",
    ] {
        assert!(csp.contains(must), "CSP thiếu {must}: {csp}");
    }
    for bad in ["unsafe-eval", "unsafe-inline", "https:", "*"] {
        assert!(!csp.contains(bad), "CSP không được có {bad}: {csp}");
    }
    let windows = conf["app"]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 1);
    assert!(
        windows[0].get("url").is_none(),
        "cửa sổ không mở trang ngoài"
    );
}

#[test]
fn capabilities_allow_exactly_our_commands() {
    let cap = read_json("capabilities/main.json");
    assert_eq!(cap["windows"], serde_json::json!(["main"]));
    let perms: Vec<&str> = cap["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            p.as_str()
                .expect("quyền dạng chữ, không có phạm vi mở rộng")
        })
        .collect();
    let mut expected: Vec<String> = vec!["core:event:default".to_string()];
    expected.extend(
        COMMANDS
            .iter()
            .map(|c| format!("allow-{}", c.replace('_', "-"))),
    );
    assert_eq!(
        perms, expected,
        "capabilities/main.json phải khớp command_list.rs"
    );
    let caps_dir: Vec<_> = std::fs::read_dir(app_dir().join("capabilities"))
        .unwrap()
        .collect();
    assert_eq!(caps_dir.len(), 1, "chỉ một file quyền");
}

#[test]
fn every_command_is_registered_in_the_window() {
    let src = std::fs::read_to_string(app_dir().join("src/window.rs")).unwrap();
    let (_, handler) = src.split_once("generate_handler![").unwrap();
    let (handler, _) = handler.split_once(']').unwrap();
    // Kiểm tra cả hai chiều. Hai danh sách quyền có thể cùng thiếu một lệnh đã đăng ký.
    let mut registered: Vec<_> = handler
        .lines()
        .map(|line| line.split("//").next().unwrap())
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    let mut allowed = COMMANDS.to_vec();
    registered.sort_unstable();
    allowed.sort_unstable();
    assert_eq!(registered, allowed, "Lệnh Tauri và quyền phải khớp");
    for c in COMMANDS {
        assert!(src.contains(&format!("fn {c}(")), "{c} chưa viết");
    }
}

#[test]
fn exe_always_asks_for_administrator() {
    let m = std::fs::read_to_string(app_dir().join("pctool.manifest")).unwrap();
    assert!(m.contains(r#"level="requireAdministrator""#));
    assert!(m.contains("Microsoft.Windows.Common-Controls"));
}

#[test]
fn ui_code_follows_safety_rules() {
    let files = ui_files();
    assert!(files.iter().any(|f| f.ends_with("index.html")));
    for f in files {
        let name = f.display().to_string();
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        assert!(
            matches!(ext, "html" | "css" | "js"),
            "chỉ có file html/css/js trong ui: {name}"
        );
        let text = std::fs::read_to_string(&f).unwrap();
        for bad in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "new Function",
            "http://",
            "https://",
            "style=\"",
            "onclick=",
        ] {
            assert!(!text.contains(bad), "{name} không được dùng {bad}");
        }
    }
}

#[test]
fn manifest_is_plain_ascii() {
    // Manifest được nhúng thành chuỗi trong file .rc; ký tự có dấu làm trình biên dịch tài nguyên lỗi.
    let m = std::fs::read_to_string(app_dir().join("pctool.manifest")).unwrap();
    assert!(m.is_ascii(), "pctool.manifest chỉ được dùng chữ không dấu");
}
