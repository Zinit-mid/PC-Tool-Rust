//! Kiểm thử với PDFium và PowerShell THẬT (không có Microsoft Word: CI không cài Word).
//! - PDFium thật: xem trước PDF tự tạo (chữ, scan, lẫn lộn, hai cột, bảng, danh sách, lỗi dấu) và
//!   kiểm tra sau khi chuyển, với "Word giả" chép một file PDF thật làm kết quả.
//! - PowerShell thật (chỉ Windows): đoạn lệnh viết đúng cú pháp; đoạn đóng Word chỉ đóng đúng
//!   tiến trình đã ghi (thử với một "PCTWORDTEST.EXE" giả là bản chép của cmd.exe); chạy thật đoạn
//!   chuyển trên máy KHÔNG có Word thì báo "chưa cài Microsoft Word" và dọn sạch.
//!
//! Hành vi của Word thật (chuyển, treo, hộp thoại ẩn) KHÔNG kiểm được ở đây.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::input::Direction;
use super::job::{ConvertRequest, PdfOpenError, PdfOpener, WordRunner, convert, precheck_pdf};
use super::precheck::WarningKind;
use super::script::test_support::script_path;
use super::verify::Verdict;
use crate::cleanup::fs_util::test_support::TestDir;
use crate::framework::{CancelToken, Error};
use crate::ocr::pdfium::{PdfSource, PdfiumDocument};
use crate::ocr::real_tests::{
    Line, VI_1, VI_2, VI_3, add_image_of, add_text_page, make_source, new_doc, pdfium,
};
use crate::system::PowerShellOutput;
use pdfium_render::prelude::Pdfium;

fn opener(p: &'static Pdfium) -> impl PdfOpener {
    move |path: &Path| -> Result<Box<dyn PdfSource>, PdfOpenError> {
        PdfiumDocument::open_with(p, path)
            .map(|d| Box::new(d) as Box<dyn PdfSource>)
            .map_err(PdfOpenError::Bad)
    }
}

/// Tạo file PDF mẫu nhiều kiểu trang. Trả về đường dẫn.
fn mixed_pdf(p: &'static Pdfium, dir: &TestDir) -> PathBuf {
    let scan_src = make_source(
        p,
        dir,
        "nguon.pdf",
        &[(60.0, 780.0, 20.0, VI_1), (60.0, 750.0, 20.0, VI_2)],
    );
    let (mut doc, font) = new_doc(p);
    // 1: chữ thường.
    add_text_page(
        &mut doc,
        font,
        &[(60.0, 780.0, 12.0, VI_1), (60.0, 760.0, 12.0, VI_3)],
    );
    // 2: scan cả trang.
    add_image_of(p, &mut doc, &scan_src, (0.0, 0.0, 595.0, 842.0), &[], None);
    // 3: chữ + ảnh chứa chữ.
    add_image_of(
        p,
        &mut doc,
        &scan_src,
        (40.0, 100.0, 400.0, 500.0),
        &[(
            60.0,
            800.0,
            12.0,
            "Đoạn chữ thật ở đầu trang, có sẵn trong file PDF này.",
        )],
        Some(font),
    );
    // 4: hai cột.
    let mut cols: Vec<Line> = Vec::new();
    for i in 0..4 {
        let y = 770.0 - i as f32 * 14.0;
        cols.push((60.0, y, 11.0, "Cột trái dòng có chữ dài"));
        cols.push((320.0, y, 11.0, "Cột phải dòng có chữ dài"));
    }
    add_text_page(&mut doc, font, &cols);
    // 5: bảng.
    let table = [
        ["STT", "Tên hàng", "Số lượng", "Đơn giá"],
        ["1", "Bút bi", "10", "5.000"],
        ["2", "Vở kẻ ngang", "3", "12.000"],
    ];
    let mut t: Vec<Line> = Vec::new();
    for (r, row) in table.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            t.push((60.0 + c as f32 * 120.0, 700.0 - r as f32 * 22.0, 11.0, cell));
        }
    }
    add_text_page(&mut doc, font, &t);
    let path = dir.join("lẫn lộn 2026.pdf");
    doc.save_to_file(&path).unwrap();
    drop(doc);
    // 6: chữ lỗi bảng mã cũ (font thường, chữ gõ TCVN3).
    let path2 = dir.join("loi-dau.pdf");
    let mut d2 = p.create_new_pdf().unwrap();
    let helv = d2.fonts_mut().helvetica();
    add_text_page(
        &mut d2,
        helv,
        &[(
            60.0,
            780.0,
            14.0,
            "Tr\u{AD}êng ®¹i häc Quèc gia Hµ Néi ¸ ¹ µ",
        )],
    );
    d2.save_to_file(&path2).unwrap();
    drop(d2);
    // Ghép trang lỗi dấu vào cuối.
    let mut all = p.load_pdf_from_file(&path, None).unwrap();
    let extra = p.load_pdf_from_file(&path2, None).unwrap();
    all.pages_mut().append(&extra).unwrap();
    let out = dir.join("mau.pdf");
    all.save_to_file(&out).unwrap();
    out
}

