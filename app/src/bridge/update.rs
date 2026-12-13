//! Tự cập nhật: nút "Kiểm tra cập nhật" (chỉ đọc) và "Cập nhật" (một Fix qua FixExecutor).
//! Thông tin bản mới giữ trong Rust; giao diện không gửi link hay mã SHA256 nào.

use std::path::PathBuf;
use std::sync::Arc;

use pctool_core::framework::{local_time, paths};
use pctool_core::ocr::download::Downloader;
use pctool_core::sha256;
use pctool_core::update::{
    self, UpdateDownloader, UpdateFix, UpdateInfo, Version, blocker, current_version,
};
use serde::Serialize;

use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::{AppState, lock};

pub const NO_UPDATE: &str = "Chưa có thông tin bản mới. Hãy bấm Kiểm tra cập nhật.";

/// Những gì cần từ máy. Bản thật: [`RealUpdate`]; test dùng bản giả.
pub trait UpdateServices: Send + Sync {
    fn downloader(&self) -> Box<dyn Downloader>;
    fn probe_startup(&self) -> bool {
        false
    }
    /// Đường dẫn file exe đang chạy.
    fn exe_path(&self) -> Result<PathBuf, String>;
    fn current(&self) -> Version;
    /// Thư mục cho file tạm.
    fn work_dir(&self) -> PathBuf;
}

pub struct RealUpdate;

impl UpdateServices for RealUpdate {
    fn probe_startup(&self) -> bool {
        true
    }
    fn downloader(&self) -> Box<dyn Downloader> {
        Box::new(UpdateDownloader::default())
    }
    fn exe_path(&self) -> Result<PathBuf, String> {
        std::env::current_exe().map_err(|e| format!("Không xác định được file app: {e}"))
    }
    fn current(&self) -> Version {
        current_version()
    }
    fn work_dir(&self) -> PathBuf {
        paths::data_dir().join("update")
    }
}

/// Bản mới đã tìm thấy + (sau khi cập nhật) file exe cần mở lại.
#[derive(Debug, Clone)]
pub struct PendingUpdate {
    pub info: UpdateInfo,
    pub exe: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub current: String,
    pub available: bool,
    pub version: String,
    pub notes: String,
    pub size_mb: f64,
    /// Lý do không tự cập nhật được (bản thử, sai tên file...). `None` = cập nhật được.
    pub blocked: Option<String>,
}

pub fn version_text() -> String {
    current_version().to_string()
}

/// Nút "Kiểm tra cập nhật" (và lần kiểm tra im lặng lúc mở app). Chỉ đọc.
pub fn start_check(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn UpdateServices>,
) -> Result<u64, String> {
    let slot = Arc::clone(&state.update);
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang hỏi GitHub bản mới nhất...");
            let current = svc.current();
            let found = update::check(svc.downloader().as_ref(), current, &svc.work_dir(), cancel);
            let found = match found {
                Ok(f) => f,
                Err(e) => return read_output::<UpdateView>(Err(e), ""),
            };
            let blocked = svc
                .exe_path()
                .map(|exe| blocker(&exe, current))
                .unwrap_or_else(Some);
            let view = match &found {
                Some(i) => UpdateView {
                    current: current.to_string(),
                    available: true,
                    version: i.version.to_string(),
                    notes: i.notes.clone(),
                    size_mb: (i.size as f64 / 1_048_576.0 * 10.0).round() / 10.0,
                    blocked,
                },
                None => UpdateView {
                    current: current.to_string(),
                    available: false,
                    version: String::new(),
                    notes: String::new(),
                    size_mb: 0.0,
                    blocked: None,
                },
            };
            let msg = match &found {
                Some(i) => format!("Có bản mới {}.", i.version),
                None => format!("Đang dùng bản mới nhất ({current})."),
            };
            *lock(&slot) = found.map(|info| PendingUpdate { info, exe: None });
            read_output(Ok(view), &msg)
        })
}

fn stamp() -> String {
    let t = local_time::now();
    format!("{}{}", t.date_stamp(), t.clock().replace(':', ""))
}

