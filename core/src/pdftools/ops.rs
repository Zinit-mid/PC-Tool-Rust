//! Tách, ghép, lấy trang, xoay trang PDF bằng PDFium. Viết lại từ `PdfOps` (C#, dùng PdfSharp).
//!
//! Luật an toàn (giống C#, thêm vài chỗ chặt hơn):
//! - KHÔNG BAO GIỜ sửa hay ghi đè file gốc. Mọi kết quả là file MỚI; trùng tên thì thêm "(2)".
//! - Ghi ra file tạm, mở lại đếm số trang, đúng mới đổi tên thành file kết quả. Sai, lỗi hay bấm
//!   Dừng thì xóa mọi file mà lần chạy này đã tạo (không để lại file dở).
//! - File có mật khẩu bị từ chối. Không chạy lệnh ngoài, không gửi dữ liệu đi đâu.
//! - Giới hạn: 500 MB mỗi file, 200 file mỗi lần ghép, 500 trang khi tách mỗi trang một file,
//!   10.000 trang mỗi file kết quả.
//!
//! Ghép PDF không giữ mục lục (bookmark) của file gốc; chữ ký số không còn hiệu lực ở file mới.

use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use super::pages;
use crate::framework::{CancelToken, Error};
use crate::ocr::input::check_input_with;
use crate::ocr::pdfium::open_error;
use crate::video::info::{full_path, unique_path};
use crate::word::input::check_output_dir_with;

pub const MAX_INPUTS: usize = 200;
/// "Mỗi trang một file" chỉ cho file tối đa chừng này trang (giống C#).
pub const MAX_SPLIT_PAGES: usize = 500;
pub const MAX_OUTPUT_PAGES: usize = 10_000;
/// Tên file người dùng gõ (ghép): dài hơn thì từ chối.
pub const MAX_NAME_CHARS: usize = 120;
/// Tên file ghép khi để trống.
pub const DEFAULT_MERGE_NAME: &str = "PDF-ghep";

const PDF: &[&str] = &[".pdf"];

/// Kiểm tra một file PDF người dùng chọn. `None` = dùng được.
pub fn check_pdf(path: &Path) -> Option<String> {
    check_input_with(Some(path), PDF)
}

/// Một file trong danh sách ghép, kèm trang cần lấy (trống = tất cả).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeItem {
    pub path: PathBuf,
    pub pages: String,
}

/// Một việc trên PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfJob {
    /// Ghép các trang chọn của nhiều file (theo thứ tự danh sách) thành một file `name.pdf`.
    Merge {
        items: Vec<MergeItem>,
        out_dir: PathBuf,
        name: String,
    },
    /// Lấy các trang chọn thành MỘT file mới `tên-trang-chon.pdf`.
    Extract {
        input: PathBuf,
        pages: String,
        out_dir: PathBuf,
    },
    /// Mỗi trang một file, trong thư mục mới `tên-tach`.
    SplitEach {
        input: PathBuf,
        out_dir: PathBuf,
        pages: String,
    },
    /// Xoay các trang chọn thêm 90 / 180 / 270 độ, ra file mới `tên-xoay.pdf` (đủ mọi trang).
    Rotate {
        input: PathBuf,
        degrees: u16,
        pages: String,
        out_dir: PathBuf,
    },
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Tên file ghép người dùng gõ: bỏ đuôi `.pdf` nếu có, trống thì dùng tên mặc định.
pub fn merge_name(name: &str) -> Result<String, String> {
    let t = name.trim();
    if t.chars().count() > MAX_NAME_CHARS {
        return Err("Tên file quá dài.".into());
    }
    if t.chars().any(char::is_control) {
        return Err("Tên file có ký tự lạ.".into());
    }
    let t = if t.to_lowercase().ends_with(".pdf") {
        &t[..t.len() - 4]
    } else {
        t
    };
    let t = t.trim().trim_end_matches('.').trim();
    Ok(if t.is_empty() {
        DEFAULT_MERGE_NAME.into()
    } else {
        t.into()
    })
}

