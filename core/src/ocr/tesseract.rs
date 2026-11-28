//! Tesseract OCR (mã nguồn mở, Apache-2.0): bản dựng Windows của UB-Mannheim, cài bằng winget.
//! PCTool chỉ chạy tesseract.exe với danh sách tham số riêng từng cái (không qua shell), và chỉ
//! nhận các mã ngôn ngữ / kiểu bố cục cố định, không nhận chuỗi người dùng nhập.
//! Viết lại từ PCTool.Core/Ocr/Tesseract.cs (C#). Cải tiến: đọc đầu ra dạng TSV để có vị trí
//! và độ tin cậy từng chữ (dùng để chống lặp chữ và báo trang đọc kém).

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::model::OcrWord;
use crate::framework::{CancelToken, Error};
use crate::installer::entry::AppEntry;
use crate::system::ProcessRunner;

pub const WINGET_ID: &str = "UB-Mannheim.TesseractOCR";

/// Kiểu đọc: tên hiển thị + mã ngôn ngữ truyền cho Tesseract.
pub const MODES: &[(&str, &str)] = &[
    ("Tiếng Việt + Tiếng Anh", "vie+eng"),
    ("Chỉ tiếng Việt", "vie"),
    ("Chỉ tiếng Anh", "eng"),
];

/// Mã ngôn ngữ có file dữ liệu tải được.
pub const LANG_CODES: &[&str] = &["vie", "eng"];

/// Thời gian chờ tối đa cho một trang (giống bản C#: 300 giây).
pub const PAGE_TIMEOUT: Duration = Duration::from_secs(300);

pub fn is_spec_allowed(spec: Option<&str>) -> bool {
    spec.is_some_and(|s| MODES.iter().any(|(_, m)| *m == s))
}

/// Kiểu bố cục Tesseract dùng để chia trang (tham số `--psm`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OcrLayout {
    /// Tự nhận cột, đoạn (psm 3, như bản C#).
    #[default]
    Auto,
    /// Một cột chữ (psm 4).
    SingleColumn,
    /// Một khối đều, hợp với bảng: đọc theo từng hàng (psm 6).
    Block,
}

impl OcrLayout {
    pub fn psm(self) -> &'static str {
        match self {
            OcrLayout::Auto => "3",
            OcrLayout::SingleColumn => "4",
            OcrLayout::Block => "6",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            OcrLayout::Auto => "Tự nhận bố cục",
            OcrLayout::SingleColumn => "Một cột chữ",
            OcrLayout::Block => "Bảng / một khối (đọc theo hàng)",
        }
    }

    pub const ALL: [OcrLayout; 3] = [OcrLayout::Auto, OcrLayout::SingleColumn, OcrLayout::Block];
}

/// Mục "Cài Tesseract" (winget).
pub fn install_entry() -> AppEntry {
    let mut e = AppEntry::winget("tesseract-ocr", "Tesseract OCR", WINGET_ID);
    e.group = Some("Tiện ích".into());
    e
}

/// Tìm `Tesseract-OCR\tesseract.exe` trong các thư mục `roots` (Program Files, Program Files (x86)).
pub fn find_exe_with(exists: &dyn Fn(&Path) -> bool, roots: &[PathBuf]) -> Option<PathBuf> {
    roots
        .iter()
        .filter(|r| !r.as_os_str().is_empty())
        .map(|r| r.join("Tesseract-OCR").join("tesseract.exe"))
        .find(|p| exists(p))
}

/// Tìm tesseract.exe trên máy này.
pub fn find_exe() -> Option<PathBuf> {
    let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();
    find_exe_with(&|p| p.is_file(), &roots)
}

pub fn tessdata_dir(exe: &Path) -> PathBuf {
    exe.parent().unwrap_or(Path::new("")).join("tessdata")
}

pub fn data_file(exe: &Path, code: &str) -> PathBuf {
    tessdata_dir(exe).join(format!("{code}.traineddata"))
}

pub fn has_data(exe: &Path, code: &str, exists: &dyn Fn(&Path) -> bool) -> bool {
    exists(&data_file(exe, code))
}

/// Các mã ngôn ngữ của `spec` còn thiếu file dữ liệu.
pub fn missing_data(exe: &Path, spec: &str, exists: &dyn Fn(&Path) -> bool) -> Vec<String> {
    spec.split('+')
        .filter(|c| !has_data(exe, c, exists))
        .map(str::to_string)
        .collect()
}

fn is_rooted(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    p.is_absolute()
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
}

