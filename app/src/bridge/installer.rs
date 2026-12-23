//! Màn hình Cài nhanh ứng dụng.
//!
//! Danh sách app nằm ở lõi (`AppCatalog`, file `apps.user.json`). Giao diện chỉ gửi MÃ MỤC đã tick;
//! Rust đọc lại danh sách, dựng `InstallAppFix` (lõi kiểm tra lại mã winget / link) và chạy cả lô
//! thành MỘT việc qua hộp xác nhận + FixExecutor.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use pctool_core::framework::Fix;
use pctool_core::installer::icons::load_icons;
use pctool_core::installer::{
    AppCatalog, AppEntry, AppKind, CatalogOpResult, CatalogState, ImportError, InstallAppFix,
    PROFILES, entry::make_id,
};
use pctool_core::system::ScriptRunner;
use serde::{Deserialize, Serialize};

use super::AppState;
use super::batch::BatchFix;
use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};

/// Cài tối đa bấy nhiêu mục một lần (bằng giới hạn file nhập).
pub const MAX_INSTALL: usize = 500;
/// Đường dẫn / chữ nhận từ giao diện dài tối đa bấy nhiêu byte.
pub const MAX_TEXT: usize = 2048 + 64;

pub const STALE_MESSAGE: &str =
    "Có ứng dụng không còn trong danh sách. Hãy mở lại màn hình Cài nhanh.";

/// Những gì màn hình Cài nhanh cần từ máy. Bản thật: [`RealInstaller`]; test dùng bản giả.
pub trait InstallerServices: Send + Sync {
    fn catalog(&self) -> &AppCatalog;
    /// Dựng cách cài một mục (lõi kiểm tra lại mục trước khi cho chạy).
    fn install_fix(&self, entry: &AppEntry) -> Result<Box<dyn Fix>, String>;
}

/// Bản thật: danh sách ở `%ProgramData%\PCTool\apps.user.json`, winget thật, Desktop thật.
pub struct RealInstaller {
    catalog: AppCatalog,
}

impl RealInstaller {
    pub fn new() -> Self {
        Self {
            catalog: AppCatalog::open_default(),
        }
    }
}

impl Default for RealInstaller {
    fn default() -> Self {
        Self::new()
    }
}

impl InstallerServices for RealInstaller {
    fn catalog(&self) -> &AppCatalog {
        &self.catalog
    }

    fn install_fix(&self, entry: &AppEntry) -> Result<Box<dyn Fix>, String> {
        if entry.winget_id.as_deref().is_some_and(|id|id.eq_ignore_ascii_case("Gyan.FFmpeg") || id.eq_ignore_ascii_case("Gyan.FFmpeg.Essentials")) {
            return Ok(Box::new(super::portable::Portable));
        }
        Ok(Box::new(InstallAppFix::for_this_pc(entry)?))
    }
}

// ---------------------------------------------------------------- Xem danh sách

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRow {
    pub id: String,
    pub name: String,
    /// `winget`, `webShortcut`, `downloadPage`.
    pub kind: AppKind,
    pub kind_label: &'static str,
    /// Mã winget hoặc link.
    pub detail: String,
    pub group: String,
    /// Tick sẵn khi mở màn hình.
    pub selected: bool,
    /// Mục có sẵn trong app (bấm Ẩn), hay mục bạn tự thêm (bấm Xóa).
    pub built_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    pub name: &'static str,
    pub ids: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogView {
    pub items: Vec<AppRow>,
    pub profiles: Vec<ProfileView>,
    pub read_only: bool,
    pub warnings: Vec<String>,
    pub hidden_count: usize,
}

/// Kết quả một thao tác sửa danh sách: danh sách mới + câu báo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeView {
    pub view: CatalogView,
    pub message: String,
}

pub fn kind_label(kind: AppKind) -> &'static str {
    match kind {
        AppKind::Winget => "Cài bằng winget",
        AppKind::WebShortcut => "Lối tắt web ra Desktop",
        AppKind::DownloadPage => "Mở trang tải",
    }
}

