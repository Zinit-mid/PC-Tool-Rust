//! Thẻ "Tách / Ghép PDF": đếm trang (chỉ đọc), ghép, lấy trang, tách mỗi trang một file, xoay.
//!
//! Đường dẫn đến từ hộp chọn của Windows; Rust kiểm tra lại ở lõi (`PdfJob::validate`).
//! Mỗi việc là một cách sửa đi qua hộp xác nhận + FixExecutor (Chạy thử, Chế độ an toàn,
//! nhật ký). Luôn tạo file MỚI, không sửa file gốc. File vừa tạo Rust nhớ cho nút "Mở thư mục".

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pctool_core::framework::{CancelToken, Error, Fix, FixResult};
use pctool_core::ocr::pdfium::load_verified;
use pctool_core::pdftools::ops::{MAX_INPUTS, merge_name};
use pctool_core::pdftools::{MergeItem, PdfJob, PdfOutcome};
use serde::{Deserialize, Serialize};

use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::video::{MAX_TEXT, MakesFile, recorded};
use super::{AppState, lock};

/// Những gì thẻ cần từ máy. Bản thật: [`RealPdfTools`] (PDFium); test dùng bản giả.
pub trait PdfToolServices: Send + Sync {
    fn page_count(&self, path: &Path) -> Result<usize, String>;
    fn run(
        &self,
        job: &PdfJob,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<PdfOutcome, Error>;
}

pub struct RealPdfTools;

impl PdfToolServices for RealPdfTools {
    fn page_count(&self, path: &Path) -> Result<usize, String> {
        pctool_core::pdftools::page_count(load_verified()?, path)
    }
    fn run(
        &self,
        job: &PdfJob,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<PdfOutcome, Error> {
        pctool_core::pdftools::run(
            load_verified().map_err(Error::other)?,
            job,
            cancel,
            progress,
        )
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn text(s: &str, what: &str) -> Result<(), String> {
    if s.len() > MAX_TEXT {
        Err(format!("{what} quá dài."))
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------- Đếm trang

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfoView {
    pub path: String,
    pub name: String,
    /// `None` khi không đọc được (xem `error`).
    pub pages: Option<usize>,
    pub error: Option<String>,
}

/// Đếm trang các file vừa chọn (chỉ đọc). File lỗi không làm hỏng cả việc: ghi lỗi vào hàng đó.
pub fn start_page_counts(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn PdfToolServices>,
    paths: Vec<String>,
) -> Result<u64, String> {
    if paths.is_empty() {
        return Err("Chưa chọn file.".into());
    }
    if paths.len() > MAX_INPUTS {
        return Err(format!("Tối đa {MAX_INPUTS} file mỗi lần."));
    }
    for p in &paths {
        text(p, "Đường dẫn")?;
    }
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đếm trang PDF",
        move |progress, cancel| {
            let mut out = Vec::with_capacity(paths.len());
            for (i, p) in paths.iter().enumerate() {
                if cancel.is_cancelled() {
                    return FixResult::cancelled("Đã dừng theo yêu cầu.").into();
                }
                progress(&format!("Đang đọc file {}/{}...", i + 1, paths.len()));
                let path = PathBuf::from(p);
                let r = svc.page_count(&path);
                out.push(FileInfoView {
                    path: p.clone(),
                    name: file_name(&path),
                    pages: r.as_ref().ok().copied(),
                    error: r.err(),
                });
            }
            read_output(Ok(out), "Đã đọc số trang.")
        },
    )
}

// ---------------------------------------------------------------- Việc tách / ghép

/// Một file trong danh sách ghép (giao diện gửi).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeFileForm {
    pub duong_dan: String,
    #[serde(default)]
    pub trang: String,
}

/// Việc giao diện yêu cầu. `kieu`: `ghep` / `lay` / `tach` / `xoay`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfToolForm {
    pub kieu: String,
    #[serde(default)]
    pub ma_word: Option<u64>,
    #[serde(default)]
    pub docx: bool,
    /// File đưa vào (lấy / tách / xoay).
    #[serde(default)]
    pub duong_dan: String,
    /// Danh sách ghép, theo thứ tự.
    #[serde(default)]
    pub cac_file: Vec<MergeFileForm>,
    /// Trang chọn (lấy / xoay). Trống = tất cả.
    #[serde(default)]
    pub trang: String,
    /// Góc xoay: 90 / 180 / 270.
    #[serde(default)]
    pub goc: u16,
    /// Thư mục lưu. Trống = cạnh file (đầu tiên).
    #[serde(default)]
    pub thu_muc: String,
    /// Tên file ghép. Trống = "PDF-ghep".
    #[serde(default)]
    pub ten: String,
}

fn out_dir(first: &Path, chosen: &str) -> Result<PathBuf, String> {
    text(chosen, "Đường dẫn thư mục lưu")?;
    if chosen.trim().is_empty() {
        std::path::absolute(first)
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .ok_or_else(|| "Không biết thư mục của file gốc.".to_string())
    } else {
        Ok(PathBuf::from(chosen))
    }
}

/// Đổi yêu cầu của giao diện thành việc của lõi và kiểm tra (không mở PDF).
pub fn job_from(form: &PdfToolForm) -> Result<PdfJob, String> {
    text(&form.duong_dan, "Đường dẫn")?;
    text(&form.trang, "Danh sách trang")?;
    text(&form.ten, "Tên file")?;
    let input = PathBuf::from(&form.duong_dan);
    let job = match form.kieu.as_str() {
        "ghep" => {
            if form.cac_file.len() > MAX_INPUTS {
                return Err(format!("Tối đa {MAX_INPUTS} file mỗi lần ghép."));
            }
            let mut items = Vec::with_capacity(form.cac_file.len());
            for f in &form.cac_file {
                text(&f.duong_dan, "Đường dẫn")?;
                text(&f.trang, "Danh sách trang")?;
                items.push(MergeItem {
                    path: PathBuf::from(&f.duong_dan),
                    pages: f.trang.clone(),
                });
            }
            let first = items
                .first()
                .map(|i| i.path.clone())
                .ok_or_else(|| "Chưa thêm file nào để ghép.".to_string())?;
            PdfJob::Merge {
                out_dir: out_dir(&first, &form.thu_muc)?,
                items,
                name: form.ten.clone(),
            }
        }
        "lay" => PdfJob::Extract {
            out_dir: out_dir(&input, &form.thu_muc)?,
            input,
            pages: form.trang.clone(),
        },
        "tach" => PdfJob::SplitEach {
            pages: form.trang.clone(),
            out_dir: out_dir(&input, &form.thu_muc)?,
            input,
        },
        "xoay" => PdfJob::Rotate {
            out_dir: out_dir(&input, &form.thu_muc)?,
            input,
            degrees: form.goc,
            pages: form.trang.clone(),
        },
        _ => return Err("Việc không hợp lệ.".into()),
    };
    job.validate()?;
    Ok(job)
}

fn pages_text(spec: &str) -> String {
    if spec.trim().is_empty() {
        "tất cả các trang".into()
    } else {
        format!("trang {}", spec.trim())
    }
}

/// Một việc tách / ghép / xoay. Xong thì nhớ file đầu tiên đã tạo (cho nút "Mở thư mục").
pub struct PdfToolFix {
    svc: Arc<dyn PdfToolServices>,
    job: PdfJob,
    created: Mutex<Option<PathBuf>>,
}

impl MakesFile for PdfToolFix {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}

impl Fix for PdfToolFix {
    fn title(&self) -> &str {
        self.job.title()
    }
    fn actions(&self) -> Vec<String> {
        let dir = self.job.out_dir().display().to_string();
        let mut v = match &self.job {
            PdfJob::Merge { items, name, .. } => {
                let mut v = vec![format!(
                    "Ghép {} file theo đúng thứ tự trong danh sách thành file MỚI \"{}.pdf\" trong thư mục: {dir}",
                    items.len(),
                    merge_name(name).unwrap_or_default()
                )];
                for (i, it) in items.iter().enumerate().take(20) {
                    v.push(format!(
                        "{}. {}: {}",
                        i + 1,
                        file_name(&it.path),
                        pages_text(&it.pages)
                    ));
                }
                if items.len() > 20 {
                    v.push(format!("... và {} file nữa", items.len() - 20));
                }
                v.push("File mới không giữ mục lục (bookmark) của file gốc; chữ ký số (nếu có) không còn hiệu lực".into());
                v
            }
            PdfJob::Extract { input, pages, .. } => vec![format!(
                "Lấy {} của {} thành MỘT file mới (tên-trang-chon.pdf) trong thư mục: {dir}",
                pages_text(pages),
                file_name(input)
            )],
            PdfJob::SplitEach { input, pages, .. } => vec![format!(
                "Tách {} của {} thành từng trang, mỗi trang một file PDF, trong thư mục MỚI (tên-tach) đặt ở: {dir}",
                pages_text(pages),
                file_name(input)
            )],
            PdfJob::Rotate {
                input,
                degrees,
                pages,
                ..
            } => vec![format!(
                "Xoay {} của {} thêm {degrees} độ (theo chiều kim đồng hồ), lưu thành file mới (tên-xoay.pdf, đủ mọi trang) trong thư mục: {dir}",
                pages_text(pages),
                file_name(input)
            )],
        };
        v.push("File gốc giữ nguyên; không ghi đè file nào (trùng tên thì thêm \"(2)\")".into());
        v.push("Lưu xong mở lại đếm số trang; sai, lỗi hay bấm Dừng thì xóa file làm dở".into());
        v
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
        let r = self.svc.run(&self.job, cancel, progress)?;
        *lock(&self.created) = r.outputs.first().cloned();
        Ok(FixResult::succeeded(r.summary()))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(lock(&self.created).as_ref().is_some_and(|p| p.is_file()))
    }
}

struct WordFix {
    job: pctool_core::word::job::SplitWord,
    outputs: Mutex<Vec<PathBuf>>,
}

impl MakesFile for WordFix {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.outputs).first().cloned()
    }
}

impl Fix for WordFix {
    fn title(&self) -> &str {
        "Tách trang Word"
    }