/// Nút "Cập nhật": dựng Fix từ bản mới đã lưu (giao diện không gửi gì).
pub fn preview_install(state: &AppState, svc: &dyn UpdateServices) -> Result<FixPreview, String> {
    let mut slot = lock(&state.update);
    let pending = slot.as_mut().ok_or(NO_UPDATE)?;
    let exe = svc.exe_path()?;
    let fix = UpdateFix::new(
        &exe,
        pending.info.clone(),
        svc.current(),
        &stamp(),
        svc.downloader(),
    )?;
    let fix = if svc.probe_startup() {
        fix.with_startup_probe(Box::new(pctool_core::system::SystemProcessRunner))
    } else {
        fix
    };
    pending.exe = Some(exe);
    drop(slot);
    Ok(fixes::preview(state, Box::new(fix)))
}

/// Sau khi cập nhật thành công: file exe để mở lại. Kiểm tra lại SHA256 trước khi mở.
pub fn restart_target(state: &AppState) -> Result<PathBuf, String> {
    let slot = lock(&state.update);
    let p = slot.as_ref().ok_or(NO_UPDATE)?;
    let exe = p.exe.clone().ok_or("Chưa cập nhật.")?;
    let ok = sha256::hex_of_file(&exe).is_ok_and(|h| h.eq_ignore_ascii_case(&p.info.sha256));
    if !ok {
        return Err("File app chưa phải bản mới (chưa cập nhật xong hoặc đã bị thay).".into());
    }
    Ok(exe)
}

