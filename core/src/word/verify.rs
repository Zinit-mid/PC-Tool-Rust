//! Kiểm tra sau khi chuyển: so số trang, chữ, các con số, số thứ tự đầu dòng giữa bản Word và
//! bản PDF, ở mức kiểm tra được. KHÔNG BAO GIỜ khẳng định "giữ nguyên 100%": bố cục, hình ảnh,
//! phông chữ không kiểm tra được, và phép so chữ chỉ là ước lượng.

use std::collections::HashMap;

use serde::{Deserialize, Deserializer};

use super::input::Direction;
use super::precheck::{PageInfo, page_list};
use super::text::{is_number, line_markers, list_marker, words};

/// Một đoạn danh sách có số thứ tự tự động trong Word.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ListEntry {
    #[serde(default)]
    pub start: i64,
    /// Số thứ tự Word tự đánh ("1.", "a)"...).
    #[serde(default)]
    pub s: String,
    /// Đầu đoạn chữ (tối đa 40 ký tự), để tìm vị trí trong `text`.
    #[serde(default)]
    pub t: String,
}

/// Thông tin Word ghi ra file JSON sau khi chuyển.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct WordInfo {
    /// Số trang theo Word.
    #[serde(default)]
    pub pages: Option<u32>,
    /// Chữ của tài liệu (Word không để số thứ tự tự động ở đây).
    #[serde(default)]
    pub text: String,
    #[serde(default, deserialize_with = "one_or_many")]
    pub lists: Vec<ListEntry>,
    /// Lỗi khi lấy thông tin (file vẫn có thể đã chuyển xong).
    #[serde(default)]
    pub error: Option<String>,
}

/// PowerShell 5.1 có lúc ghi mảng một phần tử thành một đối tượng: nhận cả hai.
fn one_or_many<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ListEntry>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        Many(Vec<ListEntry>),
        One(ListEntry),
        Null(()),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::Many(v) => v,
        OneOrMany::One(e) => vec![e],
        OneOrMany::Null(()) => vec![],
    })
}

/// Giới hạn kích thước file JSON đọc vào (chữ của một tài liệu rất dài vẫn dưới mức này).
pub const MAX_INFO_BYTES: u64 = 64 * 1024 * 1024;

impl WordInfo {
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text.trim_start_matches('\u{FEFF}'))
            .map_err(|e| format!("Thông tin Word trả về không đọc được: {e}"))
    }

    /// Số thứ tự đầu dòng theo thứ tự trong tài liệu: số gõ tay ở đầu đoạn và số Word tự đánh.
    pub fn markers(&self) -> Vec<String> {
        let mut seq: Vec<(usize, usize, String)> = line_markers(&self.text)
            .into_iter()
            .map(|(p, m)| (p, 0, m))
            .collect();
        let mut cursor = 0;
        for (k, e) in self.lists.iter().enumerate() {
            let Some(m) = list_marker(&e.s) else { continue };
            let snippet =
                e.t.trim_matches(|c: char| c.is_whitespace() || c.is_control());
            let mut pos = cursor;
            if snippet.chars().count() >= 3 {
                if let Some(found) = self.text.get(cursor..).and_then(|t| t.find(snippet)) {
                    pos = cursor + found;
                    cursor = pos + snippet.len();
                }
            }
            seq.push((pos, k + 1, m));
        }
        seq.sort_by_key(|(p, k, _)| (*p, *k));
        seq.into_iter().map(|(_, _, m)| m).collect()
    }
}

/// Một chỗ nghi lệch.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    /// Trang PDF liên quan (nếu biết).
    pub page: Option<usize>,
    pub text: String,
    /// Chỗ lệch quan trọng (số trang Word → PDF, con số, số thứ tự).
    pub important: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Không thấy chỗ lệch trong những gì kiểm tra được.
    NoIssueFound,
    /// Có chỗ nghi lệch.
    Suspect,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerifyReport {
    pub verdict: Verdict,
    pub word_pages: Option<u32>,
    pub pdf_pages: Option<usize>,
    /// Số từ đã so và số từ tìm thấy ở bên kia.
    pub checked_words: usize,
    pub found_words: usize,
    pub issues: Vec<Issue>,
    /// Những gì không kiểm tra được.
    pub not_checked: Vec<String>,
}