#[test]
fn precheck_warns_each_kind_of_page() {
    let Some(p) = pdfium() else { return };
    let dir = TestDir::new("word-real-pre");
    let path = mixed_pdf(p, &dir);
    let pre = precheck_pdf(&path, &opener(p), &CancelToken::new())
        .unwrap()
        .unwrap();
    eprintln!("{:#?}\n{}", pre.warnings, pre.summary());
    assert_eq!(pre.page_count, 6);
    assert!(
        pre.pages_with(WarningKind::Scanned).contains(&2),
        "{}",
        pre.summary()
    );
    assert!(
        pre.pages_with(WarningKind::ImageWithText).contains(&3),
        "{}",
        pre.summary()
    );
    assert!(
        pre.pages_with(WarningKind::MultiColumn).contains(&4),
        "{}",
        pre.summary()
    );
    assert!(
        pre.pages_with(WarningKind::Table).contains(&5),
        "{}",
        pre.summary()
    );
    assert!(
        pre.pages_with(WarningKind::GarbledFont).contains(&6),
        "{}",
        pre.summary()
    );
    let page1: Vec<_> = pre.warnings.iter().filter(|w| w.page == 1).collect();
    assert!(page1.is_empty(), "{page1:?}");
}

#[test]
fn corrupt_pdf_is_refused() {
    let Some(p) = pdfium() else { return };
    let dir = TestDir::new("word-real-corrupt");
    let f = dir.join("hong.pdf");
    std::fs::write(&f, b"%PDF-1.7\nkhong phai pdf").unwrap();
    assert!(precheck_pdf(&f, &opener(p), &CancelToken::new()).is_err());
}

fn ok(out: &str) -> PowerShellOutput {
    PowerShellOutput {
        exit_code: 0,
        output: out.into(),
        error: String::new(),
        timed_out: false,
    }
}

/// "Word giả": chép `result` làm file kết quả và ghi thông tin `info`.
fn fake_word(
    result: PathBuf,
    info: String,
) -> impl Fn(&str, Duration, &CancelToken) -> Result<PowerShellOutput, Error> {
    move |script: &str, _t: Duration, _c: &CancelToken| {
        if !script.contains("Word.Application") {
            return Ok(ok("GONE"));
        }
        std::fs::write(script_path(script, "mark"), "BEFORE|1|\nOWN|9|9\n").unwrap();
        std::fs::copy(&result, script_path(script, "out")).unwrap();
        std::fs::write(script_path(script, "info"), &info).unwrap();
        Ok(ok("PCTOOL_WORD=OWN"))
    }
}

fn numbered_pdf(p: &'static Pdfium, dir: &TestDir, name: &str, third: &str) -> PathBuf {
    let (mut doc, font) = new_doc(p);
    add_text_page(
        &mut doc,
        font,
        &[
            (60.0, 780.0, 14.0, "HỢP ĐỒNG MUA BÁN"),
            (60.0, 750.0, 11.0, "Giá: 12.500.000 đồng"),
        ],
    );
    let items = [
        "Giao hàng ngày 28/11/2026",
        "Thanh toán trong 30 ngày",
        third,
    ];
    let mut l: Vec<Line> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let y = 700.0 - i as f32 * 16.0;
        l.push((60.0, y, 11.0, ["1.", "2.", "3."][i]));
        l.push((85.0, y, 11.0, it));
    }
    add_text_page(&mut doc, font, &l);
    let path = dir.join(name);
    doc.save_to_file(&path).unwrap();
    path
}

