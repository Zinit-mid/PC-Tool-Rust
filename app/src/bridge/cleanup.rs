//! Màn hình Dọn dẹp: dọn rác, thư mục thông minh (file trùng, sắp xếp theo loại), file cứng đầu.
//!
//! Kết quả quét được GIỮ TRONG RUST theo mã quét. Giao diện chỉ gửi lại mã quét (và mã các mục
//! dọn rác đã chọn), không gửi danh sách file, nên không thể nhờ giao diện xóa/chuyển file khác.
//! Mọi thao tác thay đổi máy là `Fix` của lõi, chỉ chạy qua hộp xác nhận + FixExecutor.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use pctool_core::cleanup::{
    self, CleanupFix, CleanupItem, DuplicateGroup, DuplicateMoveFix, DuplicateTrashFix, KeepRule,
    MoveItem, OrganizeFix, RecycleBin, ScanSize, Trasher, duplicates, folder_guard, junk, organize,
    stubborn,
};
use pctool_core::framework::{CancelToken, Error, Fix};
use serde::Serialize;

use super::AppState;
use super::batch::BatchFix;
use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::scans::{SCAN_EXPIRED, ScanData, ScannedItems};

/// Giao diện hiện tối đa bấy nhiêu dòng (dữ liệu đầy đủ vẫn nằm trong Rust).
pub const MAX_ROWS_SHOWN: usize = 300;
/// Giới hạn dữ liệu nhận từ giao diện.
pub const MAX_IDS: usize = 50;
pub const MAX_TEXT: usize = 1024;

fn check_text(s: &str, what: &str) -> Result<(), String> {
    if s.len() > MAX_TEXT {
        return Err(format!("{what} quá dài."));
    }
    Ok(())
}

// ---------------------------------------------------------------- Dọn rác

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JunkRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub files: u64,
    pub bytes: u64,
    pub size_text: String,
    /// Chọn sẵn (theo lõi) và có rác.
    pub selected: bool,
    /// Không quét được mục này (các mục khác vẫn quét).
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JunkScanView {
    pub token: u64,
    pub rows: Vec<JunkRow>,
    pub total_text: String,
}

fn scan_junk(
    items: &[CleanupItem],
    bin: &dyn RecycleBin,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<(ScannedItems, Vec<JunkRow>), Error> {
    let mut kept = Vec::new();
    let mut rows = Vec::new();
    let n = items.len().max(1);
    for (i, item) in items.iter().enumerate() {
        cancel.check()?;
        progress(&format!(
            "Đang quét {} ({}/{}): {}%",
            item.name,
            i + 1,
            items.len(),
            i * 100 / n
        ));
        let (size, error) = match junk::scan(item, bin, cancel) {
            Ok(s) => (s, None),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(Error::Other(msg)) => (ScanSize::default(), Some(msg)),
        };
        rows.push(JunkRow {
            id: item.id.clone(),
            name: item.name.clone(),
            description: item.description.clone(),
            files: size.files,
            bytes: size.bytes,
            size_text: junk::format_size(size.bytes),
            selected: item.selected && size.bytes > 0,
            error,
        });
        kept.push((item.clone(), size));
    }
    Ok((kept, rows))
}

/// Nút "Quét" (chỉ đọc). `items`: bản thật là `junk::build_items()`.
pub fn start_junk_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    items: Vec<CleanupItem>,
    bin: Arc<dyn RecycleBin>,
) -> Result<u64, String> {
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Quét rác",
        move |progress, cancel| {
            let result = scan_junk(&items, bin.as_ref(), progress, cancel).map(|(kept, rows)| {
                let total: u64 = rows.iter().map(|r| r.bytes).sum();
                scans.put(token, ScanData::Junk(kept));
                JunkScanView {
                    token,
                    rows,
                    total_text: junk::format_size(total),
                }
            });
            read_output(result, "Quét xong.")
        },
    )
}