/// Câu luôn kèm theo kết quả kiểm tra.
pub const LIMITS_NOTE: &str =
    "Bố cục, hình ảnh, phông chữ chưa kiểm tra được, hãy mở file xem lại.";

impl VerifyReport {
    pub fn summary(&self) -> String {
        let mut s = String::new();
        match self.verdict {
            Verdict::NoIssueFound => {
                s.push_str("Không thấy chỗ lệch trong những gì kiểm tra được");
                let mut what = Vec::new();
                if let (Some(w), Some(p)) = (self.word_pages, self.pdf_pages) {
                    what.push(format!("số trang (Word {w}, PDF {p})"));
                }
                if self.checked_words > 0 {
                    what.push(format!(
                        "chữ (tìm thấy {}/{} từ)",
                        self.found_words, self.checked_words
                    ));
                    what.push("các con số".into());
                    what.push("số thứ tự đầu dòng".into());
                }
                if !what.is_empty() {
                    s.push_str(": ");
                    s.push_str(&what.join(", "));
                }
                s.push('.');
            }
            Verdict::Suspect => {
                s.push_str("Có chỗ nghi lệch, hãy mở file xem lại:");
                const SHOW: usize = 30;
                let mut sorted: Vec<&Issue> = self.issues.iter().collect();
                sorted.sort_by_key(|i| !i.important);
                for i in sorted.iter().take(SHOW) {
                    s.push_str("\n- ");
                    s.push_str(&i.text);
                }
                if self.issues.len() > SHOW {
                    s.push_str(&format!(
                        "\n- ... và {} chỗ khác.",
                        self.issues.len() - SHOW
                    ));
                }
                if self.checked_words > 0 {
                    s.push_str(&format!(
                        "\nChữ: tìm thấy {}/{} từ đã so.",
                        self.found_words, self.checked_words
                    ));
                }
            }
        }
        for n in &self.not_checked {
            s.push('\n');
            s.push_str(n);
        }
        s.push('\n');
        s.push_str(LIMITS_NOTE);
        s
    }
}

/// Trang nào thiếu từ quá ngưỡng này (và thiếu ít nhất 3 từ) thì báo.
const PAGE_MISSING_RATIO: f32 = 0.05;
const MIN_MISSING_WORDS: usize = 3;
/// Toàn file thiếu quá ngưỡng này thì báo.
const TOTAL_MISSING_RATIO: f32 = 0.02;
/// Mỗi trang liệt kê tối đa bấy nhiêu từ / số thiếu.
const SHOW_PER_PAGE: usize = 8;

fn bag(words: impl IntoIterator<Item = String>) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for w in words {
        *m.entry(w).or_insert(0) += 1;
    }
    m
}

/// Lấy từ ra khỏi túi; `false` nếu không còn.
fn take(bag: &mut HashMap<String, usize>, w: &str) -> bool {
    match bag.get_mut(w) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    }
}

fn quote_list(items: &[String]) -> String {
    let shown: Vec<String> = items
        .iter()
        .take(SHOW_PER_PAGE)
        .map(|w| format!("\"{w}\""))
        .collect();
    if items.len() > SHOW_PER_PAGE {
        format!("{}... ({} chỗ)", shown.join(", "), items.len())
    } else {
        shown.join(", ")
    }
}

/// Một nhóm từ cần tìm (một trang PDF, hoặc cả tài liệu Word).
struct Group {
    page: Option<usize>,
    words: Vec<String>,
    markers: Vec<String>,
}

fn where_(page: Option<usize>) -> String {
    page.map(|p| format!("Trang {p}: ")).unwrap_or_default()
}