impl PdfJob {
    pub fn title(&self) -> &'static str {
        match self {
            PdfJob::Merge { .. } => "Ghép PDF",
            PdfJob::Extract { .. } => "Lấy trang PDF",
            PdfJob::SplitEach { .. } => "Tách PDF mỗi trang một file",
            PdfJob::Rotate { .. } => "Xoay trang PDF",
        }
    }

    pub fn out_dir(&self) -> &Path {
        match self {
            PdfJob::Merge { out_dir, .. }
            | PdfJob::Extract { out_dir, .. }
            | PdfJob::SplitEach { out_dir, .. }
            | PdfJob::Rotate { out_dir, .. } => out_dir,
        }
    }

    /// Các file đưa vào (theo thứ tự).
    pub fn inputs(&self) -> Vec<&Path> {
        match self {
            PdfJob::Merge { items, .. } => items.iter().map(|i| i.path.as_path()).collect(),
            PdfJob::Extract { input, .. }
            | PdfJob::SplitEach { input, .. }
            | PdfJob::Rotate { input, .. } => vec![input.as_path()],
        }
    }

    /// Kiểm tra mọi thứ không cần mở PDF: file vào, thư mục lưu, số file, góc xoay, tên.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_with(&crate::word::input::system_dirs())
    }

    pub(crate) fn validate_with(&self, forbidden: &[PathBuf]) -> Result<(), String> {
        match self {
            PdfJob::Merge { items, name, .. } => {
                if items.len() < 2 {
                    return Err("Cần ít nhất 2 file PDF để ghép. Lấy trang từ 1 file thì dùng \"Lấy các trang thành 1 file\".".into());
                }
                if items.len() > MAX_INPUTS {
                    return Err(format!("Tối đa {MAX_INPUTS} file mỗi lần ghép."));
                }
                for i in items {
                    if i.pages.chars().count() > pages::MAX_SPEC_CHARS {
                        return Err("Danh sách trang quá dài.".into());
                    }
                }
                merge_name(name)?;
            }
            PdfJob::Rotate { degrees, .. } => {
                if !matches!(degrees, 90 | 180 | 270) {
                    return Err("Chỉ xoay 90, 180 hoặc 270 độ.".into());
                }
            }
            PdfJob::Extract { .. } | PdfJob::SplitEach { .. } => {}
        }
        for p in self.inputs() {
            if let Some(e) = check_pdf(p) {
                return Err(e);
            }
        }
        if let Some(e) = check_output_dir_with(Some(self.out_dir()), forbidden) {
            return Err(e);
        }
        Ok(())
    }
}

/// Kết quả một việc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfOutcome {
    /// Các file đã tạo (theo thứ tự trang).
    pub outputs: Vec<PathBuf>,
    /// Thư mục mới đã tạo (chỉ khi tách mỗi trang một file).
    pub folder: Option<PathBuf>,
    /// Tổng số trang trong các file kết quả.
    pub total_pages: usize,
}

impl PdfOutcome {
    pub fn summary(&self) -> String {
        match (&self.folder, self.outputs.as_slice()) {
            (Some(dir), outs) => format!(
                "Xong: tách thành {} file, trong thư mục mới {}.",
                outs.len(),
                dir.display()
            ),
            (None, [one]) => format!(
                "Xong: {} ({} trang), lưu ở {}.",
                file_name(one),
                self.total_pages,
                one.parent()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default()
            ),
            (None, outs) => format!("Xong: tạo {} file.", outs.len()),
        }
    }
}

/// Mở PDF (không có mật khẩu). Lỗi ghi rõ tên file.
fn open<'a>(pdfium: &'a Pdfium, path: &Path) -> Result<PdfDocument<'a>, Error> {
    pdfium
        .load_pdf_from_file(path, None)
        .map_err(|e| Error::other(format!("\"{}\": {}", file_name(path), open_error(e))))
}

fn count(doc: &PdfDocument) -> usize {
    doc.pages().len().max(0) as usize
}