/// Nút "Dọn": giao diện gửi mã quét và mã các mục đã chọn.
pub fn preview_junk_clean(
    state: &AppState,
    bin: Arc<dyn RecycleBin>,
    token: u64,
    ids: &[String],
) -> Result<FixPreview, String> {
    if ids.is_empty() {
        return Err("Chưa chọn mục nào để dọn.".into());
    }
    if ids.len() > MAX_IDS {
        return Err("Chọn quá nhiều mục.".into());
    }
    let Some(ScanData::Junk(kept)) = state.scans.get(token) else {
        return Err(SCAN_EXPIRED.into());
    };
    let wanted: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    for id in &wanted {
        if !kept.iter().any(|(item, _)| item.id == *id) {
            return Err("Có mục không có trong kết quả quét. Hãy quét lại.".into());
        }
    }
    let fixes: Vec<CleanupFix> = kept
        .into_iter()
        .filter(|(item, size)| wanted.contains(item.id.as_str()) && size.bytes > 0)
        .map(|(item, size)| CleanupFix::new(item, size, Arc::clone(&bin)))
        .collect();
    if fixes.is_empty() {
        return Err("Các mục đã chọn không có gì để dọn.".into());
    }
    let title = format!("Dọn rác: {} mục", fixes.len());
    let items = fixes
        .into_iter()
        .map(|f| (f.item().name.clone(), Box::new(f) as Box<dyn Fix>))
        .collect();
    Ok(fixes::preview(
        state,
        Box::new(BatchFix::new(title, "dọn", items)),
    ))
}

// ---------------------------------------------------------------- File trùng

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateRow {
    /// Bản giữ lại (bản cũ nhất).
    pub keep: String,
    /// Mọi file trong nhóm (bản cũ nhất đứng đầu).
    pub files: Vec<String>,
    /// Vị trí bản mới nhất trong `files` (giữ khi chọn "Giữ bản mới nhất").
    pub newest: usize,
    pub extras: Vec<String>,
    pub size_text: String,
    pub wasted_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateScanView {
    pub token: u64,
    pub root: String,
    pub groups: Vec<DuplicateRow>,
    pub total_groups: usize,
    pub total_extras: usize,
    pub wasted_text: String,
}

fn duplicate_view(token: u64, root: &str, groups: &[DuplicateGroup]) -> DuplicateScanView {
    let wasted: u64 = groups.iter().map(|g| g.wasted_bytes()).sum();
    DuplicateScanView {
        token,
        root: root.to_string(),
        groups: groups
            .iter()
            .take(MAX_ROWS_SHOWN)
            .map(|g| DuplicateRow {
                keep: g.keep().path.display().to_string(),
                files: g
                    .files
                    .iter()
                    .map(|f| f.path.display().to_string())
                    .collect(),
                newest: duplicates::newest_index(g),
                extras: g
                    .extras()
                    .iter()
                    .map(|f| f.path.display().to_string())
                    .collect(),
                size_text: cleanup::size_text(g.len),
                wasted_text: cleanup::size_text(g.wasted_bytes()),
            })
            .collect(),
        total_groups: groups.len(),
        total_extras: groups.iter().map(|g| g.extras().len()).sum(),
        wasted_text: cleanup::size_text(wasted),
    }
}

/// Nút "Quét file trùng" (chỉ đọc). Kiểm tra thư mục TRƯỚC khi quét.
pub fn start_usage(state: &AppState, sink: Arc<dyn EventSink>, path: &str) -> Result<u64, String> {
    check_text(path, "Đường dẫn")?;
    // Chỉ cho phép gốc ổ trong thao tác đọc dung lượng, không nới quyền dọn.
    let b = path.as_bytes();
    let root = if b.len() == 3 && b[0].is_ascii_alphabetic() && &b[1..] == b":\\" {
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetDriveTypeW(root: *const u16) -> u32;
            }
            let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
            // SAFETY: tên gốc ổ đã kiểm tra, kết thúc bằng NUL.
            if !matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3) {
                return Err("Chỉ đọc ổ nội bộ hoặc USB.".into());
            }
        }
        path.to_string()
    } else {
        folder_guard::check(path)?
    };
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Phân tích dung lượng",
        move |progress, cancel| {
            progress("Đang cộng dung lượng các file đọc được…");
            read_output(
                duplicates::usage(Path::new(&root), cancel),
                "Đã phân tích dung lượng.",
            )
        },
    )
}