/// So các nhóm `expected` với chữ `actual` của file bên kia.
fn compare(
    expected: &[Group],
    actual_words: Vec<String>,
    actual_markers: &[String],
    other: &str,
    issues: &mut Vec<Issue>,
) -> (usize, usize) {
    let mut pool = bag(actual_words);
    let (mut checked, mut found) = (0, 0);
    for g in expected {
        let mut missing = Vec::new();
        let mut missing_numbers = Vec::new();
        for w in &g.words {
            checked += 1;
            if take(&mut pool, w) {
                found += 1;
            } else if is_number(w) {
                missing_numbers.push(w.clone());
            } else {
                missing.push(w.clone());
            }
        }
        if !missing_numbers.is_empty() {
            issues.push(Issue {
                page: g.page,
                text: format!(
                    "{}Số không thấy trong {other}: {}",
                    where_(g.page),
                    quote_list(&missing_numbers)
                ),
                important: true,
            });
        }
        let n = g.words.len().max(1);
        if missing.len() >= MIN_MISSING_WORDS
            && missing.len() as f32 / n as f32 > PAGE_MISSING_RATIO
        {
            issues.push(Issue {
                page: g.page,
                text: format!(
                    "{}{} từ không thấy trong {other}, ví dụ: {}",
                    where_(g.page),
                    missing.len(),
                    quote_list(&missing)
                ),
                important: false,
            });
        }
    }

    // Số thứ tự đầu dòng: phải có đủ và theo đúng thứ tự.
    let mut ptr = 0;
    let mut marker_missing: HashMap<Option<usize>, Vec<String>> = HashMap::new();
    let mut marker_order: HashMap<Option<usize>, Vec<String>> = HashMap::new();
    for g in expected {
        for m in &g.markers {
            if let Some(i) = actual_markers[ptr..].iter().position(|a| a == m) {
                ptr += i + 1;
            } else if actual_markers.contains(m) {
                marker_order.entry(g.page).or_default().push(m.clone());
            } else {
                marker_missing.entry(g.page).or_default().push(m.clone());
            }
        }
    }
    for g in expected {
        if let Some(v) = marker_missing.remove(&g.page) {
            issues.push(Issue {
                page: g.page,
                text: format!(
                    "{}Số thứ tự đầu dòng không thấy trong {other}: {}",
                    where_(g.page),
                    quote_list(&v)
                ),
                important: true,
            });
        }
        if let Some(v) = marker_order.remove(&g.page) {
            issues.push(Issue {
                page: g.page,
                text: format!(
                    "{}Số thứ tự đầu dòng có nhưng sai thứ tự trong {other}: {}",
                    where_(g.page),
                    quote_list(&v)
                ),
                important: true,
            });
        }
    }
    (checked, found)
}

fn pdf_markers(pages: &[PageInfo]) -> Vec<String> {
    pages
        .iter()
        .flat_map(|p| line_markers(&p.text).into_iter().map(|(_, m)| m))
        .collect()
}