/// Dọn `.new` / `.old-*` lúc mở app.
pub fn cleanup_on_start(svc: &dyn UpdateServices) {
    if let Ok(exe) = svc.exe_path() {
        let n = update::cleanup_leftovers(&exe);
        if n > 0 {
            pctool_core::framework::logger::info(&format!(
                "Đã dọn {n} file còn sót từ lần cập nhật trước."
            ));
        }
    }
    let _ = std::fs::remove_dir_all(svc.work_dir());
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use pctool_core::framework::{CancelToken, Error, SettingsService};
    use pctool_core::update::MANIFEST_URL;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};

    fn exe_bytes(size: usize) -> Vec<u8> {
        let mut b: Vec<u8> = (0..size).map(|i| (i * 13 % 251) as u8).collect();
        b[0] = b'M';
        b[1] = b'Z';
        b
    }

    type Files = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    struct Fake {
        files: Files,
    }

    impl Downloader for Fake {
        fn download(
            &self,
            url: &str,
            dest: &Path,
            _max: u64,
            cancel: &CancelToken,
        ) -> Result<(), Error> {
            cancel.check()?;
            let files = self.files.lock().unwrap();
            let (_, d) = files
                .iter()
                .find(|(u, _)| u == url)
                .ok_or_else(|| Error::other("Không kết nối được GitHub."))?;
            std::fs::write(dest, d).unwrap();
            Ok(())
        }
    }

    struct FakeUpdate {
        files: Files,
        dir: PathBuf,
        exe_name: &'static str,
        current: Version,
    }

    impl UpdateServices for FakeUpdate {
        fn downloader(&self) -> Box<dyn Downloader> {
            Box::new(Fake {
                files: Arc::clone(&self.files),
            })
        }
        fn exe_path(&self) -> Result<PathBuf, String> {
            Ok(self.dir.join(self.exe_name))
        }
        fn current(&self) -> Version {
            self.current
        }
        fn work_dir(&self) -> PathBuf {
            self.dir.join("tmp")
        }
    }

    fn setup(
        dir: &TempDir,
        exe_name: &'static str,
        current: Version,
    ) -> (Arc<FakeUpdate>, Vec<u8>) {
        let new = exe_bytes(1_200_000);
        let url = "https://github.com/Zinit-mid/PC-Tool-Rust/releases/download/v0.1.30/pctool.exe";
        let manifest = serde_json::json!({
            "version": "0.1.30", "url": url, "size": new.len(),
            "sha256": sha256::hex_of_bytes(&new), "notes": "Bản mới",
        })
        .to_string();
        std::fs::write(dir.0.join(exe_name), exe_bytes(1_000_100)).unwrap();
        let files = vec![
            (MANIFEST_URL.to_string(), manifest.into_bytes()),
            (url.to_string(), new.clone()),
        ];
        (
            Arc::new(FakeUpdate {
                files: Arc::new(Mutex::new(files)),
                dir: dir.0.clone(),
                exe_name,
                current,
            }),
            new,
        )
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    fn last(sink: &RecordingSink, id: u64) -> (&'static str, String, Option<serde_json::Value>) {
        match sink.wait_done(id).pop() {
            Some(JobEvent::Done {
                outcome,
                message,
                data,
                ..
            }) => (outcome, message, data),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn check_then_update_dry_run_safe_mode_and_real() {
        let dir = TempDir::new("upd-bridge");
        let st = state(&dir);
        let (svc, new) = setup(&dir, "pctool.exe", Version(0, 1, 29));
        let sink = RecordingSink::new();
        assert_eq!(preview_install(&st, svc.as_ref()).unwrap_err(), NO_UPDATE);

        let id = start_check(&st, sink.clone(), svc.clone()).unwrap();
        let (o, m, d) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        let d = d.unwrap();
        assert_eq!(d["available"], true);
        assert_eq!(d["version"], "0.1.30");
        assert_eq!(d["current"], "0.1.29");
        assert!(d["blocked"].is_null());
        assert!(!d.to_string().contains("https"), "giao diện không cần link");

        let exe = dir.0.join("pctool.exe");
        let before = std::fs::read(&exe).unwrap();
        let p = preview_install(&st, svc.as_ref()).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        assert_eq!(
            std::fs::read(&exe).unwrap(),
            before,
            "chạy thử không đổi file"
        );
        assert!(restart_target(&st).is_err());

        st.settings.set_safe_mode(true);
        let p = preview_install(&st, svc.as_ref()).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert_eq!(std::fs::read(&exe).unwrap(), before);

        st.settings.set_safe_mode(false);
        let p = preview_install(&st, svc.as_ref()).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert_eq!(std::fs::read(&exe).unwrap(), new);
        assert_eq!(restart_target(&st).unwrap(), exe);

        // Mở lại lần sau: dọn bản cũ.
        cleanup_on_start(svc.as_ref());
        let left: Vec<_> = std::fs::read_dir(&dir.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("pctool.exe"))
            .collect();
        assert_eq!(left, vec!["pctool.exe".to_string()]);
    }

    #[test]
    fn latest_dev_build_wrong_name_and_offline() {
        let dir = TempDir::new("upd-cases");
        let st = state(&dir);
        let sink = RecordingSink::new();

        let (svc, _) = setup(&dir, "pctool.exe", Version(0, 1, 30));
        let id = start_check(&st, sink.clone(), svc.clone()).unwrap();
        let (o, m, d) = last(&sink, id);
        assert_eq!(o, "succeeded");
        assert!(m.contains("mới nhất"), "{m}");
        assert_eq!(d.unwrap()["available"], false);
        assert_eq!(preview_install(&st, svc.as_ref()).unwrap_err(), NO_UPDATE);

        let (svc, _) = setup(&dir, "pctool.exe", Version(0, 1, 0));
        let id = start_check(&st, sink.clone(), svc.clone()).unwrap();
        let d = last(&sink, id).2.unwrap();
        assert!(d["blocked"].as_str().unwrap().contains("bản thử"));
        assert!(
            preview_install(&st, svc.as_ref())
                .unwrap_err()
                .contains("bản thử")
        );

        // Đổi tên file (ví dụ "Tool PC.exe") vẫn cập nhật được.
        let (svc, _) = setup(&dir, "Tool PC.exe", Version(0, 1, 2));
        let id = start_check(&st, sink.clone(), svc.clone()).unwrap();
        let d = last(&sink, id).2.unwrap();
        assert!(d["blocked"].is_null(), "{d}");

        let (svc, _) = setup(&dir, "pctool.txt", Version(0, 1, 2));
        let id = start_check(&st, sink.clone(), svc.clone()).unwrap();
        let d = last(&sink, id).2.unwrap();
        assert!(d["blocked"].as_str().unwrap().contains(".exe"));

        svc.files.lock().unwrap().clear();
        let id = start_check(&st, sink.clone(), svc.clone()).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "failed");
        assert!(m.contains("GitHub"), "{m}");
        assert!(!version_text().is_empty());
    }
}