/// Tham số tách riêng từng cái. Đường dẫn ảnh bắt buộc là đường dẫn đầy đủ để không thể
/// thành tùy chọn (ví dụ "-l"). Cuối cùng là cấu hình `tsv` để có vị trí từng chữ.
pub fn build_args(
    image: &Path,
    spec: &str,
    tessdata: &Path,
    layout: OcrLayout,
    dpi: Option<u32>,
) -> Result<Vec<String>, String> {
    if !is_spec_allowed(Some(spec)) {
        return Err("Kiểu ngôn ngữ không hợp lệ.".into());
    }
    if !is_rooted(image) {
        return Err("Cần đường dẫn đầy đủ của ảnh.".into());
    }
    let mut a = vec![
        image.to_string_lossy().into_owned(),
        "stdout".into(),
        "-l".into(),
        spec.into(),
        "--tessdata-dir".into(),
        tessdata.to_string_lossy().into_owned(),
        "--psm".into(),
        layout.psm().into(),
    ];
    if let Some(d) = dpi {
        a.push("--dpi".into());
        a.push(d.clamp(70, 1200).to_string());
    }
    // Bật đầu ra TSV bằng tham số, không dùng file cấu hình "tsv": file đó nằm trong
    // tessdata\configs và có thể không có (kiểm chứng trên CI: thiếu thì Tesseract ra chữ thường).
    a.push("-c".into());
    a.push("tessedit_create_tsv=1".into());
    Ok(a)
}

/// Đọc đầu ra TSV của Tesseract: chỉ lấy các dòng cấp chữ (level 5) có nội dung.
pub fn parse_tsv(tsv: &str) -> Vec<OcrWord> {
    let mut out = Vec::new();
    for line in tsv.lines() {
        let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        if f.len() < 12 || f[0] != "5" {
            continue;
        }
        let text = f[11..].join("\t").trim().to_string();
        if text.is_empty() {
            continue;
        }
        let num = |i: usize| f[i].trim().parse::<f32>().unwrap_or(0.0);
        let int = |i: usize| f[i].trim().parse::<u32>().unwrap_or(0);
        out.push(OcrWord {
            text,
            left: num(6),
            top: num(7),
            width: num(8),
            height: num(9),
            conf: num(10).max(0.0),
            block: int(2),
            par: int(3),
            line: int(4),
        });
    }
    out
}

/// Ghép chữ OCR theo đúng thứ tự Tesseract đã chia: khối cách nhau một dòng trống,
/// mỗi dòng một dòng.
pub fn words_to_text(words: &[OcrWord]) -> String {
    let mut out = String::new();
    let mut last: Option<(u32, u32, u32)> = None;
    for w in words {
        let key = (w.block, w.par, w.line);
        match last {
            None => {}
            Some((b, p, _)) if b != w.block || p != w.par => out.push_str("\n\n"),
            Some(k) if k != key => out.push('\n'),
            Some(_) => out.push(' '),
        }
        out.push_str(&w.text);
        last = Some(key);
    }
    out
}

/// Độ tin cậy trung bình (0..100). `None` nếu không có chữ nào.
pub fn mean_confidence(words: &[OcrWord]) -> Option<f32> {
    if words.is_empty() {
        return None;
    }
    Some(words.iter().map(|w| w.conf).sum::<f32>() / words.len() as f32)
}

/// Cách đọc chữ trong ảnh. Bản thật là [`Tesseract`]; kiểm thử dùng bản giả.
pub trait OcrEngine: Send + Sync {
    /// Đọc ảnh `image` (đường dẫn đầy đủ). `Err(Error::Cancelled)` khi bấm dừng,
    /// `Err(Error::Other)` khi Tesseract lỗi.
    fn recognize(
        &self,
        image: &Path,
        spec: &str,
        layout: OcrLayout,
        dpi: Option<u32>,
        cancel: &CancelToken,
    ) -> Result<Vec<OcrWord>, Error>;
}

/// tesseract.exe thật, chạy qua [`ProcessRunner`].
pub struct Tesseract<'a> {
    pub runner: &'a dyn ProcessRunner,
    pub exe: PathBuf,
    /// Thư mục dữ liệu ngôn ngữ (mặc định: `tessdata` cạnh tesseract.exe).
    pub tessdata: PathBuf,
}

impl<'a> Tesseract<'a> {
    pub fn new(runner: &'a dyn ProcessRunner, exe: &Path) -> Self {
        Self {
            runner,
            exe: exe.to_path_buf(),
            tessdata: tessdata_dir(exe),
        }
    }
}