/// So bản Word và bản PDF. `pdf`: các trang PDF (đầu vào khi PDF → Word, kết quả khi Word → PDF);
/// `None` khi không đọc được PDF (chưa có thư viện đọc PDF).
pub fn verify(dir: Direction, word: &WordInfo, pdf: Option<&[PageInfo]>) -> VerifyReport {
    if dir == Direction::PdfLayout {
        return VerifyReport {
            verdict: Verdict::NoIssueFound,
            word_pages: word.pages,
            pdf_pages: pdf.map(|pages| pages.len()),
            checked_words: 0,
            found_words: 0,
            issues: vec![],
            not_checked: vec!["Mỗi trang là một ảnh màu. Đã kiểm tra số trang khi dựng, chưa đối chiếu hình ảnh và nội dung.".into()],
        };
    }
    let mut issues = Vec::new();
    let mut not_checked = Vec::new();
    let (mut checked, mut found) = (0, 0);
    if let Some(e) = &word.error {
        not_checked.push(format!("Word không trả về đủ thông tin để so ({e})."));
    }
    let Some(pages) = pdf else {
        not_checked.push(
            "Chưa có thư viện đọc PDF nên chưa so được số trang và chữ. Bấm \"Tải thư viện đọc PDF\" ở mục Đọc chữ."
                .into(),
        );
        return VerifyReport {
            verdict: if issues.is_empty() {
                Verdict::NoIssueFound
            } else {
                Verdict::Suspect
            },
            word_pages: word.pages,
            pdf_pages: None,
            checked_words: 0,
            found_words: 0,
            issues,
            not_checked,
        };
    };

    if let Some(w) = word.pages {
        let p = pages.len();
        if w as usize != p {
            issues.push(match dir {
                Direction::WordToPdf => Issue {
                    page: None,
                    text: format!(
                        "Số trang khác nhau: Word tính {w} trang, file PDF có {p} trang."
                    ),
                    important: true,
                },
                Direction::PdfToWord | Direction::PdfLayout | Direction::PdfMath => Issue {
                    page: None,
                    text: format!(
                        "Word dàn lại trang: PDF có {p} trang, bản Word có {w} trang (chênh {}).",
                        (w as i64 - p as i64).abs()
                    ),
                    important: false,
                },
            });
        }
    } else if word.error.is_none() {
        not_checked.push("Word không báo số trang nên chưa so được số trang.".into());
    }

    let unreadable: Vec<usize> = pages
        .iter()
        .filter(|p| !p.text_checkable())
        .map(|p| p.number)
        .collect();
    let has_word_text = word.error.is_none();
    if has_word_text {
        match dir {
            Direction::PdfToWord | Direction::PdfLayout | Direction::PdfMath => {
                let groups: Vec<Group> = pages
                    .iter()
                    .filter(|p| p.text_checkable())
                    .map(|p| Group {
                        page: Some(p.number),
                        words: words(&p.text),
                        markers: line_markers(&p.text).into_iter().map(|(_, m)| m).collect(),
                    })
                    .collect();
                let mut actual = words(&word.text);
                // Số thứ tự Word tự đánh không nằm trong chữ: thêm vào để so.
                actual.extend(word.lists.iter().flat_map(|e| words(&e.s)));
                (checked, found) =
                    compare(&groups, actual, &word.markers(), "bản Word", &mut issues);
                if !unreadable.is_empty() {
                    not_checked.push(format!(
                        "Không so chữ được ở trang scan / lỗi font / không đọc được: {}.",
                        page_list(&unreadable)
                    ));
                }
            }
            Direction::WordToPdf => {
                let mut expected = words(&word.text);
                expected.extend(word.lists.iter().flat_map(|e| words(&e.s)));
                let groups = [Group {
                    page: None,
                    words: expected,
                    markers: word.markers(),
                }];
                let actual: Vec<String> = pages.iter().flat_map(|p| words(&p.text)).collect();
                (checked, found) = compare(
                    &groups,
                    actual,
                    &pdf_markers(pages),
                    "file PDF",
                    &mut issues,
                );
            }
        }
        if checked > 0 && (checked - found) as f32 / checked as f32 > TOTAL_MISSING_RATIO {
            let has_word_issue = issues.iter().any(|i| i.text.contains("từ không thấy"));
            if !has_word_issue {
                issues.push(Issue {
                    page: None,
                    text: format!(
                        "{} trên {} từ không tìm thấy ở file bên kia.",
                        checked - found,
                        checked
                    ),
                    important: false,
                });
            }
        }
    }

    VerifyReport {
        verdict: if issues.is_empty() {
            Verdict::NoIssueFound
        } else {
            Verdict::Suspect
        },
        word_pages: word.pages,
        pdf_pages: Some(pages.len()),
        checked_words: checked,
        found_words: found,
        issues,
        not_checked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::classify::PageMethod;
    use crate::word::precheck::test_support::info;

    fn word(pages: u32, text: &str, lists: &[(&str, &str)]) -> WordInfo {
        WordInfo {
            pages: Some(pages),
            text: text.into(),
            lists: lists
                .iter()
                .map(|(s, t)| ListEntry {
                    start: 0,
                    s: s.to_string(),
                    t: t.to_string(),
                })
                .collect(),
            error: None,
        }
    }

    const P1: &str = "HỢP ĐỒNG MUA BÁN\nBên A: Công ty Hà Nội\nGiá: 12.500.000 đồng";
    const P2: &str =
        "1. Giao hàng ngày 28/11/2026\n2. Thanh toán trong 30 ngày\n3. Bảo hành 12 tháng";

    fn pdf_pages() -> Vec<PageInfo> {
        vec![
            info(1, PageMethod::TextLayer, P1),
            info(2, PageMethod::TextLayer, P2),
        ]
    }

    #[test]
    fn parse_word_info_from_powershell_json() {
        let j = "\u{FEFF}{\"pages\":2,\"text\":\"a\\rb\\u0007\",\"lists\":{\"start\":3,\"s\":\"1.\",\"t\":\"Giao\"}}";
        let w = WordInfo::parse(j).unwrap();
        assert_eq!(w.pages, Some(2));
        assert_eq!(w.text, "a\rb\u{7}");
        assert_eq!(w.lists.len(), 1);
        let many =
            WordInfo::parse(r#"{"pages":1,"text":"","lists":[{"s":"1."},{"s":"2."}]}"#).unwrap();
        assert_eq!(many.lists.len(), 2);
        let none = WordInfo::parse(r#"{"pages":1,"text":"","lists":null}"#).unwrap();
        assert!(none.lists.is_empty());
        let err = WordInfo::parse(r#"{"error":"hỏng"}"#).unwrap();
        assert_eq!(err.error.as_deref(), Some("hỏng"));
        assert!(WordInfo::parse("không phải json").is_err());
    }

    #[test]
    fn markers_merge_typed_and_automatic_numbering_in_order() {
        let w = word(
            1,
            "Mở đầu\rGiao hàng\rThanh toán\rGhi chú\ra) Mục phụ\r",
            &[
                ("1.", "Giao hàng\r"),
                ("2.", "Thanh toán\r"),
                ("•", "Ghi chú\r"),
            ],
        );
        assert_eq!(w.markers(), ["1.", "2.", "a)"]);
    }

    #[test]
    fn pdf_to_word_match_reports_no_issue_but_never_100_percent() {
        let w = word(
            2,
            "HỢP ĐỒNG MUA BÁN\rBên A: Công ty Hà Nội\rGiá: 12.500.000 đồng\rGiao hàng ngày 28/11/2026\rThanh toán trong 30 ngày\rBảo hành 12 tháng\r",
            &[
                ("1.", "Giao hàng ngày 28/11/2026"),
                ("2.", "Thanh toán trong 30 ngày"),
                ("3.", "Bảo hành 12 tháng"),
            ],
        );
        let r = verify(Direction::PdfToWord, &w, Some(&pdf_pages()));
        assert_eq!(r.verdict, Verdict::NoIssueFound, "{}", r.summary());
        assert_eq!(r.checked_words, r.found_words);
        let s = r.summary();
        assert!(s.contains("Không thấy chỗ lệch trong những gì kiểm tra được"));
        assert!(s.contains(LIMITS_NOTE));
        assert!(!s.contains("100%"));
        assert!(!s.to_lowercase().contains("giữ nguyên"));
    }

    #[test]
    fn changed_number_and_missing_numbering_are_important() {
        let w = word(
            2,
            "HỢP ĐỒNG MUA BÁN\rBên A: Công ty Hà Nội\rGiá: 12.000.000 đồng\rGiao hàng ngày 28/11/2026\rThanh toán trong 30 ngày\rBảo hành 12 tháng\r",
            &[("1.", "Giao hàng"), ("2.", "Thanh toán")],
        );
        let r = verify(Direction::PdfToWord, &w, Some(&pdf_pages()));
        assert_eq!(r.verdict, Verdict::Suspect);
        let s = r.summary();
        assert!(
            s.contains("Trang 1: Số không thấy trong bản Word: \"12.500.000\""),
            "{s}"
        );
        assert!(
            s.contains("Trang 2: Số thứ tự đầu dòng không thấy trong bản Word: \"3.\""),
            "{s}"
        );
        assert!(r.issues.iter().filter(|i| i.important).count() >= 2);
    }

    #[test]
    fn numbering_out_of_order_is_reported() {
        let w = word(
            2,
            &format!(
                "{}\r{}",
                P1.replace('\n', "\r"),
                "2. Thanh toán trong 30 ngày\r1. Giao hàng ngày 28/11/2026\r3. Bảo hành 12 tháng\r"
            ),
            &[],
        );
        let r = verify(Direction::PdfToWord, &w, Some(&pdf_pages()));
        let s = r.summary();
        assert!(s.contains("sai thứ tự"), "{s}");
    }

    #[test]
    fn missing_words_and_page_count_difference() {
        let w = word(3, "HỢP ĐỒNG\r1. Giao hàng ngày 28/11/2026 2. 3.", &[]);
        let r = verify(Direction::PdfToWord, &w, Some(&pdf_pages()));
        let s = r.summary();
        assert!(
            s.contains("Word dàn lại trang: PDF có 2 trang, bản Word có 3 trang"),
            "{s}"
        );
        assert!(
            s.contains("Trang 1:") && s.contains("từ không thấy trong bản Word"),
            "{s}"
        );
        assert!(r.found_words < r.checked_words);
    }

    #[test]
    fn scanned_pages_are_listed_as_not_checked() {
        let mut pages = pdf_pages();
        pages.push(info(3, PageMethod::FullOcr, ""));
        let w = word(3, &format!("{}\r{}", P1, P2), &[]);
        let r = verify(Direction::PdfToWord, &w, Some(&pages));
        assert_eq!(r.verdict, Verdict::NoIssueFound, "{}", r.summary());
        assert!(
            r.summary()
                .contains("Không so chữ được ở trang scan / lỗi font / không đọc được: 3")
        );
    }

    #[test]
    fn word_to_pdf_page_count_must_match() {
        let w = word(3, &format!("{}\r{}", P1, P2), &[]);
        let r = verify(Direction::WordToPdf, &w, Some(&pdf_pages()));
        assert_eq!(r.verdict, Verdict::Suspect);
        let i = &r.issues[0];
        assert!(i.important);
        assert!(i.text.contains("Word tính 3 trang, file PDF có 2 trang"));
    }

    #[test]
    fn word_to_pdf_checks_word_text_and_automatic_numbers_in_pdf() {
        // Word: số thứ tự tự động nằm riêng trong `lists`; PDF in ra số đó ở đầu dòng.
        let w = word(
            2,
            "HỢP ĐỒNG MUA BÁN\rBên A: Công ty Hà Nội\rGiá: 12.500.000 đồng\rGiao hàng ngày 28/11/2026\rThanh toán trong 30 ngày\rBảo hành 12 tháng\r",
            &[
                ("1.", "Giao hàng ngày"),
                ("2.", "Thanh toán"),
                ("3.", "Bảo hành"),
            ],
        );
        let ok = verify(Direction::WordToPdf, &w, Some(&pdf_pages()));
        assert_eq!(ok.verdict, Verdict::NoIssueFound, "{}", ok.summary());
        // PDF có thêm chữ ở đầu/chân trang (số trang): không tính là lệch.
        let mut with_footer = pdf_pages();
        with_footer[0].text.push_str("\nTrang 1/2");
        assert_eq!(
            verify(Direction::WordToPdf, &w, Some(&with_footer)).verdict,
            Verdict::NoIssueFound
        );
        // PDF thiếu một số.
        let mut bad = pdf_pages();
        bad[1].text = bad[1].text.replace("30 ngày", "ngày");
        let r = verify(Direction::WordToPdf, &w, Some(&bad));
        assert!(
            r.summary().contains("Số không thấy trong file PDF: \"30\""),
            "{}",
            r.summary()
        );
    }

    #[test]
    fn decomposed_accents_do_not_cause_false_alarms() {
        let w = word(
            1,
            "Tie\u{302}\u{301}ng Vie\u{323}\u{302}t co\u{301} da\u{302}\u{301}u",
            &[],
        );
        let pages = vec![info(1, PageMethod::TextLayer, "Tiếng Việt có dấu")];
        let r = verify(Direction::PdfToWord, &w, Some(&pages));
        assert_eq!(r.verdict, Verdict::NoIssueFound, "{}", r.summary());
    }

    #[test]
    fn without_pdf_library_says_what_was_not_checked() {
        let r = verify(Direction::WordToPdf, &word(1, "a", &[]), None);
        let s = r.summary();
        assert!(s.contains("chưa so được số trang và chữ"), "{s}");
        assert!(s.contains(LIMITS_NOTE));
        let e = WordInfo {
            error: Some("lỗi COM".into()),
            ..Default::default()
        };
        let r = verify(Direction::PdfToWord, &e, Some(&pdf_pages()));
        assert!(r.summary().contains("Word không trả về đủ thông tin"));
        assert_eq!(r.checked_words, 0);
    }
}