pub fn start_duplicate_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    path: &str,
) -> Result<u64, String> {
    check_text(path, "Đường dẫn")?;
    let root = folder_guard::check(path)?;
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Tìm file trùng",
        move |progress, cancel| {
            progress(&format!("Đang tìm file trùng trong {root}..."));
            let result = duplicates::scan(Path::new(&root), cancel).map(|groups| {
                let view = duplicate_view(token, &root, &groups);
                scans.put(token, ScanData::Duplicates { root, groups });
                view
            });
            read_output(result, "Quét file trùng xong.")
        },
    )
}

fn keep_rule(keep_newest: bool) -> KeepRule {
    if keep_newest {
        KeepRule::Newest
    } else {
        KeepRule::Oldest
    }
}

/// Nút "Chuyển vào thư mục riêng": dùng đúng các nhóm của lần quét `token`.
pub fn preview_duplicate_move(
    state: &AppState,
    token: u64,
    keep_newest: bool,
) -> Result<FixPreview, String> {
    let Some(ScanData::Duplicates { root, groups }) = state.scans.get(token) else {
        return Err(SCAN_EXPIRED.into());
    };
    let fix = DuplicateMoveFix::new(&root, groups, None)?
        .keeping(keep_rule(keep_newest))
        .with_recovery(Arc::clone(&state.recovery));
    Ok(fixes::preview(state, Box::new(fix)))
}

/// Nút "Xóa file trùng (vào Thùng rác)": các bản thừa vào Thùng rác của Windows.
pub fn preview_duplicate_trash(
    state: &AppState,
    token: u64,
    keep_newest: bool,
    trash: Arc<dyn Trasher>,
) -> Result<FixPreview, String> {
    let Some(ScanData::Duplicates { root, groups }) = state.scans.get(token) else {
        return Err(SCAN_EXPIRED.into());
    };
    let fix = DuplicateTrashFix::new(&root, groups, keep_rule(keep_newest), trash)?;
    Ok(fixes::preview(state, Box::new(fix)))
}

// ---------------------------------------------------------------- Sắp xếp theo loại

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeRow {
    pub file: String,
    pub folder: String,
    pub size_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeView {
    pub token: u64,
    pub root: String,
    pub rows: Vec<OrganizeRow>,
    pub total: usize,
}

fn organize_view(token: u64, root: &str, plan: &[MoveItem]) -> OrganizeView {
    OrganizeView {
        token,
        root: root.to_string(),
        rows: plan
            .iter()
            .take(MAX_ROWS_SHOWN)
            .map(|m| OrganizeRow {
                file: m.file_name(),
                folder: m
                    .dest_folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                size_text: cleanup::size_text(m.len),
            })
            .collect(),
        total: plan.len(),
    }
}

/// Nút "Xem gợi ý sắp xếp" (chỉ đọc).
pub fn start_organize_plan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    path: &str,
) -> Result<u64, String> {
    check_text(path, "Đường dẫn")?;
    let root = folder_guard::check(path)?;
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Xem file để sắp xếp",
        move |progress, cancel| {
            progress(&format!("Đang xem các file trong {root}..."));
            let result = cancel.check().map(|()| {
                let plan = organize::plan(Path::new(&root), SystemTime::now());
                let view = organize_view(token, &root, &plan);
                scans.put(token, ScanData::Organize { root, plan });
                view
            });
            read_output(result, "Đã có gợi ý sắp xếp.")
        },
    )
}

/// Nút "Sắp xếp theo loại": dùng đúng gợi ý của lần xem `token`.
pub fn preview_organize(state: &AppState, token: u64) -> Result<FixPreview, String> {
    let Some(ScanData::Organize { root, plan }) = state.scans.get(token) else {
        return Err(SCAN_EXPIRED.into());
    };
    let fix = OrganizeFix::new(&root, plan, None)?;
    Ok(fixes::preview(state, Box::new(fix)))
}

