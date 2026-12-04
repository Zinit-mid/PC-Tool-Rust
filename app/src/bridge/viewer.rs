//! Thẻ "Xem file": mở PDF (hoặc Word / Excel / PowerPoint: nhờ Office chuyển sang PDF tạm),
//! hiện từng trang thành ảnh, lưu ảnh trang.
//!
//! Đường dẫn đến từ hộp chọn của Windows; Rust kiểm tra lại rồi NHỚ file đang xem kèm một mã.
//! Các lệnh sau (dựng trang, lưu ảnh, mở bằng ứng dụng khác) chỉ gửi mã, không gửi đường dẫn.
//! Xem chỉ đọc; lưu ảnh là cách sửa qua hộp xác nhận + FixExecutor (luôn tạo file MỚI).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use pctool_core::framework::{CancelToken, Error, Fix, FixResult};
use pctool_core::ocr::pdfium::load_verified;
use pctool_core::office::{self, Converted, OfficeApp};
use pctool_core::pdftools::ops::check_pdf;
use pctool_core::pdftools::view::{
    self, DocInfo, ImageTarget, MAX_SAVE_ALL, PageImage, SavedImages,
};
use serde::Serialize;

use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::video::{MAX_TEXT, MakesFile, recorded};
use super::{AppState, lock};