    fn actions(&self) -> Vec<String> {
        let mode = if self.job.each {
            "mỗi trang một file"
        } else {
            "một file"
        };
        vec![
            format!("{} · {} → {mode} DOCX tại {}", file_name(&self.job.input),
                pages_text(&self.job.spec), self.job.dir.display()),
            "Dùng Microsoft Word, giữ nguyên bản gốc. Bảng, hình nổi, đầu và chân trang có thể thay đổi hoặc bị thiếu. Chọn PDF để giữ bố cục.".into(),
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
        progress("Đang tách các trang bằng Microsoft Word…");
        let files = self
            .job
            .run(&pctool_core::word::PowerShellWordRunner, cancel)?;
        let count = files.len();
        *lock(&self.outputs) = files;
        Ok(FixResult::succeeded(format!(
            "Đã lưu {count} file DOCX tại {}",
            self.job.dir.display()
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        let files = lock(&self.outputs);
        Ok(!files.is_empty() && files.iter().all(|p| p.is_file()))
    }
}

/// Nút "Ghép" / "Lấy trang" / "Tách" / "Xoay": dựng việc, trả về hộp xác nhận.
pub fn preview(
    state: &AppState,
    svc: Arc<dyn PdfToolServices>,
    form: &PdfToolForm,
) -> Result<FixPreview, String> {
    let mut resolved;
    let form = if let Some(id) = form.ma_word {
        let view = state.viewer.get(id)?;
        let ext = view
            .original
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "doc" | "docx" | "docm" | "rtf")
            || !matches!(form.kieu.as_str(), "lay" | "tach")
            || form.thu_muc.trim().is_empty()
        {
            return Err("Cần mở tài liệu Word và chọn thư mục lưu.".into());
        }
        if form.docx {
            let job = pctool_core::word::job::SplitWord {
                input: view.original,
                dir: PathBuf::from(&form.thu_muc),
                total: view.pages,
                spec: form.trang.clone(),
                each: form.kieu == "tach",
            };
            job.validate()?;
            let fix = WordFix {
                job,
                outputs: Mutex::new(Vec::new()),
            };
            return Ok(fixes::preview(state, recorded(state, fix)));
        }
        resolved = form.clone();
        resolved.duong_dan = view.pdf.to_string_lossy().into_owned();
        &resolved
    } else {
        form
    };
    let job = job_from(form)?;
    let fix = PdfToolFix {
        svc,
        job,
        created: Mutex::new(None),
    };
    Ok(fixes::preview(state, recorded(state, fix)))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pctool_core::framework::SettingsService;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use crate::bridge::video::last_output_folder;

    /// PDFium giả: số trang = độ dài tên file (trừ đuôi); file tên có "hong" thì lỗi.
    /// Chạy việc thì ghi một file "ket-qua.pdf" vào thư mục lưu.
    struct FakeTools {
        runs: AtomicUsize,
        stop: bool,
    }

    impl FakeTools {
        fn new(stop: bool) -> Arc<Self> {
            Arc::new(Self {
                runs: AtomicUsize::new(0),
                stop,
            })
        }
    }

    impl PdfToolServices for FakeTools {
        fn page_count(&self, path: &Path) -> Result<usize, String> {
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            if stem.contains("hong") {
                Err(format!("\"{}\": File PDF hỏng.", file_name(path)))
            } else {
                Ok(stem.chars().count())
            }
        }
        fn run(
            &self,
            job: &PdfJob,
            cancel: &CancelToken,
            progress: &mut dyn FnMut(&str),
        ) -> Result<PdfOutcome, Error> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            progress("Đang làm...");
            if self.stop {
                cancel.cancel();
                return Err(Error::Cancelled);
            }
            let out = job.out_dir().join("ket-qua.pdf");
            std::fs::write(&out, b"%PDF").unwrap();
            Ok(PdfOutcome {
                outputs: vec![out],
                folder: None,
                total_pages: 3,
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

    fn form(kieu: &str, path: &str) -> PdfToolForm {
        PdfToolForm {
            kieu: kieu.into(),
            duong_dan: path.into(),
            goc: 90,
            ..Default::default()
        }
    }

    #[test]
    fn page_counts_report_each_file() {
        let dir = TempDir::new("pdft-count");
        let st = state(&dir);
        let svc = FakeTools::new(false);
        let sink = RecordingSink::new();
        let a = file(&dir.0, "abc.pdf");
        let b = file(&dir.0, "hong.pdf");
        let id = start_page_counts(&st, sink.clone(), svc.clone(), vec![a.clone(), b]).unwrap();
        let (o, _, d) = last(&sink, id);
        assert_eq!(o, "succeeded");
        let d = d.unwrap();
        assert_eq!(d[0]["pages"], 3);
        assert_eq!(d[0]["name"], "abc.pdf");
        assert!(d[1]["pages"].is_null());
        assert!(d[1]["error"].as_str().unwrap().contains("hỏng"));

        assert!(start_page_counts(&st, sink.clone(), svc.clone(), vec![]).is_err());
        let many = vec![a.clone(); MAX_INPUTS + 1];
        assert!(start_page_counts(&st, sink.clone(), svc.clone(), many).is_err());
        assert!(start_page_counts(&st, sink, svc, vec!["a".repeat(3000)]).is_err());
    }

    #[test]
    fn refuses_bad_forms() {
        let dir = TempDir::new("pdft-bad");
        let st = state(&dir);
        let svc = FakeTools::new(false);
        let a = file(&dir.0, "a.pdf");
        let txt = dir.0.join("a.txt");
        std::fs::write(&txt, b"x").unwrap();
        let p = |f: PdfToolForm| preview(&st, svc.clone(), &f);
        assert!(p(form("lung-tung", &a)).is_err());
        assert!(p(form("tach", txt.to_str().unwrap())).is_err(), "sai đuôi");
        assert!(p(form("tach", dir.0.join("khong.pdf").to_str().unwrap())).is_err());
        let mut f = form("xoay", &a);
        f.goc = 45;
        assert!(p(f).is_err());
        let mut f = form("tach", &a);
        f.thu_muc = dir.0.join("khong-co").to_string_lossy().into_owned();
        assert!(p(f).is_err());
        let mut f = form("ghep", "");
        assert!(p(f.clone()).is_err(), "chưa có file");
        f.cac_file = vec![MergeFileForm {
            duong_dan: a.clone(),
            trang: String::new(),
        }];
        assert!(p(f.clone()).is_err(), "1 file");
        f.cac_file.push(MergeFileForm {
            duong_dan: a.clone(),
            trang: "1".repeat(300),
        });
        assert!(p(f).is_err(), "danh sách trang quá dài");
        assert!(st.pending.is_empty());
        assert_eq!(svc.runs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn merge_dry_run_then_real_run_and_open_folder() {
        let dir = TempDir::new("pdft-merge");
        let st = state(&dir);
        let svc = FakeTools::new(false);
        let sink = RecordingSink::new();
        let a = file(&dir.0, "a.pdf");
        let b = file(&dir.0, "b.pdf");
        let out = dir.0.join("ra");
        std::fs::create_dir(&out).unwrap();
        let f = PdfToolForm {
            kieu: "ghep".into(),
            cac_file: vec![
                MergeFileForm {
                    duong_dan: a,
                    trang: "2-3".into(),
                },
                MergeFileForm {
                    duong_dan: b,
                    trang: String::new(),
                },
            ],
            thu_muc: out.to_string_lossy().into_owned(),
            ten: "Hồ sơ.pdf".into(),
            ..Default::default()
        };
        let pv = preview(&st, svc.clone(), &f).unwrap();
        assert_eq!(pv.title, "Ghép PDF");
        assert!(
            pv.actions.iter().any(|a| a.contains("\"Hồ sơ.pdf\"")),
            "{:?}",
            pv.actions
        );
        assert!(pv.actions.iter().any(|a| a.contains("a.pdf: trang 2-3")));
        assert!(
            pv.actions
                .iter()
                .any(|a| a.contains("b.pdf: tất cả các trang"))
        );
        assert!(pv.actions.iter().any(|a| a.contains("mục lục")));
        let id = fixes::confirm(&st, sink.clone(), pv.token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        assert_eq!(svc.runs.load(Ordering::SeqCst), 0, "chạy thử không làm gì");

        let pv = preview(&st, svc.clone(), &f).unwrap();
        let id = fixes::confirm(&st, sink.clone(), pv.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert!(out.join("ket-qua.pdf").is_file());
        assert_eq!(last_output_folder(&st).unwrap(), out);
    }

    #[test]
    fn single_file_jobs_default_beside_the_file() {
        let dir = TempDir::new("pdft-one");
        let st = state(&dir);
        let svc = FakeTools::new(false);
        let a = file(&dir.0, "a.pdf");
        for (kieu, title) in [
            ("lay", "Lấy trang PDF"),
            ("tach", "Tách PDF mỗi trang một file"),
            ("xoay", "Xoay trang PDF"),
        ] {
            let mut f = form(kieu, &a);
            f.trang = "1-2".into();
            let pv = preview(&st, svc.clone(), &f).unwrap();
            assert_eq!(pv.title, title);
            let dir_text = std::path::absolute(&dir.0).unwrap().display().to_string();
            assert!(
                pv.actions.iter().any(|x| x.contains(&dir_text)),
                "{kieu}: {:?}",
                pv.actions
            );
            assert!(pv.actions.iter().any(|x| x.contains("File gốc giữ nguyên")));
        }
    }

    #[test]
    fn stop_and_safe_mode() {
        let dir = TempDir::new("pdft-stop");
        let st = state(&dir);
        let sink = RecordingSink::new();
        let a = file(&dir.0, "a.pdf");

        let stop = FakeTools::new(true);
        let pv = preview(&st, stop.clone(), &form("tach", &a)).unwrap();
        let id = fixes::confirm(&st, sink.clone(), pv.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "cancelled");
        assert!(last_output_folder(&st).is_err());

        st.settings.set_safe_mode(true);
        let svc = FakeTools::new(false);
        let pv = preview(&st, svc.clone(), &form("tach", &a)).unwrap();
        let id = fixes::confirm(&st, sink.clone(), pv.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert_eq!(svc.runs.load(Ordering::SeqCst), 0);
    }
}