const WORD_INFO: &str = r#"{"pages":2,"text":"HỢP ĐỒNG MUA BÁN\rGiá: 12.500.000 đồng\r\fGiao hàng ngày 28/11/2026\rThanh toán trong 30 ngày\rBảo hành 12 tháng\r","lists":[{"start":40,"s":"1.","t":"Giao hàng ngày 28/11/2026\r"},{"start":70,"s":"2.","t":"Thanh toán trong 30 ngày\r"},{"start":99,"s":"3.","t":"Bảo hành 12 tháng\r"}]}"#;

#[test]
fn word_to_pdf_result_is_checked_with_real_pdf() {
    let Some(p) = pdfium() else { return };
    let dir = TestDir::new("word-real-w2p");
    let input = dir.join("Hợp đồng.docx");
    std::fs::write(&input, "goc").unwrap();
    let tmp = dir.join("tam");
    std::fs::create_dir(&tmp).unwrap();
    let good = numbered_pdf(p, &dir, "dung.pdf", "Bảo hành 12 tháng");
    let req = ConvertRequest {
        direction: Direction::WordToPdf,
        input: &input,
        out_dir: &dir.path,
        temp_root: Some(&tmp),
    };
    let word = fake_word(good, WORD_INFO.into());
    let r = convert(
        &req,
        &word as &dyn WordRunner,
        &opener(p),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    eprintln!("{}", r.summary());
    assert_eq!(r.verify.verdict, Verdict::NoIssueFound, "{}", r.summary());
    assert_eq!(r.verify.pdf_pages, Some(2));
    assert!(!r.summary().contains("100%"));

    // PDF kết quả mất số 12 và mất dòng "3.": phải báo nghi lệch.
    let bad = numbered_pdf(p, &dir, "sai.pdf", "Bảo hành tháng");
    let word = fake_word(bad, WORD_INFO.into());
    let r = convert(
        &req,
        &word as &dyn WordRunner,
        &opener(p),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    let s = r.summary();
    eprintln!("{s}");
    assert_eq!(r.verify.verdict, Verdict::Suspect);
    assert!(s.contains("\"12\""), "{s}");
}

#[test]
fn pdf_to_word_checks_against_real_source_pdf() {
    let Some(p) = pdfium() else { return };
    let dir = TestDir::new("word-real-p2w");
    let input = numbered_pdf(p, &dir, "Hợp đồng số 7.pdf", "Bảo hành 12 tháng");
    let tmp = dir.join("tam");
    std::fs::create_dir(&tmp).unwrap();
    let out = dir.join("ra");
    std::fs::create_dir(&out).unwrap();
    let docx = dir.join("gia.docx");
    std::fs::write(&docx, "PK-gia").unwrap();
    let req = ConvertRequest {
        direction: Direction::PdfToWord,
        input: &input,
        out_dir: &out,
        temp_root: Some(&tmp),
    };
    let word = fake_word(docx.clone(), WORD_INFO.into());
    let r = convert(
        &req,
        &word as &dyn WordRunner,
        &opener(p),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    eprintln!("{}", r.summary());
    assert_eq!(r.output, out.join("Hợp đồng số 7.docx"));
    assert_eq!(r.verify.verdict, Verdict::NoIssueFound, "{}", r.summary());
    // Bản Word mất số thứ tự 3 và đổi giá.
    let wrong = WORD_INFO
        .replace("12.500.000", "12.000.000")
        .replace(r#",{"start":99,"s":"3.","t":"Bảo hành 12 tháng\r"}"#, "");
    let word = fake_word(docx, wrong);
    let r = convert(
        &req,
        &word as &dyn WordRunner,
        &opener(p),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    let s = r.summary();
    eprintln!("{s}");
    assert!(s.contains("12.500.000"), "{s}");
    assert!(s.contains("\"3.\""), "{s}");
}

/// Phần dưới đây chạy PowerShell thật, chỉ trên Windows.
#[cfg(windows)]
mod windows {
    use super::*;
    use crate::system::{PowerShellRunner, ScriptRunner};
    use crate::word::job::PowerShellWordRunner;
    use crate::word::script::{
        KillOutcome, ScriptPaths, WordOwner, convert_script, find_own_fn, kill_script,
        kill_script_for,
    };
    use std::process::{Child, Command, Stdio};

    fn ps(script: &str) -> String {
        let r = PowerShellRunner::new(Duration::from_secs(120))
            .run(script, &CancelToken::new())
            .unwrap();
        assert_eq!(r.exit_code, 0, "{}\n{}", r.output, r.error);
        r.output
    }

    /// Cho PowerShell thật đọc (không chạy) đoạn lệnh: phải không có lỗi cú pháp.
    fn assert_parses(dir: &TestDir, name: &str, script: &str) {
        let f = dir.join(name);
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(script.as_bytes());
        std::fs::write(&f, bytes).unwrap();
        let out = ps(&format!(
            "$e = $null; $t = $null\n[void][System.Management.Automation.Language.Parser]::ParseFile([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{}')), [ref]$t, [ref]$e)\n'ERR=' + $e.Count\n$e | ForEach-Object {{ $_.ToString() }}",
            PowerShellRunner::encode(&f.to_string_lossy())
        ));
        assert!(out.contains("ERR=0"), "{name}: {out}");
    }

    #[test]
    fn scripts_parse_in_real_powershell() {
        let dir = TestDir::new("word-real-parse");
        let a = dir.join("a b.docx");
        for d in [Direction::WordToPdf, Direction::PdfToWord] {
            let s = convert_script(
                d,
                &ScriptPaths {
                    input: &a,
                    output: &a,
                    info: &a,
                    marker: &a,
                },
            );
            assert_parses(&dir, &format!("chuyen-{:?}.ps1", d), &s);
        }
        let own = kill_script(&WordOwner::Own {
            pid: 123,
            start_ticks: 456,
        })
        .unwrap();
        assert_parses(&dir, "dong.ps1", &own);
        let unknown = kill_script(&WordOwner::Unknown {
            since: 1,
            before: vec![],
        })
        .unwrap();
        assert_parses(&dir, "dong-chua-ro.ps1", &unknown);
    }

    /// "PCTWORDTEST.EXE" giả: bản chép của cmd.exe, chờ ở chế độ /k với stdin giữ mở.
    fn fake_winword(dir: &TestDir, automation: bool) -> Child {
        let exe = dir.join("PCTWORDTEST.EXE");
        if !exe.is_file() {
            std::fs::copy(
                crate::system::process::windows_path(r"System32\cmd.exe"),
                &exe,
            )
            .unwrap();
        }
        let mut c = Command::new(&exe);
        c.args(["/k", "rem"]);
        if automation {
            c.args(["/Automation", "-Embedding"]);
        }
        c.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn start_ticks(pid: u32) -> i64 {
        ps(&format!(
            "(Get-Process -Id {pid}).StartTime.ToUniversalTime().Ticks"
        ))
        .trim()
        .parse()
        .unwrap()
    }

    fn now_ticks() -> i64 {
        ps("[DateTime]::UtcNow.AddSeconds(-2).Ticks")
            .trim()
            .parse()
            .unwrap()
    }

    fn kill(owner: &WordOwner) -> KillOutcome {
        KillOutcome::parse(&ps(&kill_script_for(owner, "PCTWORDTEST").unwrap())).unwrap()
    }

    fn alive(c: &mut Child) -> bool {
        c.try_wait().unwrap().is_none()
    }

    /// Tất cả trong một test để các "WINWORD" giả không chạy song song làm nhiễu nhau.
    #[test]
    fn closes_only_the_recorded_word_process() {
        let dir = TestDir::new("word-real-kill");
        let since = now_ticks();
        let finder = find_own_fn("PCTWORDTEST");

        // Tìm Word mới có /Automation.
        let mut a = fake_winword(&dir, true);
        let found = ps(&format!(
            "{finder}\n$p = Find-PcToolWord @() {since}\nif ($p) {{ $p.Id }} else {{ 'NULL' }}"
        ));
        assert_eq!(found.trim(), a.id().to_string());
        // Có trong danh sách "có trước" thì không phải của mình.
        let found = ps(&format!(
            "{finder}\n$p = Find-PcToolWord @({}) {since}\nif ($p) {{ $p.Id }} else {{ 'NULL' }}",
            a.id()
        ));
        assert_eq!(found.trim(), "NULL");

        // Sai giờ khởi động (số PID bị dùng lại): không đóng.
        let t = start_ticks(a.id());
        assert_eq!(
            kill(&WordOwner::Own {
                pid: a.id(),
                start_ticks: t + 1
            }),
            KillOutcome::NotOurs
        );
        assert!(alive(&mut a));

        // Word không có /Automation (người dùng tự mở): không đóng dù đúng số và giờ.
        let mut user = fake_winword(&dir, false);
        let ut = start_ticks(user.id());
        assert_eq!(
            kill(&WordOwner::Own {
                pid: user.id(),
                start_ticks: ut
            }),
            KillOutcome::NotOurs
        );
        assert!(alive(&mut user));

        // Hai Word tự động mới: không chắc cái nào, không đóng gì.
        let mut b = fake_winword(&dir, true);
        assert_eq!(
            kill(&WordOwner::Unknown {
                since,
                before: vec![]
            }),
            KillOutcome::Ambiguous
        );
        assert!(alive(&mut a) && alive(&mut b));
        let _ = b.kill();
        let _ = b.wait();

        // Đúng tiến trình đã ghi: đóng được.
        assert_eq!(
            kill(&WordOwner::Own {
                pid: a.id(),
                start_ticks: t
            }),
            KillOutcome::Killed
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(!alive(&mut a));
        assert!(alive(&mut user), "Word của người dùng phải còn nguyên");

        // Chỉ biết danh sách có trước: tìm đúng một Word tự động mới thì đóng.
        let mut c = fake_winword(&dir, true);
        assert_eq!(
            kill(&WordOwner::Unknown {
                since,
                before: vec![user.id()]
            }),
            KillOutcome::Killed
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(!alive(&mut c));
        assert!(alive(&mut user));
        // Đã thoát rồi thì báo GONE.
        assert_eq!(
            kill(&WordOwner::Own {
                pid: a.id(),
                start_ticks: t
            }),
            KillOutcome::Gone
        );
        let _ = user.kill();
        let _ = user.wait();
    }

    /// Chạy thật đoạn chuyển. Máy CI không có Word: phải báo "chưa cài Microsoft Word", không để
    /// lại file dở, không có câu báo đóng Word.
    #[test]
    fn real_run_without_word_reports_and_cleans_up() {
        let dir = TestDir::new("word-real-noword");
        let input = dir.join("Thử nghiệm.docx");
        std::fs::write(&input, "khong phai docx").unwrap();
        let tmp = dir.join("tam");
        std::fs::create_dir(&tmp).unwrap();
        let out = dir.join("ra");
        std::fs::create_dir(&out).unwrap();
        let req = ConvertRequest {
            direction: Direction::WordToPdf,
            input: &input,
            out_dir: &out,
            temp_root: Some(&tmp),
        };
        let pdf = |_: &Path| -> Result<Box<dyn PdfSource>, PdfOpenError> {
            Err(PdfOpenError::LibraryMissing("không dùng".into()))
        };
        let r = convert(
            &req,
            &PowerShellWordRunner,
            &pdf,
            &CancelToken::new(),
            &mut |_| {},
        );
        eprintln!("{r:?}");
        if std::env::var_os("GITHUB_ACTIONS").is_some() {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("chưa cài Microsoft Word"), "{e}");
            assert!(!e.contains("Task Manager"), "{e}");
            assert!(std::fs::read_dir(&out).unwrap().next().is_none());
        } else if let Ok(res) = r {
            // Máy có Word thật: chỉ dọn file vừa tạo.
            let _ = std::fs::remove_file(res.output);
        }
        assert!(std::fs::read_dir(&tmp).unwrap().next().is_none());
        assert_eq!(std::fs::read(&input).unwrap(), b"khong phai docx");
    }
}