fn state_view(s: CatalogState) -> CatalogView {
    CatalogView {
        items: s
            .items
            .into_iter()
            .map(|e| AppRow {
                kind_label: kind_label(e.kind),
                detail: match e.kind {
                    AppKind::Winget => e.winget_id.clone().unwrap_or_default(),
                    _ => e.url.clone().unwrap_or_default(),
                },
                group: e.group.clone().unwrap_or_else(|| "Khác".into()),
                id: e.id,
                name: e.name,
                kind: e.kind,
                selected: e.selected_by_default,
                built_in: e.built_in,
            })
            .collect(),
        profiles: PROFILES
            .iter()
            .map(|p| ProfileView {
                name: p.name,
                ids: p.ids.to_vec(),
            })
            .collect(),
        read_only: s.read_only,
        warnings: s.warnings,
        hidden_count: s.hidden_built_in.len(),
    }
}

/// Mở màn hình: mục mặc định + gợi ý + mục bạn tự thêm.
pub fn view(svc: &dyn InstallerServices) -> CatalogView {
    state_view(svc.catalog().load_all())
}

/// Đọc nền icon gốc của các app ĐÃ CÀI (chỉ đọc Registry + file icon). Lối tắt web thì bỏ qua.
/// Kết quả: danh sách `AppIcon` (mã mục, tên chương trình trên máy, ảnh PNG nếu lấy được).
pub fn start_icons(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: &dyn InstallerServices,
    scripts: Arc<dyn ScriptRunner>,
) -> Result<u64, String> {
    let apps: Vec<(String, String)> = svc
        .catalog()
        .load_all()
        .items
        .into_iter()
        .filter(|e| e.kind != AppKind::WebShortcut)
        .map(|e| (e.id, e.name))
        .collect();
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang tìm icon của các app đã cài...");
            read_output(
                load_icons(scripts.as_ref(), &apps, cancel),
                "Đã đọc icon các app đã cài.",
            )
        })
}

fn changed(svc: &dyn InstallerServices, r: CatalogOpResult) -> Result<ChangeView, String> {
    if !r.ok {
        return Err(r.message);
    }
    Ok(ChangeView {
        view: view(svc),
        message: r.message,
    })
}

fn check_text(s: &str, what: &str) -> Result<(), String> {
    if s.len() > MAX_TEXT {
        return Err(format!("{what} quá dài."));
    }
    Ok(())
}

// ---------------------------------------------------------------- Cài

/// Nút "Cài các mục đã chọn": giao diện chỉ gửi mã mục.
pub fn preview_install(
    state: &AppState,
    svc: &dyn InstallerServices,
    ids: &[String],
) -> Result<FixPreview, String> {
    if ids.is_empty() {
        return Err("Chưa tick ứng dụng nào để cài.".into());
    }
    if ids.len() > MAX_INSTALL {
        return Err("Chọn quá nhiều ứng dụng.".into());
    }
    let wanted: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    let items = svc.catalog().load_all().items;
    if wanted
        .iter()
        .any(|id| !items.iter().any(|e| e.id.as_str() == *id))
    {
        return Err(STALE_MESSAGE.into());
    }
    // Cài theo thứ tự trong danh sách, mỗi mã một lần.
    let mut batch = Vec::new();
    for e in items.iter().filter(|e| wanted.contains(e.id.as_str())) {
        let fix = svc
            .install_fix(e)
            .map_err(|err| format!("{}: {err}", e.name))?;
        batch.push((e.name.clone(), fix));
    }
    let title = format!("Cài {} ứng dụng", batch.len());
    Ok(fixes::preview(
        state,
        Box::new(BatchFix::new(title, "cài", batch)),
    ))
}

// ---------------------------------------------------------------- Sửa danh sách

/// Hộp "Thêm ứng dụng...".
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewApp {
    pub name: String,
    pub kind: AppKind,
    /// Mã winget (loại winget) hoặc link https (hai loại còn lại).
    pub value: String,
    #[serde(default)]
    pub group: Option<String>,
}

pub fn add_app(svc: &dyn InstallerServices, input: NewApp) -> Result<ChangeView, String> {
    check_text(&input.name, "Tên")?;
    check_text(&input.value, "Mã winget / link")?;
    check_text(input.group.as_deref().unwrap_or_default(), "Nhóm")?;
    let name = input.name.trim().to_string();
    let value = input.value.trim().to_string();
    let existing = svc.catalog().load_all().items;
    let id = make_id(&name, existing.iter().map(|e| e.id.as_str()));
    let mut entry = match input.kind {
        AppKind::Winget => AppEntry::winget(&id, &name, &value),
        kind => AppEntry::link(&id, &name, kind, &value),
    };
    entry.group = input
        .group
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty());
    // Bạn vừa thêm thì thường muốn cài luôn: tick sẵn.
    entry.selected_by_default = true;
    changed(svc, svc.catalog().add_or_update(&entry))
}