// ---------------------------------------------------------------- File cứng đầu

/// Mã xác nhận cần gõ để chuyển `path` vào thùng PCTool (hiện sau khi chọn đường dẫn).
/// Kiểm tra đường dẫn luôn để báo sớm nếu không được phép.
pub fn move_code_for(path: &str) -> Result<String, String> {
    check_text(path, "Đường dẫn")?;
    let p = stubborn::guard(path)?;
    Ok(stubborn::move_code(&p))
}

/// Ba nút của thẻ File cứng đầu: lõi đã kiểm tra đường dẫn và mã xác nhận khi dựng cách sửa.
pub fn preview_built<F: Fix + 'static>(
    state: &AppState,
    path: &str,
    code: &str,
    build: impl FnOnce(&str, &str) -> Result<F, String>,
) -> Result<FixPreview, String> {
    check_text(path, "Đường dẫn")?;
    check_text(code, "Mã xác nhận")?;
    let fix = build(path, code.trim())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::scans::{MAX_SCANS, ScanStore};
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use pctool_core::cleanup::JunkKind;
    use pctool_core::framework::SettingsService;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct FakeBin {
        emptied: AtomicUsize,
    }

    impl RecycleBin for FakeBin {
        fn query(&self) -> Result<ScanSize, Error> {
            // Thùng rác giả: có 2 mục cho tới khi được dọn.
            let full = self.emptied.load(Ordering::SeqCst) == 0;
            Ok(if full {
                ScanSize {
                    bytes: 2048,
                    files: 2,
                }
            } else {
                ScanSize::default()
            })
        }
        fn empty(&self) -> Result<(), Error> {
            self.emptied.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    /// Hai mục rác trong thư mục tạm (có file) + thùng rác giả.
    fn junk_items(dir: &TempDir) -> Vec<CleanupItem> {
        let a = dir.0.join("rac-a");
        let b = dir.0.join("rac-b");
        std::fs::create_dir_all(a.join("con")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("1.tmp"), vec![1u8; 3000]).unwrap();
        std::fs::write(a.join("con").join("2.tmp"), vec![2u8; 1000]).unwrap();
        let mut bin = CleanupItem::files("bin", "Thùng rác", "thùng rác", Vec::new());
        bin.kind = JunkKind::RecycleBin;
        vec![
            CleanupItem::files("a", "Rác A", "file tạm A", vec![a]),
            CleanupItem::files("b", "Rác B", "trống", vec![b]),
            bin,
        ]
    }

    fn done_data(sink: &RecordingSink, id: u64) -> serde_json::Value {
        match sink.wait_done(id).last() {
            Some(JobEvent::Done {
                data: Some(d),
                outcome,
                ..
            }) => {
                assert_eq!(*outcome, "succeeded");
                d.clone()
            }
            other => panic!("{other:?}"),
        }
    }

    fn outcome(sink: &RecordingSink, id: u64) -> (&'static str, String) {
        match sink.wait_done(id).last() {
            Some(JobEvent::Done {
                outcome, message, ..
            }) => (*outcome, message.clone()),
            other => panic!("{other:?}"),
        }
    }

    fn scan(st: &AppState, dir: &TempDir, bin: &Arc<FakeBin>) -> (u64, serde_json::Value) {
        let sink = RecordingSink::new();
        let id = start_junk_scan(st, sink.clone(), junk_items(dir), bin.clone()).unwrap();
        let d = done_data(&sink, id);
        (d["token"].as_u64().unwrap(), d)
    }

    #[test]
    fn junk_scan_lists_sizes_and_keeps_result_in_rust() {
        let dir = TempDir::new("junk-scan");
        let st = state(&dir);
        let bin = Arc::new(FakeBin::default());
        let (token, d) = scan(&st, &dir, &bin);
        let rows = d["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["id"], "a");
        assert_eq!(rows[0]["files"], 2);
        assert_eq!(rows[0]["bytes"], 4000);
        assert_eq!(rows[0]["selected"], true);
        assert_eq!(rows[1]["selected"], false, "mục trống không chọn sẵn");
        assert!(matches!(st.scans.get(token), Some(ScanData::Junk(v)) if v.len() == 3));
    }

    #[test]
    fn junk_clean_refuses_bad_input() {
        let dir = TempDir::new("junk-bad");
        let st = state(&dir);
        let bin = Arc::new(FakeBin::default());
        let (token, _) = scan(&st, &dir, &bin);
        let b: Arc<dyn RecycleBin> = bin.clone();
        assert!(preview_junk_clean(&st, b.clone(), token, &[]).is_err());
        assert_eq!(
            preview_junk_clean(&st, b.clone(), token + 99, &["a".into()]),
            Err(SCAN_EXPIRED.to_string())
        );
        assert!(preview_junk_clean(&st, b.clone(), token, &["khong-co".into()]).is_err());
        assert!(
            preview_junk_clean(&st, b.clone(), token, &["b".into()]).is_err(),
            "mục trống thì không có gì để dọn"
        );
        let many: Vec<String> = (0..=MAX_IDS).map(|i| i.to_string()).collect();
        assert!(preview_junk_clean(&st, b, token, &many).is_err());
        assert!(st.pending.is_empty());
    }

    #[test]
    fn junk_clean_dry_run_keeps_files_real_run_deletes() {
        let dir = TempDir::new("junk-run");
        let st = state(&dir);
        let bin = Arc::new(FakeBin::default());
        let (token, _) = scan(&st, &dir, &bin);
        let b: Arc<dyn RecycleBin> = bin.clone();
        let ids = vec!["a".to_string(), "bin".to_string(), "a".to_string()];

        let p = preview_junk_clean(&st, b.clone(), token, &ids).unwrap();
        assert_eq!(p.title, "Dọn rác: 2 mục", "mục trùng tên chỉ tính một lần");
        assert!(p.actions.iter().any(|a| a.starts_with("Rác A: Xóa 2 file")));
        assert!(p.actions.iter().any(|a| a.starts_with("Thùng rác: ")));
        assert!(!p.undoable);

        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(outcome(&sink, id).0, "simulated");
        assert!(
            dir.0.join("rac-a").join("1.tmp").exists(),
            "chạy thử không xóa"
        );
        assert_eq!(bin.emptied.load(Ordering::SeqCst), 0);

        let p = preview_junk_clean(&st, b, token, &ids).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, msg) = outcome(&sink, id);
        assert_eq!(o, "succeeded", "{msg}");
        assert!(!dir.0.join("rac-a").join("1.tmp").exists());
        assert!(dir.0.join("rac-a").exists(), "giữ lại thư mục gốc");
        assert_eq!(bin.emptied.load(Ordering::SeqCst), 1);
        assert!(msg.contains("Rác A"), "{msg}");
    }

    #[test]
    fn junk_batch_stops_between_items() {
        let dir = TempDir::new("junk-stop");
        let items = junk_items(&dir);
        let bin: Arc<dyn RecycleBin> = Arc::new(FakeBin::default());
        let fixes: Vec<CleanupFix> = items
            .into_iter()
            .take(1)
            .map(|i| CleanupFix::new(i, ScanSize { bytes: 1, files: 1 }, bin.clone()))
            .collect();
        let batch = BatchFix::new(
            "Dọn rác".into(),
            "dọn",
            fixes
                .into_iter()
                .map(|f| (f.item().name.clone(), Box::new(f) as Box<dyn Fix>))
                .collect(),
        );
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(
            batch.execute(&mut |_| {}, &cancel).unwrap_err(),
            Error::Cancelled
        );
        assert!(
            dir.0.join("rac-a").join("1.tmp").exists(),
            "đã dừng thì không xóa"
        );
    }

    #[test]
    fn safe_mode_blocks_junk_clean() {
        let dir = TempDir::new("junk-safe");
        let st = state(&dir);
        let bin = Arc::new(FakeBin::default());
        let (token, _) = scan(&st, &dir, &bin);
        st.settings.set_safe_mode(true);
        let p = preview_junk_clean(&st, bin.clone(), token, &["a".into()]).unwrap();
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(outcome(&sink, id).0, "blocked");
        assert!(dir.0.join("rac-a").join("1.tmp").exists());
    }

    #[test]
    fn scan_results_are_typed_and_limited() {
        let store = ScanStore::new();
        let first = store.reserve();
        store.put(first, ScanData::Junk(Vec::new()));
        for _ in 0..MAX_SCANS {
            let t = store.reserve();
            store.put(t, ScanData::Junk(Vec::new()));
        }
        assert_eq!(store.len(), MAX_SCANS);
        assert!(store.get(first).is_none(), "bỏ kết quả cũ nhất");

        // Mã quét rác không dùng được cho việc chuyển file trùng / sắp xếp.
        let dir = TempDir::new("scan-typed");
        let st = state(&dir);
        let t = st.scans.reserve();
        st.scans.put(t, ScanData::Junk(Vec::new()));
        assert_eq!(
            preview_duplicate_move(&st, t, false),
            Err(SCAN_EXPIRED.to_string())
        );
        assert_eq!(preview_organize(&st, t), Err(SCAN_EXPIRED.to_string()));
    }

    #[test]
    fn folder_tools_refuse_bad_paths_before_scanning() {
        let dir = TempDir::new("bad-paths");
        let st = state(&dir);
        let sink = RecordingSink::new();
        for bad in [
            "",
            "C:\\",
            "C:\\Windows",
            "\\\\may-khac\\chia-se",
            "khong-phai-duong-dan",
        ] {
            assert!(
                start_duplicate_scan(&st, sink.clone(), bad).is_err(),
                "{bad}"
            );
            assert!(
                start_organize_plan(&st, sink.clone(), bad).is_err(),
                "{bad}"
            );
            assert!(move_code_for(bad).is_err(), "{bad}");
        }
        let long = "a".repeat(MAX_TEXT + 1);
        assert!(start_duplicate_scan(&st, sink.clone(), &long).is_err());
        assert_eq!(st.jobs.running_count(), 0, "không chạy việc quét nào");
        assert!(st.scans.is_empty());
    }

    #[test]
    fn stubborn_wrong_code_builds_nothing() {
        let dir = TempDir::new("stub-code");
        let st = state(&dir);
        let r = preview_built(&st, "C:\\x", "SAI", |_, code| {
            pctool_core::cleanup::EmptyTrashFix::new(code)
        });
        assert!(r.unwrap_err().contains("XOA THUNG"));
        assert!(st.pending.is_empty());
        let r = preview_built(&st, "C:\\x", &"x".repeat(MAX_TEXT + 1), |_, code| {
            pctool_core::cleanup::EmptyTrashFix::new(code)
        });
        assert!(r.is_err());
        // Mã đúng (có dấu cách thừa hai đầu) thì dựng được.
        let p = preview_built(&st, "", "  XOA THUNG ", |_, code| {
            pctool_core::cleanup::EmptyTrashFix::new(code)
        })
        .unwrap();
        assert!(!p.actions.is_empty());
    }

    /// Luồng thật trên Windows: quét trùng → chuyển (chạy thử rồi thật) → file thừa nằm trong `_PCTool_`.
    #[cfg(windows)]
    #[test]
    fn duplicates_scan_then_move_on_windows() {
        let dir = TempDir::new("dup-real");
        let root = dir.0.join("tai-ve");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.bin"), vec![7u8; 4096]).unwrap();
        std::fs::write(root.join("b.bin"), vec![7u8; 4096]).unwrap();
        std::fs::write(root.join("c.bin"), vec![8u8; 4096]).unwrap();
        let st = state(&dir);
        let sink = RecordingSink::new();
        let id = start_duplicate_scan(&st, sink.clone(), &root.display().to_string()).unwrap();
        let d = done_data(&sink, id);
        assert_eq!(d["totalGroups"], 1);
        assert_eq!(d["totalExtras"], 1);
        let token = d["token"].as_u64().unwrap();

        let p = preview_duplicate_move(&st, token, false).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(outcome(&sink, id).0, "simulated");
        assert!(root.join("a.bin").exists() && root.join("b.bin").exists());

        let p = preview_duplicate_move(&st, token, false).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, msg) = outcome(&sink, id);
        assert_eq!(o, "succeeded", "{msg}");
        let left = [root.join("a.bin").exists(), root.join("b.bin").exists()];
        assert_eq!(left.iter().filter(|x| **x).count(), 1, "giữ lại đúng 1 bản");
        assert!(root.join("c.bin").exists());
        let moved = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(cleanup::FOLDER_PREFIX)
            });
        assert!(moved, "file thừa nằm trong thư mục _PCTool_");
    }

    /// Thùng rác giả: ghi lại file nào bị đưa vào, rồi xóa nó.
    #[cfg(windows)]
    struct FakeTrash(std::sync::Mutex<Vec<std::path::PathBuf>>);
    #[cfg(windows)]
    impl Trasher for FakeTrash {
        fn to_recycle_bin(&self, path: &Path) -> Result<(), String> {
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
            self.0.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }
    }

    /// Quét trùng → "Xóa file trùng, giữ bản mới nhất" (vào Thùng rác giả).
    #[cfg(windows)]
    #[test]
    fn duplicates_trash_keeps_newest_on_windows() {
        let dir = TempDir::new("dup-trash");
        let root = dir.0.join("tai-ve");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.bin"), vec![7u8; 4096]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(root.join("b.bin"), vec![7u8; 4096]).unwrap();
        let st = state(&dir);
        let sink = RecordingSink::new();
        let id = start_duplicate_scan(&st, sink.clone(), &root.display().to_string()).unwrap();
        let d = done_data(&sink, id);
        let g = &d["groups"][0];
        let newest = g["files"][g["newest"].as_u64().unwrap() as usize]
            .as_str()
            .unwrap()
            .to_string();
        assert!(newest.ends_with("b.bin"), "{newest}");
        let token = d["token"].as_u64().unwrap();
        let trash = Arc::new(FakeTrash(std::sync::Mutex::new(Vec::new())));

        assert!(preview_duplicate_trash(&st, token + 99, true, trash.clone()).is_err());
        let p = preview_duplicate_trash(&st, token, true, trash.clone()).unwrap();
        assert!(p.actions[0].contains("mới nhất"));
        st.settings.set_safe_mode(true);
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(outcome(&sink, id).0, "blocked");
        st.settings.set_safe_mode(false);
        let p = preview_duplicate_trash(&st, token, true, trash.clone()).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, msg) = outcome(&sink, id);
        assert_eq!(o, "succeeded", "{msg}");
        assert!(root.join("b.bin").exists(), "giữ bản mới nhất");
        assert!(!root.join("a.bin").exists());
        assert_eq!(trash.0.lock().unwrap().len(), 1);
    }

    /// Luồng thật trên Windows: gợi ý sắp xếp → sắp xếp.
    #[cfg(windows)]
    #[test]
    fn organize_plan_then_move_on_windows() {
        let dir = TempDir::new("org-real");
        let root = dir.0.join("lon-xon");
        std::fs::create_dir_all(&root).unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        for name in ["anh.jpg", "tai-lieu.pdf", "khac.xyz"] {
            let f = std::fs::File::create(root.join(name)).unwrap();
            f.set_modified(old).unwrap();
        }
        let st = state(&dir);
        let sink = RecordingSink::new();
        let id = start_organize_plan(&st, sink.clone(), &root.display().to_string()).unwrap();
        let d = done_data(&sink, id);
        assert_eq!(d["total"], 2, "file loại Khác không chuyển: {d}");
        let token = d["token"].as_u64().unwrap();
        let p = preview_organize(&st, token).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, msg) = outcome(&sink, id);
        assert_eq!(o, "succeeded", "{msg}");
        assert!(root.join("Ảnh").join("anh.jpg").exists());
        assert!(root.join("Tài liệu").join("tai-lieu.pdf").exists());
        assert!(root.join("khac.xyz").exists());
    }
}