/// Số trang của một file PDF (chỉ đọc).
pub fn page_count(pdfium: &Pdfium, path: &Path) -> Result<usize, String> {
    if let Some(e) = check_pdf(path) {
        return Err(e);
    }
    open(pdfium, path)
        .map(|d| count(&d))
        .map_err(|e| e.to_string())
}

/// Chép các trang `idx` (đếm từ 0, theo thứ tự) của `src` vào cuối `dst`. Trang liền nhau chép
/// một lượt cho nhanh.
fn copy_pages(dst: &mut PdfDocument, src: &PdfDocument, idx: &[usize]) -> Result<(), Error> {
    let fail = |e: PdfiumError| Error::other(format!("Không chép được trang: {e}"));
    let mut i = 0;
    while i < idx.len() {
        let start = idx[i];
        let mut end = start;
        while i + 1 < idx.len() && idx[i + 1] == end + 1 {
            i += 1;
            end += 1;
        }
        let at = dst.pages().len();
        dst.pages_mut()
            .copy_page_range_from_document(src, start as i32..=end as i32, at)
            .map_err(fail)?;
        i += 1;
    }
    Ok(())
}

/// Tạo một file rỗng MỚI (không bao giờ đè): `base.ext`, `base (2).ext`...
fn reserve_file(dir: &Path, base: &str, ext: &str) -> Result<PathBuf, Error> {
    for _ in 0..50 {
        let target = unique_path(dir, base, ext);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::other(format!("Không tạo được file kết quả: {e}"))),
        }
    }
    Err(Error::other("Không tìm được tên file trống."))
}

/// Tạo thư mục MỚI (không dùng thư mục có sẵn): `base`, `base (2)`...
fn reserve_dir(dir: &Path, base: &str) -> Result<PathBuf, Error> {
    for _ in 0..50 {
        let target = unique_path(dir, base, "");
        match std::fs::create_dir(&target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::other(format!("Không tạo được thư mục kết quả: {e}"))),
        }
    }
    Err(Error::other("Không tìm được tên thư mục trống."))
}

/// Ghi `doc` thành file MỚI `dir/base.pdf`: ghi file tạm, mở lại đếm trang, đúng mới đổi tên.
/// Lỗi thì xóa file tạm + file giữ chỗ. `made` nhận file kết quả để dọn nếu bước sau lỗi.
fn save_new(
    pdfium: &Pdfium,
    doc: &PdfDocument,
    dir: &Path,
    base: &str,
    expected: usize,
    made: &mut Vec<PathBuf>,
) -> Result<PathBuf, Error> {
    let target = reserve_file(dir, base, ".pdf")?;
    let tmp = match reserve_file(dir, &format!("{base}.pctool-tmp"), ".part") {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&target);
            return Err(e);
        }
    };
    let result = (|| {
        doc.save_to_file(&tmp)
            .map_err(|e| Error::other(format!("Không ghi được file kết quả: {e}")))?;
        let n = open(pdfium, &tmp).map(|d| count(&d));
        match n {
            Ok(n) if n == expected => {}
            Ok(n) => {
                return Err(Error::other(format!(
                    "Kiểm tra lại thất bại: file kết quả có {n} trang, cần {expected}. Đã bỏ file lỗi."
                )));
            }
            Err(e) => {
                return Err(Error::other(format!(
                    "Kiểm tra lại thất bại: không mở lại được file kết quả ({e}). Đã bỏ file lỗi."
                )));
            }
        }
        std::fs::rename(&tmp, &target)
            .map_err(|e| Error::other(format!("Không đổi tên được file kết quả: {e}")))
    })();
    match result {
        Ok(()) => {
            made.push(target.clone());
            Ok(target)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_file(&target);
            Err(e)
        }
    }
}

fn new_doc(pdfium: &Pdfium) -> Result<PdfDocument<'_>, Error> {
    pdfium
        .create_new_pdf()
        .map_err(|e| Error::other(format!("Không tạo được PDF mới: {e}")))
}