/// Nút Ẩn (mục có sẵn) / Xóa (mục bạn tự thêm).
pub fn remove_app(svc: &dyn InstallerServices, id: &str) -> Result<ChangeView, String> {
    check_text(id, "Mã mục")?;
    if !svc.catalog().load_all().items.iter().any(|e| e.id == id) {
        return Err(STALE_MESSAGE.into());
    }
    changed(svc, svc.catalog().remove(id))
}

pub fn restore_defaults(svc: &dyn InstallerServices) -> Result<ChangeView, String> {
    changed(svc, svc.catalog().restore_hidden_defaults())
}

// ---------------------------------------------------------------- Xuất / nhập

/// Nút "Xuất danh sách": `path` do hộp Lưu file của Windows trả về.
pub fn export_to(svc: &dyn InstallerServices, path: &str, now_unix: u64) -> Result<String, String> {
    check_text(path, "Đường dẫn")?;
    let text = svc.catalog().export(now_unix);
    std::fs::write(path, text).map_err(|e| format!("Không ghi được file: {e}"))?;
    Ok(format!(
        "Đã xuất danh sách (chỉ gồm app bạn tự thêm) ra {path}."
    ))
}

/// Nút "Nhập danh sách": `path` do hộp Mở file trả về. Lõi kiểm tra ≤1.000.000 byte, ≤500 mục,
/// từng mục hợp lệ. `replace`: mục trùng mã thì thay bằng bản trong file (hỏi bạn một lần trước).
pub fn import_from(
    svc: &dyn InstallerServices,
    path: &str,
    replace: bool,
) -> Result<ChangeView, String> {
    check_text(path, "Đường dẫn")?;
    let r = svc
        .catalog()
        .import_file(Path::new(path), |_, _| replace)
        .map_err(|e| match e {
            ImportError::BadFile(m) | ImportError::WriteFailed(m) => m,
        })?;
    let mut message = format!(
        "Đã thêm {} mục, thay {} mục, giữ nguyên {} mục đang có.",
        r.added, r.replaced, r.kept_existing
    );
    if !r.skipped.is_empty() {
        let shown: Vec<&str> = r.skipped.iter().take(10).map(String::as_str).collect();
        message.push_str(&format!(
            " Bỏ qua {} mục sai: {}",
            r.skipped.len(),
            shown.join("; ")
        ));
    }
    Ok(ChangeView {
        view: view(svc),
        message,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pctool_core::framework::SettingsService;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeFix, FakeRestorePoints, RecordingSink, TempDir};

    /// Danh sách trong thư mục tạm; "cài" là cách sửa giả đếm số lần chạy.
    struct FakeInstaller {
        catalog: AppCatalog,
        built: AtomicUsize,
        executed: Arc<AtomicUsize>,
    }

    impl FakeInstaller {
        fn new(dir: &TempDir) -> Self {
            Self {
                catalog: AppCatalog::new(dir.0.join("apps.user.json")),
                built: AtomicUsize::new(0),
                executed: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl InstallerServices for FakeInstaller {
        fn catalog(&self) -> &AppCatalog {
            &self.catalog
        }
        fn install_fix(&self, entry: &AppEntry) -> Result<Box<dyn Fix>, String> {
            // Như bản thật: mục sai thì không dựng được.
            if let Some(e) = pctool_core::installer::entry::validate(entry)
                .into_iter()
                .next()
            {
                return Err(e);
            }
            self.built.fetch_add(1, Ordering::SeqCst);
            let (mut f, _) = FakeFix::new();
            f.executed = Arc::clone(&self.executed);
            Ok(Box::new(f))
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn icons_run_in_background_and_skip_web_shortcuts() {
        use pctool_core::framework::{CancelToken, Error};
        use pctool_core::system::PowerShellOutput;
        let dir = TempDir::new("inst-icons");
        let st = state(&dir);
        st.settings.set_safe_mode(true); // chỉ đọc: Chế độ an toàn không chặn
        let svc = FakeInstaller::new(&dir);
        let run = |script: &str, _c: &CancelToken| -> Result<PowerShellOutput, Error> {
            let output = if script.contains("Uninstall") {
                r#"[{"hive":"HKLM","key":"c","name":"Google Chrome","icon":""},
                    {"hive":"HKLM","key":"f","name":"Facebook","icon":""}]"#
            } else {
                "[]"
            };
            Ok(PowerShellOutput {
                exit_code: 0,
                output: output.into(),
                error: String::new(),
                timed_out: false,
            })
        };
        let sink = RecordingSink::new();
        let id = start_icons(&st, sink.clone(), &svc, Arc::new(run)).unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done {
                outcome,
                data: Some(d),
                ..
            }) => {
                assert_eq!(*outcome, "succeeded");
                let list = d.as_array().unwrap();
                assert_eq!(list.len(), 1, "{d}");
                assert_eq!(list[0]["id"], "chrome");
                assert_eq!(list[0]["installedAs"], "Google Chrome");
                assert!(list[0]["icon"].is_null());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn view_lists_defaults_and_suggestions_with_profiles() {
        let dir = TempDir::new("inst-view");
        let svc = FakeInstaller::new(&dir);
        let v = view(&svc);
        let zalo = v.items.iter().find(|r| r.id == "zalo").unwrap();
        assert!(zalo.selected && zalo.built_in);
        assert_eq!(zalo.detail, "VNGCorp.Zalo");
        assert_eq!(zalo.kind_label, "Cài bằng winget");
        let fb = v.items.iter().find(|r| r.id == "facebook").unwrap();
        assert_eq!(fb.detail, "https://www.facebook.com");
        assert!(v.items.iter().any(|r| r.id == "7zip" && !r.selected));
        assert_eq!(v.profiles.len(), PROFILES.len());
        assert_eq!(v.hidden_count, 0);
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["items"][0]["kind"], "winget");
        assert!(json["items"][0].get("kindLabel").is_some());
    }

    #[test]
    fn install_takes_only_ids_and_runs_as_one_batch() {
        let dir = TempDir::new("inst-run");
        let st = state(&dir);
        let svc = FakeInstaller::new(&dir);
        let p = preview_install(&st, &svc, &ids(&["chrome", "zalo", "chrome"])).unwrap();
        assert_eq!(p.title, "Cài 2 ứng dụng", "mã trùng chỉ tính một lần");
        // Theo thứ tự trong danh sách (Zalo đứng trước Chrome).
        assert!(p.actions[0].starts_with("Zalo: "), "{:?}", p.actions);

        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        let last = sink.wait_done(id).pop().unwrap();
        assert!(
            matches!(
                last,
                JobEvent::Done {
                    outcome: "simulated",
                    ..
                }
            ),
            "{last:?}"
        );
        assert_eq!(svc.executed.load(Ordering::SeqCst), 0, "chạy thử không cài");

        let p = preview_install(&st, &svc, &ids(&["chrome", "zalo"])).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let last = sink.wait_done(id).pop().unwrap();
        assert!(
            matches!(
                last,
                JobEvent::Done {
                    outcome: "succeeded",
                    ..
                }
            ),
            "{last:?}"
        );
        assert_eq!(svc.executed.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn install_refuses_empty_unknown_and_too_many() {
        let dir = TempDir::new("inst-bad");
        let st = state(&dir);
        let svc = FakeInstaller::new(&dir);
        assert!(preview_install(&st, &svc, &[]).is_err());
        assert_eq!(
            preview_install(&st, &svc, &ids(&["zalo", "khong-co"])),
            Err(STALE_MESSAGE.to_string())
        );
        let many: Vec<String> = (0..=MAX_INSTALL).map(|i| format!("a{i}")).collect();
        assert!(preview_install(&st, &svc, &many).is_err());
        assert_eq!(svc.built.load(Ordering::SeqCst), 0);
        assert!(st.pending.is_empty());
    }

    #[test]
    fn safe_mode_blocks_install() {
        let dir = TempDir::new("inst-safe");
        let st = state(&dir);
        st.settings.set_safe_mode(true);
        let svc = FakeInstaller::new(&dir);
        let p = preview_install(&st, &svc, &ids(&["zalo"])).unwrap();
        assert!(p.safe_mode);
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let last = sink.wait_done(id).pop().unwrap();
        assert!(
            matches!(
                last,
                JobEvent::Done {
                    outcome: "blocked",
                    ..
                }
            ),
            "{last:?}"
        );
        assert_eq!(svc.executed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn add_app_validates_winget_id_and_https_link() {
        let dir = TempDir::new("inst-add");
        let svc = FakeInstaller::new(&dir);
        let bad_id = NewApp {
            name: "Lạ".into(),
            kind: AppKind::Winget,
            value: "--source evil".into(),
            group: None,
        };
        assert!(add_app(&svc, bad_id).is_err());
        let http = NewApp {
            name: "Web".into(),
            kind: AppKind::WebShortcut,
            value: "http://vd.com".into(),
            group: None,
        };
        assert!(add_app(&svc, http).is_err());
        let long = NewApp {
            name: "Dài".into(),
            kind: AppKind::DownloadPage,
            value: format!("https://vd.com/{}", "a".repeat(2100)),
            group: None,
        };
        assert!(add_app(&svc, long).is_err());

        let ok = NewApp {
            name: " Phần mềm Kế toán ".into(),
            kind: AppKind::Winget,
            value: " Vd.KeToan ".into(),
            group: Some(" Công việc ".into()),
        };
        let r = add_app(&svc, ok).unwrap();
        let row = r
            .view
            .items
            .iter()
            .find(|i| i.name == "Phần mềm Kế toán")
            .unwrap();
        assert_eq!(row.id, "phan-mem-ke-toan");
        assert_eq!(row.detail, "Vd.KeToan");
        assert_eq!(row.group, "Công việc");
        assert!(row.selected && !row.built_in);
    }

    #[test]
    fn remove_hides_defaults_and_deletes_own_items() {
        let dir = TempDir::new("inst-remove");
        let svc = FakeInstaller::new(&dir);
        let r = remove_app(&svc, "zalo").unwrap();
        assert!(!r.view.items.iter().any(|i| i.id == "zalo"));
        assert_eq!(r.view.hidden_count, 1);
        assert_eq!(remove_app(&svc, "zalo"), Err(STALE_MESSAGE.to_string()));
        let r = restore_defaults(&svc).unwrap();
        assert!(r.view.items.iter().any(|i| i.id == "zalo"));
    }

    #[test]
    fn export_then_import_with_one_choice_for_conflicts() {
        let dir = TempDir::new("inst-io");
        let svc = FakeInstaller::new(&dir);
        add_app(
            &svc,
            NewApp {
                name: "Kế toán".into(),
                kind: AppKind::Winget,
                value: "Vd.KeToan".into(),
                group: None,
            },
        )
        .unwrap();
        let file = dir.0.join("xuat.json");
        let msg = export_to(&svc, file.to_str().unwrap(), 1_700_000_000).unwrap();
        assert!(msg.contains("xuat.json"));

        // Máy khác: nhập vào danh sách trống.
        let other = TempDir::new("inst-io-2");
        let svc2 = FakeInstaller::new(&other);
        let r = import_from(&svc2, file.to_str().unwrap(), false).unwrap();
        assert!(r.message.starts_with("Đã thêm 1 mục"), "{}", r.message);
        assert!(r.view.items.iter().any(|i| i.id == "ke-toan"));

        // Nhập lại: trùng mã. Giữ mục đang có, hoặc thay.
        let r = import_from(&svc2, file.to_str().unwrap(), false).unwrap();
        assert!(r.message.contains("giữ nguyên 1 mục"), "{}", r.message);
        let r = import_from(&svc2, file.to_str().unwrap(), true).unwrap();
        assert!(r.message.contains("thay 1 mục"), "{}", r.message);
    }

    #[test]
    fn import_refuses_big_or_wrong_files() {
        let dir = TempDir::new("inst-io-bad");
        let svc = FakeInstaller::new(&dir);
        let big = dir.0.join("lon.json");
        std::fs::write(&big, vec![b' '; 1_000_001]).unwrap();
        assert!(import_from(&svc, big.to_str().unwrap(), false).is_err());
        let wrong = dir.0.join("sai.json");
        std::fs::write(&wrong, "{\"khong\": 1}").unwrap();
        assert!(import_from(&svc, wrong.to_str().unwrap(), false).is_err());
        let many = dir.0.join("nhieu.json");
        let items: Vec<String> = (0..501)
            .map(|i| format!("{{\"id\":\"a{i}\",\"name\":\"A{i}\",\"kind\":\"winget\",\"wingetId\":\"A.B{i}\"}}"))
            .collect();
        std::fs::write(&many, format!("{{\"items\":[{}]}}", items.join(","))).unwrap();
        assert!(import_from(&svc, many.to_str().unwrap(), false).is_err());
        assert!(!dir.0.join("apps.user.json").exists(), "chưa ghi gì");
    }
}