/// Những gì thẻ cần từ máy. Bản thật: [`RealViewer`] (PDFium); test dùng bản giả.
pub trait ViewerServices: Send + Sync {
    fn info(&self, path: &Path) -> Result<DocInfo, String>;
    fn render(&self, path: &Path, index: usize, width: u32) -> Result<PageImage, String>;
    /// Nhờ Office chuyển file sang PDF tạm.
    fn convert_office(
        &self,
        path: &Path,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Converted, Error>;
    fn save_images(
        &self,
        path: &Path,
        name_from: &Path,
        target: ImageTarget,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<SavedImages, Error>;
}

pub struct RealViewer;

impl ViewerServices for RealViewer {
    fn info(&self, path: &Path) -> Result<DocInfo, String> {
        view::doc_info(load_verified()?, path)
    }
    fn render(&self, path: &Path, index: usize, width: u32) -> Result<PageImage, String> {
        view::render_page(load_verified()?, path, index, width)
    }
    fn convert_office(
        &self,
        path: &Path,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Converted, Error> {
        office::convert_for_view(
            path,
            &office::temp_root(),
            &pctool_core::word::PowerShellWordRunner,
            cancel,
            progress,
        )
    }
    fn save_images(
        &self,
        path: &Path,
        name_from: &Path,
        target: ImageTarget,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<SavedImages, Error> {
        view::save_images(
            load_verified().map_err(Error::other)?,
            path,
            name_from,
            target,
            cancel,
            progress,
        )
    }
}

/// File đang xem (Rust nhớ).
#[derive(Debug, Clone, PartialEq)]
pub struct ViewedFile {
    pub id: u64,
    /// File PDF để dựng trang (file người dùng mở, hoặc PDF tạm của file Office).
    pub pdf: PathBuf,
    /// File người dùng mở.
    pub original: PathBuf,
    pub pages: usize,
    /// PDF tạm của file Office (xóa khi mở file khác).
    pub temp: Option<Converted>,
}

/// Chỗ nhớ file đang xem, dùng chung trong [`AppState`].
#[derive(Default)]
pub struct ViewerState {
    next: AtomicU64,
    current: Mutex<Option<ViewedFile>>,
}

impl ViewerState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Nhớ file mới; xóa PDF tạm của file trước (nếu có).
    fn remember(&self, original: PathBuf, temp: Option<Converted>, pages: usize) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let pdf = temp
            .as_ref()
            .map_or_else(|| original.clone(), |c| c.pdf.clone());
        let old = lock(&self.current).replace(ViewedFile {
            id,
            pdf,
            original,
            pages,
            temp,
        });
        if let Some(t) = old.and_then(|o| o.temp) {
            t.remove();
        }
        id
    }

    /// File đang xem đúng mã `id` (giao diện cũ gửi mã cũ thì báo lỗi).
    pub fn get(&self, id: u64) -> Result<ViewedFile, String> {
        lock(&self.current)
            .clone()
            .filter(|f| f.id == id)
            .ok_or_else(|| "File đang xem đã đổi hoặc đã đóng. Hãy mở lại.".to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedView {
    /// Mã file đang xem, gửi kèm các lệnh sau.
    pub id: u64,
    pub name: String,
    pub pages: usize,
    /// Cao / rộng từng trang (đã tính xoay).
    pub ratios: Vec<f32>,
    /// Tên chương trình Office đã chuyển file (trống với file PDF).
    pub office: Option<String>,
}

/// Đuôi file mở được ở thẻ Xem file: PDF + Word / Excel / PowerPoint.
pub fn view_extensions() -> Vec<&'static str> {
    let mut v = vec![".pdf"];
    v.extend(office::all_extensions());
    v
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Nút "Mở file...": đọc số trang (việc chỉ đọc) rồi nhớ file.
pub fn start_open(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn ViewerServices>,
    path: &str,
) -> Result<u64, String> {
    if path.len() > MAX_TEXT {
        return Err("Đường dẫn quá dài.".into());
    }
    let p = PathBuf::from(path);
    let app = OfficeApp::for_path(&p);
    let bad = match app {
        Some(_) => office::check_office(&p),
        None => check_pdf(&p).map(|e| {
            if p.is_file() && !e.contains("quá lớn") && !e.contains("mạng") {
                "Chỉ mở được file PDF, Word, Excel, PowerPoint.".to_string()
            } else {
                e
            }
        }),
    };
    if let Some(e) = bad {
        return Err(e);
    }
    let viewer = Arc::clone(&state.viewer);
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Mở file xem",
        move |progress, cancel| {
            let r = (|| {
                let temp = match app {
                    Some(_) => Some(svc.convert_office(&p, cancel, progress)?),
                    None => None,
                };
                progress("Đang mở file...");
                let pdf = temp.as_ref().map_or(p.as_path(), |c| c.pdf.as_path());
                let info = match svc.info(pdf) {
                    Ok(i) => i,
                    Err(e) => {
                        if let Some(t) = &temp {
                            t.remove();
                        }
                        return Err(Error::Other(e));
                    }
                };
                Ok(OpenedView {
                    name: file_name(&p),
                    pages: info.pages,
                    ratios: info.ratios,
                    office: temp.as_ref().map(|c| c.app.name().to_string()),
                    id: viewer.remember(p.clone(), temp, info.pages),
                })
            })();
            read_output(r, "Đã mở file.")
        },
    )
}

/// Ảnh một trang (số trang đếm từ 1) rộng khoảng `width` điểm ảnh, dạng `data:image/bmp;base64,...`.
/// Chạy lâu cỡ vài trăm mili giây: nơi gọi phải chạy ngoài luồng giao diện.
pub fn render_page(
    viewer: &ViewerState,
    svc: &dyn ViewerServices,
    id: u64,
    page: usize,
    width: u32,
) -> Result<String, String> {
    let f = viewer.get(id)?;
    if page < 1 || page > f.pages {
        return Err(format!(
            "Không có trang {page} (file có {} trang).",
            f.pages
        ));
    }
    let img = svc.render(&f.pdf, page - 1, width)?;
    Ok(view::bmp_data_url(&img))
}

/// File vừa chọn mà KHÔNG mở được trong app (ví dụ máy chưa có Office): nút "Mở bằng ứng dụng
/// khác". Chỉ nhận file PDF / Word / Excel / PowerPoint có thật (không nhận file chạy được).
pub fn openable_path(path: &str) -> Result<PathBuf, String> {
    if path.len() > MAX_TEXT {
        return Err("Đường dẫn quá dài.".into());
    }
    let p = PathBuf::from(path);
    if let Some(e) = pctool_core::ocr::input::check_input_with(Some(&p), &view_extensions()) {
        return Err(e);
    }
    Ok(p)
}

/// File đang xem, cho nút "Mở bằng ứng dụng khác".
pub fn viewed_path(state: &AppState, id: u64) -> Result<PathBuf, String> {
    let f = state.viewer.get(id)?;
    if f.original.is_file() {
        Ok(f.original)
    } else {
        Err("Không thấy file nữa (đã bị xóa hoặc đổi tên).".into())
    }
}

/// Lưu ảnh trang (một trang hoặc mọi trang) cạnh file người dùng mở.
pub struct SaveImagesFix {
    svc: Arc<dyn ViewerServices>,
    /// PDF để dựng trang.
    pdf: PathBuf,
    /// File người dùng mở (đặt tên + chỗ lưu ảnh).
    original: PathBuf,
    target: ImageTarget,
    created: Mutex<Option<PathBuf>>,
}

impl MakesFile for SaveImagesFix {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}

impl Fix for SaveImagesFix {
    fn title(&self) -> &str {
        match self.target {
            ImageTarget::OnePage(_) => "Lưu trang thành ảnh",
            ImageTarget::AllPages => "Lưu mọi trang thành ảnh",
        }
    }
    fn actions(&self) -> Vec<String> {
        let name = file_name(&self.original);
        let first = match self.target {
            ImageTarget::OnePage(i) => format!(
                "Lưu trang {} của {name} thành ảnh PNG MỚI (tên-trang-{}.png) cạnh file đó",
                i + 1,
                i + 1
            ),
            ImageTarget::AllPages => format!(
                "Lưu mọi trang của {name} thành ảnh PNG trong thư mục MỚI (tên-anh) cạnh file đó"
            ),
        };
        vec![
            first,
            "Ảnh PNG không nén nên khá nặng (khoảng 5 MB mỗi trang A4)".into(),
            "File gốc giữ nguyên; không ghi đè file nào; lỗi hay bấm Dừng thì xóa ảnh làm dở"
                .into(),
        ]
    }
    fn requires_restore_point(&self) -> bool {
        false
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let r = self
            .svc
            .save_images(&self.pdf, &self.original, self.target, cancel, progress)?;
        *lock(&self.created) = r.files.first().cloned();
        Ok(FixResult::succeeded(r.summary()))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(lock(&self.created).as_ref().is_some_and(|p| p.is_file()))
    }
}

/// Nút "Lưu trang này thành ảnh" (`page` = số trang, từ 1) / "Lưu mọi trang" (`page` = None).
pub fn preview_save(
    state: &AppState,
    svc: Arc<dyn ViewerServices>,
    id: u64,
    page: Option<usize>,
) -> Result<FixPreview, String> {
    let f = state.viewer.get(id)?;
    let target = match page {
        Some(p) if p >= 1 && p <= f.pages => ImageTarget::OnePage(p - 1),
        Some(p) => return Err(format!("Không có trang {p} (file có {} trang).", f.pages)),
        None if f.pages > MAX_SAVE_ALL => {
            return Err(format!(
                "File có {} trang, quá {MAX_SAVE_ALL} trang. Hãy lưu từng trang, hoặc tách PDF trước.",
                f.pages
            ));
        }
        None => ImageTarget::AllPages,
    };
    let fix = SaveImagesFix {
        svc,
        pdf: f.pdf,
        original: f.original,
        target,
        created: Mutex::new(None),
    };
    Ok(fixes::preview(state, recorded(state, fix)))
}

#[cfg(test)]
mod tests {
    use pctool_core::framework::SettingsService;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use crate::bridge::video::last_output_folder;

    /// PDFium giả: file "N-trang.pdf" có N trang; "hong.pdf" lỗi. Ảnh 2x1 điểm.
    struct FakeViewer;

    impl ViewerServices for FakeViewer {
        fn info(&self, path: &Path) -> Result<DocInfo, String> {
            let name = file_name(path);
            if name.contains("hong") {
                return Err("File PDF hỏng hoặc không phải PDF.".into());
            }
            let n: usize = name.split('-').next().unwrap().parse().unwrap_or(1);
            Ok(DocInfo {
                pages: n,
                ratios: vec![1.414; n],
            })
        }
        fn render(&self, _path: &Path, _index: usize, width: u32) -> Result<PageImage, String> {
            assert_eq!(width, 800);
            Ok(PageImage {
                width: 2,
                height: 1,
                rgb: vec![0; 6],
            })
        }
        fn convert_office(
            &self,
            path: &Path,
            cancel: &CancelToken,
            _progress: &mut dyn FnMut(&str),
        ) -> Result<Converted, Error> {
            let root = path.parent().unwrap().join("xem-tam");
            if file_name(path).contains("dung") {
                cancel.cancel();
                return Err(Error::Cancelled);
            }
            if file_name(path).contains("khong-office") {
                return Err(Error::other("Máy chưa cài Microsoft Excel."));
            }
            // Bản giả: PDF tạm tên "<số trang>-trang.pdf" để `info` đếm được trang.
            let dir = root.join(format!("{}", file_name(path).len()));
            std::fs::create_dir_all(&dir).unwrap();
            let pdf = dir.join("4-trang.pdf");
            std::fs::write(&pdf, b"%PDF").unwrap();
            Ok(Converted {
                app: OfficeApp::for_path(path).unwrap(),
                dir,
                pdf,
            })
        }
        fn save_images(
            &self,
            _pdf: &Path,
            path: &Path,
            _target: ImageTarget,
            _cancel: &CancelToken,
            _progress: &mut dyn FnMut(&str),
        ) -> Result<SavedImages, Error> {
            let out = path.with_extension("png");
            std::fs::write(&out, b"png").unwrap();
            Ok(SavedImages {
                files: vec![out],
                folder: None,
            })
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    fn file(dir: &Path, name: &str) -> String {
        let p = dir.join(name);
        std::fs::write(&p, b"%PDF").unwrap();
        p.to_string_lossy().into_owned()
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

    fn open(st: &AppState, path: &str) -> (&'static str, String, Option<serde_json::Value>) {
        let sink = RecordingSink::new();
        let id = start_open(st, sink.clone(), Arc::new(FakeViewer), path).unwrap();
        last(&sink, id)
    }

    #[test]
    fn open_render_and_stale_id() {
        let dir = TempDir::new("viewer-open");
        let st = state(&dir);
        let (o, _, d) = open(&st, &file(&dir.0, "3-trang.pdf"));
        assert_eq!(o, "succeeded");
        let d = d.unwrap();
        assert_eq!(d["pages"], 3);
        assert_eq!(d["name"], "3-trang.pdf");
        let id = d["id"].as_u64().unwrap();
        let url = render_page(&st.viewer, &FakeViewer, id, 3, 800).unwrap();
        assert!(url.starts_with("data:image/bmp;base64,"));
        assert!(render_page(&st.viewer, &FakeViewer, id, 0, 800).is_err());
        assert!(render_page(&st.viewer, &FakeViewer, id, 4, 800).is_err());
        assert!(viewed_path(&st, id).unwrap().ends_with("3-trang.pdf"));

        // Mở file khác: mã cũ hết hiệu lực.
        let (_, _, d2) = open(&st, &file(&dir.0, "2-trang.pdf"));
        let id2 = d2.unwrap()["id"].as_u64().unwrap();
        assert_ne!(id, id2);
        assert!(render_page(&st.viewer, &FakeViewer, id, 1, 800).is_err());
        assert!(viewed_path(&st, id).is_err());
        assert!(render_page(&st.viewer, &FakeViewer, id2, 2, 800).is_ok());
    }

    #[test]
    fn open_refuses_bad_files() {
        let dir = TempDir::new("viewer-bad");
        let st = state(&dir);
        let sink = RecordingSink::new();
        let svc: Arc<dyn ViewerServices> = Arc::new(FakeViewer);
        assert!(start_open(&st, sink.clone(), svc.clone(), "").is_err());
        let txt = dir.0.join("a.txt");
        std::fs::write(&txt, b"x").unwrap();
        assert!(start_open(&st, sink.clone(), svc.clone(), txt.to_str().unwrap()).is_err());
        assert!(start_open(&st, sink, svc, &"a".repeat(3000)).is_err());
        let (o, m, _) = open(&st, &file(&dir.0, "hong.pdf"));
        assert_eq!(o, "failed");
        assert!(m.contains("hỏng"));
        assert!(render_page(&st.viewer, &FakeViewer, 1, 1, 800).is_err());
    }

    #[test]
    fn save_images_goes_through_confirm() {
        let dir = TempDir::new("viewer-save");
        let st = state(&dir);
        let (_, _, d) = open(&st, &file(&dir.0, "2-trang.pdf"));
        let id = d.unwrap()["id"].as_u64().unwrap();
        let svc: Arc<dyn ViewerServices> = Arc::new(FakeViewer);
        assert!(preview_save(&st, svc.clone(), id, Some(3)).is_err());
        assert!(preview_save(&st, svc.clone(), id + 1, Some(1)).is_err());
        let pv = preview_save(&st, svc.clone(), id, Some(2)).unwrap();
        assert_eq!(pv.title, "Lưu trang thành ảnh");
        assert!(pv.actions[0].contains("trang 2"));
        let pv_all = preview_save(&st, svc.clone(), id, None).unwrap();
        assert_eq!(pv_all.title, "Lưu mọi trang thành ảnh");
        let sink = RecordingSink::new();
        let job = fixes::confirm(&st, sink.clone(), pv.token, false).unwrap();
        let (o, m, _) = last(&sink, job);
        assert_eq!(o, "succeeded", "{m}");
        assert!(dir.0.join("2-trang.png").is_file());
        assert_eq!(
            last_output_folder(&st).unwrap(),
            std::path::absolute(&dir.0).unwrap_or(dir.0.clone())
        );

        // File quá nhiều trang: không cho lưu mọi trang.
        let (_, _, d) = open(&st, &file(&dir.0, "201-trang.pdf"));
        let big = d.unwrap()["id"].as_u64().unwrap();
        assert!(preview_save(&st, svc, big, None).is_err());
    }
    #[test]
    fn office_files_open_through_temp_pdf() {
        let dir = TempDir::new("viewer-office");
        let st = state(&dir);
        let x = dir.0.join("Bảng lương.xlsx");
        std::fs::write(&x, b"PK").unwrap();
        let (o, m, d) = open(&st, x.to_str().unwrap());
        assert_eq!(o, "succeeded", "{m}");
        let d = d.unwrap();
        assert_eq!(d["office"], "Microsoft Excel");
        assert_eq!(d["pages"], 4);
        assert_eq!(d["name"], "Bảng lương.xlsx");
        let id = d["id"].as_u64().unwrap();
        let f = st.viewer.get(id).unwrap();
        assert!(f.pdf.starts_with(dir.0.join("xem-tam")));
        assert_eq!(
            viewed_path(&st, id).unwrap(),
            x,
            "mở bằng app khác: file gốc"
        );
        let pv = preview_save(&st, Arc::new(FakeViewer), id, Some(1)).unwrap();
        assert!(pv.actions[0].contains("Bảng lương.xlsx"));

        // Mở file khác: PDF tạm cũ bị xóa.
        let tmp_dir = f.temp.clone().unwrap().dir;
        assert!(tmp_dir.is_dir());
        open(&st, &file(&dir.0, "1-trang.pdf"));
        assert!(!tmp_dir.exists());

        // Máy không có Office / bấm Dừng: báo lỗi, không nhớ gì mới.
        for (name, want) in [("khong-office.xlsx", "failed"), ("dung.docx", "cancelled")] {
            let p = dir.0.join(name);
            std::fs::write(&p, b"PK").unwrap();
            let (o, m, _) = open(&st, p.to_str().unwrap());
            assert_eq!(o, want, "{m}");
        }
        let txt = dir.0.join("a.txt");
        std::fs::write(&txt, b"x").unwrap();
        let e = start_open(
            &st,
            RecordingSink::new(),
            Arc::new(FakeViewer),
            txt.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(e.contains("Word, Excel, PowerPoint"), "{e}");
    }
    #[test]
    fn openable_path_only_accepts_documents() {
        let dir = TempDir::new("viewer-ext");
        let d = file(&dir.0, "a.docx");
        assert!(openable_path(&d).is_ok());
        let exe = file(&dir.0, "a.exe");
        assert!(openable_path(&exe).is_err());
        let bat = file(&dir.0, "a.docx.bat");
        assert!(openable_path(&bat).is_err());
        assert!(openable_path(dir.0.join("khong.pdf").to_str().unwrap()).is_err());
        assert!(openable_path(&"a".repeat(3000)).is_err());
    }
}