fn check_cancel(cancel: &CancelToken) -> Result<(), Error> {
    if cancel.is_cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn too_many(total: usize) -> Result<(), Error> {
    if total > MAX_OUTPUT_PAGES {
        Err(Error::other(format!(
            "File kết quả sẽ có {total} trang, quá {MAX_OUTPUT_PAGES} trang. Hãy chia ra làm nhiều lần."
        )))
    } else {
        Ok(())
    }
}

/// Làm việc `job`. Kiểm tra lại đầu vào trước. Lỗi / Dừng: xóa mọi file lần này đã tạo.
pub fn run(
    pdfium: &Pdfium,
    job: &PdfJob,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<PdfOutcome, Error> {
    job.validate().map_err(Error::other)?;
    run_checked(pdfium, job, cancel, progress)
}

pub(crate) fn run_checked(
    pdfium: &Pdfium,
    job: &PdfJob,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<PdfOutcome, Error> {
    let mut made = Vec::new();
    let mut folder = None;
    let r = run_inner(pdfium, job, cancel, progress, &mut made, &mut folder);
    if r.is_err() {
        for f in &made {
            let _ = std::fs::remove_file(f);
        }
        if let Some(d) = &folder {
            // Chỉ xóa thư mục mới tạo khi đã rỗng (không đụng file nào khác).
            let _ = std::fs::remove_dir(d);
        }
    }
    r
}

fn full(p: &Path) -> PathBuf {
    full_path(p).unwrap_or_else(|| p.to_path_buf())
}

fn run_inner(
    pdfium: &Pdfium,
    job: &PdfJob,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
    made: &mut Vec<PathBuf>,
    folder: &mut Option<PathBuf>,
) -> Result<PdfOutcome, Error> {
    let out_dir = full(job.out_dir());
    match job {
        PdfJob::Merge { items, name, .. } => {
            let name = merge_name(name).map_err(Error::other)?;
            let mut out = new_doc(pdfium)?;
            let mut total = 0;
            for (n, item) in items.iter().enumerate() {
                check_cancel(cancel)?;
                progress(&format!(
                    "Đang ghép file {}/{}: {}",
                    n + 1,
                    items.len(),
                    file_name(&item.path)
                ));
                let src = open(pdfium, &full(&item.path))?;
                let idx = pages::parse(&item.pages, count(&src))
                    .map_err(|e| Error::other(format!("\"{}\": {e}", file_name(&item.path))))?;
                total += idx.len();
                too_many(total)?;
                copy_pages(&mut out, &src, &idx)?;
            }
            check_cancel(cancel)?;
            progress("Đang lưu và kiểm tra file ghép...");
            let p = save_new(pdfium, &out, &out_dir, &name, total, made)?;
            Ok(PdfOutcome {
                outputs: vec![p],
                folder: None,
                total_pages: total,
            })
        }
        PdfJob::Extract {
            input, pages: spec, ..
        } => {
            let src = open(pdfium, &full(input))?;
            let idx = pages::parse(spec, count(&src)).map_err(Error::other)?;
            too_many(idx.len())?;
            let mut out = new_doc(pdfium)?;
            copy_pages(&mut out, &src, &idx)?;
            check_cancel(cancel)?;
            progress("Đang lưu và kiểm tra file mới...");
            let base = format!("{}-trang-chon", stem(input));
            let p = save_new(pdfium, &out, &out_dir, &base, idx.len(), made)?;
            Ok(PdfOutcome {
                outputs: vec![p],
                folder: None,
                total_pages: idx.len(),
            })
        }
        PdfJob::SplitEach {
            input, pages: spec, ..
        } => {
            let src = open(pdfium, &full(input))?;
            let selected = pages::parse(spec, count(&src)).map_err(Error::other)?;
            let n = selected.len();
            if n > MAX_SPLIT_PAGES {
                return Err(Error::other(format!(
                    "Đã chọn {n} trang. Mỗi lần chỉ tách tối đa {MAX_SPLIT_PAGES} trang."
                )));
            }
            let dir = reserve_dir(&out_dir, &format!("{}-tach", stem(input)))?;
            *folder = Some(dir.clone());
            let width = count(&src).to_string().len().max(3);
            let mut outputs = Vec::with_capacity(n);
            for (step, i) in selected.into_iter().enumerate() {
                check_cancel(cancel)?;
                progress(&format!("Đang tách trang {}/{n}...", step + 1));
                let mut one = new_doc(pdfium)?;
                copy_pages(&mut one, &src, &[i])?;
                let base = format!("{}-trang-{:0width$}", stem(input), i + 1);
                outputs.push(save_new(pdfium, &one, &dir, &base, 1, made)?);
            }
            Ok(PdfOutcome {
                outputs,
                folder: Some(dir),
                total_pages: n,
            })
        }
        PdfJob::Rotate {
            input,
            degrees,
            pages: spec,
            ..
        } => {
            let src = open(pdfium, &full(input))?;
            let n = count(&src);
            let chosen = pages::parse(spec, n).map_err(Error::other)?;
            too_many(n)?;
            let mut out = new_doc(pdfium)?;
            let all: Vec<usize> = (0..n).collect();
            copy_pages(&mut out, &src, &all)?;
            let mut done = std::collections::HashSet::new();
            for &i in &chosen {
                // Trang gõ hai lần ("1,1") chỉ xoay một lần.
                if !done.insert(i) {
                    continue;
                }
                let mut page = out
                    .pages()
                    .get(i as i32)
                    .map_err(|e| Error::other(format!("Không đọc được trang {}: {e}", i + 1)))?;
                let now = rotation_degrees(page.rotation().unwrap_or(PdfPageRenderRotation::None));
                page.set_rotation(rotation_of((now + degrees) % 360));
            }
            check_cancel(cancel)?;
            progress("Đang lưu và kiểm tra file đã xoay...");
            let base = format!("{}-xoay", stem(input));
            let p = save_new(pdfium, &out, &out_dir, &base, n, made)?;
            Ok(PdfOutcome {
                outputs: vec![p],
                folder: None,
                total_pages: n,
            })
        }
    }
}

fn rotation_degrees(r: PdfPageRenderRotation) -> u16 {
    match r {
        PdfPageRenderRotation::None => 0,
        PdfPageRenderRotation::Degrees90 => 90,
        PdfPageRenderRotation::Degrees180 => 180,
        PdfPageRenderRotation::Degrees270 => 270,
    }
}

fn rotation_of(d: u16) -> PdfPageRenderRotation {
    match d % 360 {
        90 => PdfPageRenderRotation::Degrees90,
        180 => PdfPageRenderRotation::Degrees180,
        270 => PdfPageRenderRotation::Degrees270,
        _ => PdfPageRenderRotation::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::ocr::real_tests::pdfium;

    /// PDF mẫu: trang thứ i rộng 200 + i point, để kiểm thứ tự trang sau khi ghép.
    fn make_pdf(p: &Pdfium, dir: &Path, name: &str, pages: usize, first_width: f32) -> PathBuf {
        let mut d = p.create_new_pdf().unwrap();
        for i in 0..pages {
            let size = PdfPagePaperSize::from_points(
                PdfPoints::new(first_width + i as f32),
                PdfPoints::new(300.0),
            );
            d.pages_mut().create_page_at_end(size).unwrap();
        }
        let path = dir.join(name);
        d.save_to_file(&path).unwrap();
        path
    }

    fn widths(p: &Pdfium, path: &Path) -> Vec<i32> {
        let d = p.load_pdf_from_file(path, None).unwrap();
        d.pages()
            .iter()
            .map(|pg| pg.width().value.round() as i32)
            .collect()
    }

    fn pdf_files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn go(p: &Pdfium, job: &PdfJob) -> Result<PdfOutcome, Error> {
        run(p, job, &CancelToken::new(), &mut |_| {})
    }

    fn item(path: &Path, pages: &str) -> MergeItem {
        MergeItem {
            path: path.to_path_buf(),
            pages: pages.into(),
        }
    }

    #[test]
    fn merge_name_rules() {
        assert_eq!(merge_name("").unwrap(), DEFAULT_MERGE_NAME);
        assert_eq!(merge_name("  hop-dong.PDF ").unwrap(), "hop-dong");
        assert_eq!(merge_name("Báo cáo").unwrap(), "Báo cáo");
        assert!(merge_name(&"a".repeat(121)).is_err());
        assert!(merge_name("a\nb").is_err());
    }

    /// Tương đương test C# `OutputDir_SystemFolders_Rejected` + `Merge_Rejects_FewInputs_BadExt_Missing`
    /// (phần không cần PDFium).
    #[test]
    fn validate_rejects_bad_jobs() {
        let dir = TestDir::new("pdftools-validate");
        let a = dir.path.join("a.pdf");
        std::fs::write(&a, b"%PDF").unwrap();
        let txt = dir.path.join("t.txt");
        std::fs::write(&txt, b"x").unwrap();
        let merge = |items: Vec<MergeItem>, out: &Path| PdfJob::Merge {
            items,
            out_dir: out.to_path_buf(),
            name: "x".into(),
        };
        let ok = &dir.path;
        assert!(
            merge(vec![item(&a, ""), item(&a, "")], ok)
                .validate_with(&[])
                .is_ok()
        );
        assert!(
            merge(vec![item(&a, "")], ok).validate_with(&[]).is_err(),
            "1 file"
        );
        assert!(
            merge(vec![item(&a, ""), item(&txt, "")], ok)
                .validate_with(&[])
                .is_err(),
            "sai đuôi"
        );
        let none = dir.path.join("none.pdf");
        assert!(
            merge(vec![item(&a, ""), item(&none, "")], ok)
                .validate_with(&[])
                .is_err()
        );
        let missing_dir = dir.path.join("khong-co");
        assert!(
            merge(vec![item(&a, ""), item(&a, "")], &missing_dir)
                .validate_with(&[])
                .is_err()
        );
        let many: Vec<MergeItem> = (0..=MAX_INPUTS).map(|_| item(&a, "")).collect();
        assert!(merge(many, ok).validate_with(&[]).is_err(), "quá 200 file");
        let long = vec![item(&a, &"1,".repeat(150)), item(&a, "")];
        assert!(merge(long, ok).validate_with(&[]).is_err());

        let rotate = |deg| PdfJob::Rotate {
            input: a.clone(),
            degrees: deg,
            pages: String::new(),
            out_dir: ok.clone(),
        };
        assert!(rotate(45).validate_with(&[]).is_err());
        assert!(rotate(0).validate_with(&[]).is_err());
        assert!(rotate(270).validate_with(&[]).is_ok());

        // Thư mục hệ thống và đường mạng bị cấm.
        let split = |out: &Path| PdfJob::SplitEach {
            pages: String::new(),
            input: a.clone(),
            out_dir: out.to_path_buf(),
        };
        assert!(split(ok).validate_with(std::slice::from_ref(ok)).is_err());
        assert!(
            split(&ok.join("con"))
                .validate_with(std::slice::from_ref(ok))
                .is_err()
        );
        assert!(
            split(Path::new(r"\\server\share"))
                .validate_with(&[])
                .is_err()
        );
        assert!(split(ok).validate_with(&[]).is_ok());
    }

    /// Tương đương test C# `Merge_CountsPages_NeverTouchesOriginals`.
    #[test]
    fn merge_counts_pages_keeps_order_and_never_touches_originals() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdftools-merge");
        let a = make_pdf(p, &dir.path, "a.pdf", 2, 200.0);
        let b = make_pdf(p, &dir.path, "b.pdf", 3, 300.0);
        let before = std::fs::read(&a).unwrap();
        let job = PdfJob::Merge {
            items: vec![item(&a, ""), item(&b, "")],
            out_dir: dir.path.clone(),
            name: "gop".into(),
        };
        let r = go(p, &job).unwrap();
        assert_eq!(r.total_pages, 5);
        assert_eq!(r.outputs[0], dir.path.join("gop.pdf"));
        assert_eq!(widths(p, &r.outputs[0]), [200, 201, 300, 301, 302]);
        assert_eq!(std::fs::read(&a).unwrap(), before, "file gốc giữ nguyên");
        let r2 = go(p, &job).unwrap();
        assert_eq!(r2.outputs[0], dir.path.join("gop (2).pdf"), "không ghi đè");
        assert!(r.summary().contains("5 trang"));
        assert!(
            !pdf_files(&dir.path).iter().any(|f| f.ends_with(".part")),
            "không còn file tạm"
        );
    }

    /// Ghép vài trang lẻ từ nhiều file, kể cả cùng một file hai lần, đúng thứ tự gõ.
    #[test]
    fn merge_selected_pages_from_many_files() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdftools-merge-pick");
        let a = make_pdf(p, &dir.path, "Hóa đơn.pdf", 4, 200.0);
        let b = make_pdf(p, &dir.path, "b.pdf", 3, 300.0);
        let out = dir.path.join("ra");
        std::fs::create_dir(&out).unwrap();
        let job = PdfJob::Merge {
            items: vec![item(&a, "3, 1"), item(&b, "2-"), item(&a, "4")],
            out_dir: out.clone(),
            name: "".into(),
        };
        let r = go(p, &job).unwrap();
        assert_eq!(widths(p, &r.outputs[0]), [202, 200, 301, 302, 203]);
        assert_eq!(pdf_files(&out), ["PDF-ghep.pdf"]);

        let bad = PdfJob::Merge {
            items: vec![item(&a, "9"), item(&b, "")],
            out_dir: out.clone(),
            name: "x".into(),
        };
        let e = go(p, &bad).unwrap_err().to_string();
        assert!(e.contains("Hóa đơn.pdf") && e.contains("1-4"), "{e}");
        assert_eq!(pdf_files(&out), ["PDF-ghep.pdf"]);
    }

    /// Tương đương test C# `Merge_CorruptFile_Fails_Cleanly`.
    #[test]
    fn merge_corrupt_file_fails_cleanly() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdftools-corrupt");
        let a = make_pdf(p, &dir.path, "a.pdf", 1, 200.0);
        let bad = dir.path.join("bad.pdf");
        std::fs::write(&bad, "khong phai pdf").unwrap();
        let job = PdfJob::Merge {
            items: vec![item(&a, ""), item(&bad, "")],
            out_dir: dir.path.clone(),
            name: "x".into(),
        };
        let e = go(p, &job).unwrap_err().to_string();
        assert!(e.contains("bad.pdf"), "{e}");
        assert_eq!(pdf_files(&dir.path), ["a.pdf", "bad.pdf"]);
    }

    /// Tương đương test C# `Extract_And_SplitEach`.
    #[test]
    fn extract_and_split_each() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdftools-split");
        let a = make_pdf(p, &dir.path, "a.pdf", 5, 200.0);
        let ex = |spec: &str| PdfJob::Extract {
            input: a.clone(),
            pages: spec.into(),
            out_dir: dir.path.clone(),
        };
        let r = go(p, &ex("2-3,5")).unwrap();
        assert_eq!(r.outputs, [dir.path.join("a-trang-chon.pdf")]);
        assert_eq!(widths(p, &r.outputs[0]), [201, 202, 204]);
        assert!(go(p, &ex("9")).is_err());

        let s = go(
            p,
            &PdfJob::SplitEach {
                pages: String::new(),
                input: a.clone(),
                out_dir: dir.path.clone(),
            },
        )
        .unwrap();
        let folder = s.folder.clone().unwrap();
        assert_eq!(folder, dir.path.join("a-tach"));
        assert_eq!(s.outputs.len(), 5);
        assert_eq!(
            pdf_files(&folder),
            (1..=5)
                .map(|i| format!("a-trang-00{i}.pdf"))
                .collect::<Vec<_>>()
        );
        for (i, o) in s.outputs.iter().enumerate() {
            assert_eq!(widths(p, o), [200 + i as i32]);
        }
        assert!(s.summary().contains("5 file"));
        // Tách lần hai: thư mục mới "a-tach (2)", không trộn vào thư mục cũ.
        let s2 = go(
            p,
            &PdfJob::SplitEach {
                pages: String::new(),
                input: a.clone(),
                out_dir: dir.path.clone(),
            },
        )
        .unwrap();
        assert_eq!(s2.folder.unwrap(), dir.path.join("a-tach (2)"));
        let selected = |spec: &str| PdfJob::SplitEach {
            input: a.clone(),
            out_dir: dir.path.clone(),
            pages: spec.into(),
        };
        let r = go(p, &selected("2,5")).unwrap();
        assert_eq!(r.total_pages, 2);
        assert_eq!(
            pdf_files(&r.folder.unwrap()),
            ["a-trang-002.pdf", "a-trang-005.pdf"]
        );
        assert_eq!(widths(p, &r.outputs[0]), [201]);
        assert_eq!(widths(p, &r.outputs[1]), [204]);
        assert!(go(p, &selected("6")).is_err());
    }

    #[test]
    fn stop_while_splitting_removes_everything_made() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdftools-stop");
        let a = make_pdf(p, &dir.path, "a.pdf", 4, 200.0);
        let cancel = CancelToken::new();
        let mut steps = 0;
        let job = PdfJob::SplitEach {
            pages: String::new(),
            input: a.clone(),
            out_dir: dir.path.clone(),
        };
        let r = run(p, &job, &cancel, &mut |_| {
            steps += 1;
            if steps == 3 {
                cancel.cancel();
            }
        });
        assert!(matches!(r, Err(Error::Cancelled)));
        assert_eq!(pdf_files(&dir.path), ["a.pdf"], "đã dọn file và thư mục dở");
    }

    /// Tương đương test C# `Rotate_SelectedPagesOnly`.
    #[test]
    fn rotate_selected_pages_only() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdftools-rotate");
        let a = make_pdf(p, &dir.path, "a.pdf", 3, 200.0);
        let job = |deg, spec: &str, input: &Path| PdfJob::Rotate {
            input: input.to_path_buf(),
            degrees: deg,
            pages: spec.into(),
            out_dir: dir.path.clone(),
        };
        let rot = |path: &Path| -> Vec<u16> {
            let d = p.load_pdf_from_file(path, None).unwrap();
            d.pages()
                .iter()
                .map(|pg| rotation_degrees(pg.rotation().unwrap()))
                .collect()
        };
        let r = go(p, &job(90, "2, 2", &a)).unwrap();
        assert_eq!(r.outputs, [dir.path.join("a-xoay.pdf")]);
        assert_eq!(rot(&r.outputs[0]), [0, 90, 0]);
        assert_eq!(rot(&a), [0, 0, 0], "file gốc không đổi");
        // Xoay tiếp file đã xoay: cộng dồn.
        let r2 = go(p, &job(270, "", &r.outputs[0])).unwrap();
        assert_eq!(rot(&r2.outputs[0]), [270, 0, 270]);
        assert!(go(p, &job(45, "", &a)).is_err());
    }

    #[test]
    fn page_count_and_password_message() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdftools-count");
        let a = make_pdf(p, &dir.path, "a.pdf", 3, 200.0);
        assert_eq!(page_count(p, &a).unwrap(), 3);
        let txt = dir.path.join("a.txt");
        std::fs::write(&txt, b"x").unwrap();
        assert!(page_count(p, &txt).is_err());
        let bad = dir.path.join("hong.pdf");
        std::fs::write(&bad, b"%PDF-1.4 hong").unwrap();
        let e = page_count(p, &bad).unwrap_err();
        assert!(e.contains("hong.pdf"), "{e}");
    }
}
