//! Chuẩn hóa chữ để so sánh: gộp dấu tiếng Việt tổ hợp thành dựng sẵn, bỏ khác biệt hoa/thường,
//! dấu câu bao quanh, gạch nối ngắt dòng; tách từ, số, số thứ tự đầu dòng.
//! Tự viết bảng dấu tiếng Việt (không thêm thư viện).

/// Các hàng nguyên âm: [gốc, huyền, sắc, ngã, hỏi, nặng].
const ROWS: [&str; 24] = [
    "aàáãảạ",
    "ăằắẵẳặ",
    "âầấẫẩậ",
    "eèéẽẻẹ",
    "êềếễểệ",
    "iìíĩỉị",
    "oòóõỏọ",
    "ôồốỗổộ",
    "ơờớỡởợ",
    "uùúũủụ",
    "ưừứữửự",
    "yỳýỹỷỵ",
    "AÀÁÃẢẠ",
    "ĂẰẮẴẲẶ",
    "ÂẦẤẪẨẬ",
    "EÈÉẼẺẸ",
    "ÊỀẾỄỂỆ",
    "IÌÍĨỈỊ",
    "OÒÓÕỎỌ",
    "ÔỒỐỖỔỘ",
    "ƠỜỚỠỞỢ",
    "UÙÚŨỦỤ",
    "ƯỪỨỮỬỰ",
    "YỲÝỸỶỴ",
];

/// Dấu thanh tổ hợp theo thứ tự cột của [`ROWS`].
const TONES: [char; 5] = ['\u{300}', '\u{301}', '\u{303}', '\u{309}', '\u{323}'];

fn is_combining(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F)
}

/// Gắn dấu mũ / trăng / móc vào nguyên âm gốc.
fn with_modifier(base: char, m: char) -> Option<char> {
    Some(match (base, m) {
        ('a', '\u{306}') => 'ă',
        ('a', '\u{302}') => 'â',
        ('e', '\u{302}') => 'ê',
        ('o', '\u{302}') => 'ô',
        ('o', '\u{31B}') => 'ơ',
        ('u', '\u{31B}') => 'ư',
        ('A', '\u{306}') => 'Ă',
        ('A', '\u{302}') => 'Â',
        ('E', '\u{302}') => 'Ê',
        ('O', '\u{302}') => 'Ô',
        ('O', '\u{31B}') => 'Ơ',
        ('U', '\u{31B}') => 'Ư',
        _ => return None,
    })
}

/// Ghép một chữ cái gốc với các dấu tổ hợp theo sau. Không ghép được thì giữ nguyên.
fn compose(base: char, marks: &[char], out: &mut String) {
    let mut b = base;
    let mut tone = None;
    let mut rest = Vec::new();
    for &m in marks {
        if let Some(t) = TONES.iter().position(|&t| t == m) {
            if tone.is_none() {
                tone = Some(t);
                continue;
            }
        } else if let Some(nb) = with_modifier(b, m) {
            b = nb;
            continue;
        }
        rest.push(m);
    }
    if let Some(t) = tone {
        match ROWS.iter().find(|r| r.starts_with(b)) {
            Some(row) => b = row.chars().nth(t + 1).unwrap_or(b),
            None => rest.insert(0, TONES[t]),
        }
    }
    out.push(b);
    out.extend(rest);
}

/// Đổi dấu tiếng Việt tổ hợp (nguyên âm + dấu rời) thành ký tự dựng sẵn. Chữ khác giữ nguyên.
pub fn compose_vietnamese(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let mut marks = Vec::new();
        while let Some(&m) = chars.peek() {
            if !is_combining(m) {
                break;
            }
            marks.push(m);
            chars.next();
        }
        if marks.is_empty() {
            out.push(c);
        } else {
            compose(c, &marks, &mut out);
        }
    }
    out
}

/// Đổi ký tự trình bày (chữ ghép fi/fl, gạch mềm, dấu cách lạ) về dạng thường.
fn plain_char(c: char, out: &mut String) {
    match c {
        '\u{AD}' | '\u{200B}' | '\u{FEFF}' => {}
        '\u{FB00}' => out.push_str("ff"),
        '\u{FB01}' => out.push_str("fi"),
        '\u{FB02}' => out.push_str("fl"),
        '\u{FB03}' => out.push_str("ffi"),
        '\u{FB04}' => out.push_str("ffl"),
        '\u{2010}' | '\u{2011}' => out.push('-'),
        c if c.is_whitespace() || c.is_control() => out.push(' '),
        c => out.push(c),
    }
}

/// Bỏ dấu câu ở hai đầu một từ ("(Hà," → "Hà").
fn trim_punct(w: &str) -> &str {
    w.trim_matches(|c: char| !c.is_alphanumeric())
}

/// Các dòng của văn bản (Word dùng \r, \v, \f, \a làm ngắt đoạn / dòng / ô bảng).
fn lines(s: &str) -> impl Iterator<Item = &str> {
    s.split(['\r', '\n', '\u{0B}', '\u{0C}', '\u{07}'])
}