impl OcrEngine for Tesseract<'_> {
    fn recognize(
        &self,
        image: &Path,
        spec: &str,
        layout: OcrLayout,
        dpi: Option<u32>,
        cancel: &CancelToken,
    ) -> Result<Vec<OcrWord>, Error> {
        let args = build_args(image, spec, &self.tessdata, layout, dpi).map_err(Error::Other)?;
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let r = self
            .runner
            .run(&self.exe.to_string_lossy(), &refs, PAGE_TIMEOUT, cancel)?;
        if r.timed_out {
            return Err(Error::other("Tesseract chạy quá lâu nên đã bị dừng."));
        }
        if r.exit_code != 0 {
            let e = r.error.trim();
            return Err(Error::other(if e.is_empty() {
                format!("Tesseract thoát với mã {}.", r.exit_code)
            } else {
                e.to_string()
            }));
        }
        if !r.output.trim().is_empty() && !r.output.trim_start().starts_with("level\t") {
            return Err(Error::other(
                "Tesseract không trả kết quả dạng bảng TSV như mong đợi (bản Tesseract lạ?).",
            ));
        }
        Ok(parse_tsv(&r.output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::entry::validate;
    use crate::system::ProcessOutput;
    use crate::system::test_doubles::FakeProcessRunner;

    const TSV: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
1\t1\t0\t0\t0\t0\t0\t0\t800\t600\t-1\t\n\
5\t1\t1\t1\t1\t1\t10\t20\t50\t12\t96.5\tXin\n\
5\t1\t1\t1\t1\t2\t70\t20\t60\t12\t91\tchào\n\
5\t1\t1\t1\t2\t1\t10\t40\t40\t12\t88\tdòng2\n\
5\t1\t2\t1\t1\t1\t10\t90\t30\t12\t70\tkhối2\n\
5\t1\t2\t1\t1\t2\t50\t90\t30\t12\t-1\t \n";

    // Tương đương OcrTests.Tesseract_InstallEntry_IsValidWinget.
    #[test]
    fn install_entry_is_valid_winget() {
        assert!(validate(&install_entry()).is_empty());
        assert_eq!(
            install_entry().winget_id.as_deref(),
            Some("UB-Mannheim.TesseractOCR")
        );
    }

    // Tương đương OcrTests.Tesseract_Modes_AreFixed_AndSpecChecked.
    #[test]
    fn modes_are_fixed_and_spec_checked() {
        let specs: Vec<&str> = MODES.iter().map(|m| m.1).collect();
        assert_eq!(specs, ["vie+eng", "vie", "eng"]);
        assert!(!is_spec_allowed(Some("vie; calc")));
        assert!(!is_spec_allowed(None));
        assert!(
            build_args(
                Path::new(r"C:\a.png"),
                "xx",
                Path::new(r"C:\t"),
                OcrLayout::Auto,
                None
            )
            .is_err()
        );
    }

    // Tương đương OcrTests.Tesseract_BuildArgs_RequireRootedImage_SeparateArgs.
    #[test]
    fn build_args_require_rooted_image_separate_args() {
        let a = build_args(
            Path::new(r"C:\Anh\a b.png"),
            "vie+eng",
            Path::new(r"C:\Program Files\Tesseract-OCR\tessdata"),
            OcrLayout::Auto,
            None,
        )
        .unwrap();
        assert_eq!(a[0], r"C:\Anh\a b.png");
        assert_eq!(a[1], "stdout");
        assert!(a.contains(&"vie+eng".to_string()));
        assert_eq!(a.last().unwrap(), "tessedit_create_tsv=1");
        assert!(
            build_args(
                Path::new("-l"),
                "vie",
                Path::new(r"C:\t"),
                OcrLayout::Auto,
                None
            )
            .is_err()
        );
        assert!(
            build_args(
                Path::new(r"anh\a.png"),
                "vie",
                Path::new(r"C:\t"),
                OcrLayout::Auto,
                None
            )
            .is_err()
        );
    }

    #[test]
    fn build_args_layout_and_dpi() {
        let a = build_args(
            Path::new(r"C:\a.bmp"),
            "vie",
            Path::new(r"C:\t"),
            OcrLayout::Block,
            Some(300),
        )
        .unwrap();
        let i = a.iter().position(|x| x == "--psm").unwrap();
        assert_eq!(a[i + 1], "6");
        let j = a.iter().position(|x| x == "--dpi").unwrap();
        assert_eq!(a[j + 1], "300");
        let big = build_args(
            Path::new(r"C:\a.bmp"),
            "vie",
            Path::new(r"C:\t"),
            OcrLayout::Auto,
            Some(99_999),
        )
        .unwrap();
        assert!(big.contains(&"1200".to_string()));
    }

    // Tương đương OcrTests.Tesseract_FindExe_UsesFakeExists.
    #[test]
    fn find_exe_uses_fake_exists() {
        let roots = vec![PathBuf::from(r"C:\Program Files")];
        assert_eq!(find_exe_with(&|_| false, &roots), None);
        let found = find_exe_with(&|_| true, &roots).unwrap();
        let s = found.to_string_lossy().replace('/', "\\");
        assert!(s.ends_with(r"Tesseract-OCR\tesseract.exe"), "{s}");
    }

    #[test]
    fn missing_data_lists_codes() {
        let exe = Path::new(r"C:\T\tesseract.exe");
        let only_eng = |p: &Path| p.to_string_lossy().ends_with("eng.traineddata");
        assert_eq!(
            missing_data(exe, "vie+eng", &only_eng),
            vec!["vie".to_string()]
        );
        assert!(missing_data(exe, "eng", &only_eng).is_empty());
    }

    #[test]
    fn parse_tsv_keeps_words_in_order() {
        let w = parse_tsv(TSV);
        assert_eq!(w.len(), 4);
        assert_eq!(w[1].text, "chào");
        assert_eq!(w[1].left, 70.0);
        assert_eq!(w[3].block, 2);
        assert_eq!(words_to_text(&w), "Xin chào\ndòng2\n\nkhối2");
        let c = mean_confidence(&w).unwrap();
        assert!((c - 86.375).abs() < 0.01);
        assert_eq!(mean_confidence(&[]), None);
    }

    // Tương đương OcrTests.Tesseract_Recognize_PassesArgs_AndReturnsText.
    #[test]
    fn recognize_passes_args_and_returns_text() {
        let run = FakeProcessRunner::ok(TSV);
        let t = Tesseract::new(&run, Path::new(r"C:\T\tesseract.exe"));
        let words = t
            .recognize(
                Path::new(r"C:\a.png"),
                "vie",
                OcrLayout::Auto,
                None,
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(words_to_text(&words[..2]), "Xin chào");
        let call = &run.calls()[0];
        assert_eq!(call.program, r"C:\T\tesseract.exe");
        // Trên Windows là C:\T\tessdata (Linux không hiểu dấu \ nên chỉ so với hàm tính đường dẫn).
        let expected = tessdata_dir(Path::new(r"C:\T\tesseract.exe"))
            .to_string_lossy()
            .into_owned();
        assert!(call.args.contains(&expected), "{:?}", call.args);
        #[cfg(windows)]
        assert!(
            call.args.iter().any(|a| a == r"C:\T\tessdata"),
            "{:?}",
            call.args
        );

        let bad = FakeProcessRunner::returning(Ok(ProcessOutput {
            exit_code: 1,
            output: String::new(),
            error: "lỗi".into(),
            timed_out: false,
        }));
        let t = Tesseract::new(&bad, Path::new(r"C:\T\tesseract.exe"));
        let e = t
            .recognize(
                Path::new(r"C:\a.png"),
                "vie",
                OcrLayout::Auto,
                None,
                &CancelToken::new(),
            )
            .unwrap_err();
        assert_eq!(e, Error::other("lỗi"));
    }

    #[test]
    fn recognize_rejects_non_tsv_output() {
        let run = FakeProcessRunner::ok("Xin chào\n");
        let t = Tesseract::new(&run, Path::new(r"C:\T\tesseract.exe"));
        let e = t
            .recognize(
                Path::new(r"C:\a.png"),
                "vie",
                OcrLayout::Auto,
                None,
                &CancelToken::new(),
            )
            .unwrap_err();
        assert!(e.to_string().contains("TSV"), "{e}");
        // Ảnh trống: Tesseract có thể không in gì.
        let empty = FakeProcessRunner::ok("");
        let t = Tesseract::new(&empty, Path::new(r"C:\T\tesseract.exe"));
        assert!(
            t.recognize(
                Path::new(r"C:\a.png"),
                "vie",
                OcrLayout::Auto,
                None,
                &CancelToken::new()
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn recognize_reports_timeout_and_cancel() {
        let slow = FakeProcessRunner::returning(Ok(ProcessOutput {
            exit_code: -1,
            output: String::new(),
            error: String::new(),
            timed_out: true,
        }));
        let t = Tesseract::new(&slow, Path::new(r"C:\T\tesseract.exe"));
        let e = t
            .recognize(
                Path::new(r"C:\a.png"),
                "vie",
                OcrLayout::Auto,
                None,
                &CancelToken::new(),
            )
            .unwrap_err();
        assert!(e.to_string().contains("quá lâu"));

        let stopped = FakeProcessRunner::returning(Err(Error::Cancelled));
        let t = Tesseract::new(&stopped, Path::new(r"C:\T\tesseract.exe"));
        let e = t
            .recognize(
                Path::new(r"C:\a.png"),
                "vie",
                OcrLayout::Auto,
                None,
                &CancelToken::new(),
            )
            .unwrap_err();
        assert_eq!(e, Error::Cancelled);
    }
}