/// Tách từ để so sánh: chữ thường, dấu dựng sẵn, bỏ dấu câu hai đầu. Từ bị ngắt bằng gạch nối ở
/// cuối dòng ("thông-" + "tin") được nối lại.
pub fn words(s: &str) -> Vec<String> {
    let composed = compose_vietnamese(s);
    let mut out: Vec<String> = Vec::new();
    let mut carry: Option<String> = None;
    for line in lines(&composed) {
        let mut plain = String::with_capacity(line.len());
        line.chars().for_each(|c| plain_char(c, &mut plain));
        let toks: Vec<&str> = plain.split_whitespace().collect();
        for (i, t) in toks.iter().enumerate() {
            let mut t = t.to_string();
            if let Some(c) = carry.take() {
                if t.starts_with(|ch: char| ch.is_ascii_lowercase()) {
                    t = format!("{c}{t}");
                } else {
                    out.push(c.to_lowercase());
                }
            }
            let last = i + 1 == toks.len();
            // Chỉ nối từ tiếng Anh bị ngắt ("infor-" + "mation"); tiếng Việt không ngắt âm tiết
            // bằng gạch nối nên "Thông-" cuối dòng giữ là một từ riêng.
            if last && t.len() > 2 && t.ends_with('-') && !t.ends_with("--") {
                let stem = t.trim_end_matches('-');
                if stem.chars().all(|c| c.is_ascii_alphabetic()) {
                    carry = Some(stem.to_string());
                    continue;
                }
            }
            let w = trim_punct(&t).to_lowercase();
            if !w.is_empty() {
                out.push(w);
            }
        }
    }
    if let Some(c) = carry {
        let w = trim_punct(&c).to_lowercase();
        if !w.is_empty() {
            out.push(w);
        }
    }
    out
}

/// Từ có chữ số (giá tiền, ngày, mã số...).
pub fn is_number(w: &str) -> bool {
    w.chars().any(|c| c.is_ascii_digit())
}

fn is_roman(s: &str) -> bool {
    !s.is_empty() && s.len() <= 6 && s.chars().all(|c| "ivxlcIVXLC".contains(c))
}

/// Từ đầu dòng có phải số thứ tự danh sách không: `1.` `2)` `1.2.` `a)` `b.` `IV.` `(3)` `(c)`.
/// Trả về dạng chuẩn (chữ thường) hoặc `None`.
pub fn list_marker(token: &str) -> Option<String> {
    let t = token.trim();
    let inner = match t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        Some(x) => x,
        None => t.strip_suffix('.').or_else(|| t.strip_suffix(')'))?,
    };
    let ok = if inner.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let parts: Vec<&str> = inner.split('.').collect();
        parts.iter().all(|p| !p.is_empty() && p.len() <= 3)
    } else {
        (inner.chars().count() == 1 && inner.chars().all(|c| c.is_ascii_alphabetic()))
            || is_roman(inner)
    };
    ok.then(|| t.to_lowercase())
}

/// Số thứ tự đầu dòng theo thứ tự xuất hiện, kèm vị trí (byte) đầu dòng trong `s`.
pub fn line_markers(s: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut pos = 0;
    for raw in s.split_inclusive(['\r', '\n', '\u{0B}', '\u{0C}', '\u{07}']) {
        let line = raw.trim_end_matches(['\r', '\n', '\u{0B}', '\u{0C}', '\u{07}']);
        if let Some(first) = line.split_whitespace().next() {
            if let Some(m) = list_marker(first) {
                out.push((pos, m));
            }
        }
        pos += raw.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_and_decomposed_vietnamese_are_equal() {
        // "Tiếng Việt" gõ dấu rời (e + mũ + sắc) và gõ dựng sẵn.
        let decomposed = "Tie\u{302}\u{301}ng Vie\u{323}\u{302}t ngu\u{31B}o\u{31B}\u{300}i";
        assert_eq!(compose_vietnamese(decomposed), "Tiếng Việt người");
        // Kiểu Windows-1258: nguyên âm có mũ dựng sẵn + dấu thanh rời.
        assert_eq!(compose_vietnamese("Vi\u{EA}\u{323}t"), "Việt");
        assert_eq!(
            compose_vietnamese("Đa\u{300} Na\u{306}\u{303}ng"),
            "Đà Nẵng"
        );
        assert_eq!(compose_vietnamese("Na\u{303}ng"), "Nãng");
        assert_eq!(words(decomposed), words("Tiếng Việt người"));
        // Dấu lạ không ghép được thì giữ nguyên, không mất chữ.
        assert_eq!(compose_vietnamese("n\u{303}"), "n\u{303}");
    }

    #[test]
    fn words_ignore_case_punctuation_and_hyphen_breaks() {
        assert_eq!(
            words("(Hà Nội,) ngày 28/11/2026.\r\nThông-\ntin “mới”"),
            ["hà", "nội", "ngày", "28/11/2026", "thông", "tin", "mới"]
        );
        assert_eq!(words("the infor-\nmation is"), ["the", "information", "is"]);
        assert_eq!(words("see A-\nB"), ["see", "a", "b"]);
        assert_eq!(words("ﬁle\u{AD}name"), ["filename"]);
        assert_eq!(words("a\u{07}b\u{0B}c"), ["a", "b", "c"]);
        assert_eq!(words("- - -"), Vec::<String>::new());
        assert_eq!(words("12.500.000 đ"), ["12.500.000", "đ"]);
    }

    #[test]
    fn numbers_and_markers() {
        assert!(is_number("12.500.000"));
        assert!(is_number("28/11/2026"));
        assert!(!is_number("hà"));
        for m in ["1.", "2)", "1.2.", "a)", "B.", "IV.", "(3)", "(c)", "10."] {
            assert!(list_marker(m).is_some(), "{m}");
        }
        for m in ["1", "Hà.", "1234.", "abc)", "", "5.000", "12.500.000"] {
            assert!(list_marker(m).is_none(), "{m}");
        }
        let text = "Tiêu đề\r1.\tMở máy\r2. Chọn mục\rb) Lưu\rkhông 3.";
        let m = line_markers(text);
        let names: Vec<&str> = m.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(names, ["1.", "2.", "b)"]);
        assert!(text[m[0].0..].starts_with("1."));
        assert!(text[m[2].0..].starts_with("b)"));
    }
}
