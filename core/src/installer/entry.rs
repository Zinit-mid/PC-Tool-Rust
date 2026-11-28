//! Một mục trong danh sách cài nhanh và bộ kiểm tra dữ liệu người dùng nhập.
//! Viết lại từ PCTool.Core/AppInstaller/AppEntry.cs (C#).
//!
//! Quan trọng vì app chạy quyền Admin: mã winget và link chỉ nhận định dạng chặt,
//! người dùng KHÔNG được nhập tham số cài đặt tùy ý.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// Cách "cài" một mục. Tên trong file JSON: `winget`, `webShortcut`, `downloadPage`.
/// Giá trị lạ trong file (ví dụ `"khongco"`) bị từ chối ngay khi đọc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppKind {
    /// Cài im lặng bằng winget theo mã.
    Winget,
    /// Tạo lối tắt (.url) ra Desktop để mở trang web bằng trình duyệt.
    WebShortcut,
    /// Mở trang tải bằng trình duyệt, người dùng tự tải và cài.
    DownloadPage,
}

/// Một mục trong danh sách cài nhanh. Tên trường trong file theo kiểu camelCase giống bản C#.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub kind: AppKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winget_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default)]
    pub selected_by_default: bool,
    #[serde(default)]
    pub built_in: bool,
}

impl AppEntry {
    /// Mục cài bằng winget (tiện cho danh sách dựng sẵn và test).
    pub fn winget(id: &str, name: &str, winget_id: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: AppKind::Winget,
            winget_id: Some(winget_id.into()),
            url: None,
            group: None,
            selected_by_default: false,
            built_in: false,
        }
    }

    /// Mục dùng link (lối tắt web hoặc trang tải).
    pub fn link(id: &str, name: &str, kind: AppKind, url: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind,
            winget_id: None,
            url: Some(url.into()),
            group: None,
            selected_by_default: false,
            built_in: false,
        }
    }
}

/// Độ dài tối đa của link (CLAUDE.md quy tắc 3).
pub const MAX_URL_LEN: usize = 2048;

/// Mã winget: `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`. Phải bắt đầu bằng chữ/số
/// để không thể thành tham số kiểu `--source` của winget.
pub fn is_valid_winget_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// Mã mục: `^[a-z0-9][a-z0-9-]{0,39}$`.
pub fn is_valid_id(s: &str) -> bool {
    let b = s.as_bytes();
    let ok = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !b.is_empty() && b.len() <= 40 && ok(&b[0]) && b[1..].iter().all(|c| ok(c) || *c == b'-')
}

fn has_control_chars(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Kiểm tra một mục. Trả danh sách lỗi (rỗng = hợp lệ).
pub fn validate(e: &AppEntry) -> Vec<String> {
    let mut errors = Vec::new();

    if !is_valid_id(&e.id) {
        errors.push(
            "Mã mục không hợp lệ (chỉ chữ thường, số, gạch ngang, tối đa 40 ký tự).".to_string(),
        );
    }

    let name = e.name.trim();
    let name_len = name.chars().count();
    if !(1..=80).contains(&name_len) {
        errors.push("Tên phải từ 1 đến 80 ký tự.".to_string());
    } else if has_control_chars(name) {
        errors.push("Tên chứa ký tự không hợp lệ.".to_string());
    }

    if let Some(g) = &e.group {
        if g.chars().count() > 40 || has_control_chars(g) {
            errors.push("Nhóm tối đa 40 ký tự và không chứa ký tự lạ.".to_string());
        }
    }

    match e.kind {
        AppKind::Winget => match e.winget_id.as_deref() {
            None | Some("") => errors.push("Cần nhập ID winget.".to_string()),
            Some(w) if !is_valid_winget_id(w) => errors.push(
                "ID winget chỉ gồm chữ, số, dấu chấm, gạch ngang, gạch dưới (tối đa 128 ký tự, bắt đầu bằng chữ hoặc số).".to_string(),
            ),
            Some(_) => {}
        },
        AppKind::WebShortcut | AppKind::DownloadPage => {
            if let Some(err) = validate_url(e.url.as_deref()) {
                errors.push(err.to_string());
            }
        }
    }

    errors
}

/// Kiểm tra link: chỉ `https://`, có tên miền, không khoảng trắng/ký tự điều khiển,
/// không chứa tên đăng nhập/mật khẩu, tối đa 2048 ký tự. `None` = hợp lệ.
///
/// Chặt hơn bản C# một chút: không nhận dấu `\` (C# tự đổi thành `/`), để link ghi vào
/// file .url đúng y như người dùng thấy.
pub fn validate_url(url: Option<&str>) -> Option<&'static str> {
    let url = match url {
        Some(u) if !u.trim().is_empty() => u,
        _ => return Some("Cần nhập link."),
    };
    if url.chars().count() > MAX_URL_LEN {
        return Some("Link quá dài.");
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("Link không được chứa khoảng trắng hay ký tự điều khiển.");
    }
    const SCHEME: &str = "https://";
    let has_scheme = url
        .get(..SCHEME.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(SCHEME));
    if !has_scheme || url.contains('\\') {
        return Some("Link phải bắt đầu bằng https://");
    }

    // Phần tên miền: từ sau "https://" tới dấu / ? # đầu tiên.
    let rest = &url[SCHEME.len()..];
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.contains('@') {
        return Some("Link không được chứa tên đăng nhập/mật khẩu.");
    }
    if !is_valid_authority(authority) {
        return Some("Link thiếu tên miền.");
    }
    None
}

/// `tên-miền` hoặc `tên-miền:cổng`. Tên miền: chữ/số/`.`/`-` (kể cả chữ Unicode cho tên miền
/// quốc tế), hoặc địa chỉ IPv6 trong `[...]`.
fn is_valid_authority(a: &str) -> bool {
    let (host, port) = if let Some(rest) = a.strip_prefix('[') {
        match rest.find(']') {
            Some(end) => {
                let ip = &rest[..end];
                if ip.is_empty()
                    || !ip
                        .chars()
                        .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
                {
                    return false;
                }
                (ip, &rest[end + 1..])
            }
            None => return false,
        }
    } else {
        match a.rfind(':') {
            Some(i) => (&a[..i], &a[i..]),
            None => (a, ""),
        }
    };
    let host_ok = !host.is_empty()
        && (a.starts_with('[')
            || host
                .chars()
                .all(|c| c.is_alphanumeric() || c == '.' || c == '-'));
    let port_ok = match port.strip_prefix(':') {
        None => port.is_empty(),
        Some(p) => {
            !p.is_empty()
                && p.len() <= 5
                && p.bytes().all(|c| c.is_ascii_digit())
                && p.parse::<u32>().is_ok_and(|n| n <= 65_535)
        }
    };
    host_ok && port_ok
}

/// Tạo mã mục từ tên (bỏ dấu tiếng Việt), đảm bảo không trùng với `existing`.
pub fn make_id<'a>(name: &str, existing: impl IntoIterator<Item = &'a str>) -> String {
    let mut id = String::new();
    for c in name.trim().chars() {
        let lower = fold_ascii(c).to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            id.push(lower);
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }

    let mut base = id.trim_matches('-').to_string();
    if base.is_empty() {
        base = "app".to_string();
    }
    if base.len() > 34 {
        base.truncate(34); // chỉ còn chữ ASCII nên cắt theo byte an toàn
        base = base.trim_matches('-').to_string();
    }

    let used: HashSet<&str> = existing.into_iter().collect();
    let mut candidate = base.clone();
    let mut i = 2;
    while used.contains(candidate.as_str()) {
        candidate = format!("{base}-{i}");
        i += 1;
    }
    candidate
}

/// Đổi chữ có dấu (tiếng Việt và các chữ Latin phổ biến) thành chữ không dấu.
/// Chữ khác giữ nguyên (sẽ thành dấu gạch ngang trong mã mục).
///
/// Bản C# dùng chuẩn hóa Unicode (NFD); Rust không có sẵn nên dùng bảng tự viết,
/// để khỏi thêm thư viện.
fn fold_ascii(c: char) -> char {
    const GROUPS: &[(char, &str)] = &[
        ('a', "àáạảãâầấậẩẫăằắặẳẵäåāą"),
        ('A', "ÀÁẠẢÃÂẦẤẬẨẪĂẰẮẶẲẴÄÅĀĄ"),
        ('e', "èéẹẻẽêềếệểễëēęě"),
        ('E', "ÈÉẸẺẼÊỀẾỆỂỄËĒĘĚ"),
        ('i', "ìíịỉĩïîī"),
        ('I', "ÌÍỊỈĨÏÎĪ"),
        ('o', "òóọỏõôồốộổỗơờớợởỡöøō"),
        ('O', "ÒÓỌỎÕÔỒỐỘỔỖƠỜỚỢỞỠÖØŌ"),
        ('u', "ùúụủũưừứựửữûüūů"),
        ('U', "ÙÚỤỦŨƯỪỨỰỬỮÛÜŪŮ"),
        ('y', "ỳýỵỷỹÿ"),
        ('Y', "ỲÝỴỶỸŸ"),
        ('d', "đď"),
        ('D', "ĐĎ"),
        ('c', "çćč"),
        ('C', "ÇĆČ"),
        ('n', "ñńň"),
        ('N', "ÑŃŇ"),
        ('s', "śšş"),
        ('S', "ŚŠŞ"),
        ('z', "źżž"),
        ('Z', "ŹŻŽ"),
        ('r', "ř"),
        ('R', "Ř"),
        ('t', "ťţ"),
        ('T', "ŤŢ"),
        ('l', "łľ"),
        ('L', "ŁĽ"),
        ('g', "ğ"),
        ('G', "Ğ"),
    ];
    if c.is_ascii() {
        return c;
    }
    GROUPS
        .iter()
        .find(|(_, letters)| letters.contains(c))
        .map_or(c, |(base, _)| *base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn winget(id: &str, winget_id: &str) -> AppEntry {
        AppEntry::winget(id, "App", winget_id)
    }

    #[test]
    fn winget_id_valid() {
        for w in [
            "VNGCorp.Zalo",
            "Google.Chrome",
            "7zip.7zip",
            "Microsoft.VisualStudioCode_1-x",
        ] {
            assert!(validate(&winget("x", w)).is_empty(), "{w}");
        }
    }

    #[test]
    fn winget_id_invalid() {
        for w in [
            "",
            "--source",
            "-h",
            "a b",
            "a;calc",
            "a&b",
            "a\"b",
            "a|b",
            ".hidden",
            "Ứng.Dụng",
        ] {
            assert!(!validate(&winget("x", w)).is_empty(), "{w}");
        }
        let mut none = winget("x", "A.B");
        none.winget_id = None;
        assert!(!validate(&none).is_empty());
    }

    #[test]
    fn winget_id_too_long_invalid() {
        let long = format!("a{}", "b".repeat(128));
        assert!(!validate(&winget("x", &long)).is_empty());
        let max = format!("a{}", "b".repeat(127));
        assert!(validate(&winget("x", &max)).is_empty());
    }

    #[test]
    fn url_valid() {
        for u in [
            "https://www.facebook.com",
            "https://example.com/download?x=1",
            "HTTPS://example.com",
            "https://example.com:8443/a#b",
            "https://[::1]/x",
        ] {
            assert_eq!(validate_url(Some(u)), None, "{u}");
        }
    }

    #[test]
    fn url_invalid() {
        for u in [
            None,
            Some(""),
            Some("   "),
            Some("http://example.com"),
            Some("ftp://example.com"),
            Some("javascript:alert(1)"),
            Some("file:///C:/Windows/System32/calc.exe"),
            Some("https://user:pass@example.com"),
            Some("https://exa mple.com"),
            Some("https://example.com\r\nURL=http://evil"),
            Some("example.com"),
            Some("https://"),
            Some("https:///path"),
            Some("https://example.com:abc/"),
            Some("https://example.com\\..\\x"),
            Some("https://ex\"ample.com"),
        ] {
            assert!(validate_url(u).is_some(), "{u:?}");
        }
    }

    #[test]
    fn url_userinfo_has_its_own_message() {
        assert_eq!(
            validate_url(Some("https://user:pass@example.com")),
            Some("Link không được chứa tên đăng nhập/mật khẩu.")
        );
    }

    #[test]
    fn url_too_long_invalid() {
        let long = format!("https://example.com/{}", "a".repeat(2100));
        assert_eq!(validate_url(Some(&long)), Some("Link quá dài."));
        let max = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN - 20));
        assert_eq!(max.len(), MAX_URL_LEN);
        assert_eq!(validate_url(Some(&max)), None);
    }

    #[test]
    fn id_invalid() {
        for id in ["", "UPPER", "có dấu", "-bat-dau-gach", &"a".repeat(41)] {
            assert!(!validate(&winget(id, "A.B")).is_empty(), "{id}");
        }
        assert!(validate(&winget(&"a".repeat(40), "A.B")).is_empty());
    }

    #[test]
    fn name_empty_or_too_long_or_control_chars_invalid() {
        let mut e = winget("x", "A.B");
        e.name = "  ".into();
        assert!(!validate(&e).is_empty());
        e.name = "a".repeat(81);
        assert!(!validate(&e).is_empty());
        e.name = "a\nb".into();
        assert!(!validate(&e).is_empty());
        e.name = "Ứ".repeat(80); // 80 chữ có dấu vẫn hợp lệ (đếm theo ký tự, không theo byte)
        assert!(validate(&e).is_empty());
    }

    #[test]
    fn group_too_long_or_control_chars_invalid() {
        let mut e = winget("x", "A.B");
        e.group = Some("Liên lạc".into());
        assert!(validate(&e).is_empty());
        e.group = Some("a".repeat(41));
        assert!(!validate(&e).is_empty());
        e.group = Some("a\tb".into());
        assert!(!validate(&e).is_empty());
    }

    #[test]
    fn web_shortcut_requires_https_url_not_winget_id() {
        let ok = AppEntry::link("fb", "FB", AppKind::WebShortcut, "https://www.facebook.com");
        let bad = AppEntry::link("fb", "FB", AppKind::WebShortcut, "http://www.facebook.com");
        let mut only_winget = AppEntry::winget("fb", "FB", "A.B");
        only_winget.kind = AppKind::WebShortcut;

        assert!(validate(&ok).is_empty());
        assert!(!validate(&bad).is_empty());
        assert!(!validate(&only_winget).is_empty());
    }

    /// Tương đương test C# `UnknownKind_Invalid`: Rust không thể có kiểu lạ trong bộ nhớ,
    /// nên kiểm tra là file có kiểu lạ bị từ chối khi đọc.
    #[test]
    fn unknown_kind_is_rejected_when_reading() {
        for json in [
            r#"{"id":"x","name":"X","kind":"khongco"}"#,
            r#"{"id":"x","name":"X","kind":99}"#,
            r#"{"id":"x","name":"X"}"#,
        ] {
            assert!(serde_json::from_str::<AppEntry>(json).is_err(), "{json}");
        }
        let ok: AppEntry = serde_json::from_str(
            r#"{"id":"x","name":"X","kind":"downloadPage","url":"https://a.b"}"#,
        )
        .unwrap();
        assert_eq!(ok.kind, AppKind::DownloadPage);
    }

    #[test]
    fn make_id_removes_vietnamese_marks() {
        for (name, expected) in [
            ("Phần mềm Đồ Họa", "phan-mem-do-hoa"),
            ("  Zalo!!  ", "zalo"),
            ("Google Chrome", "google-chrome"),
            ("!!!", "app"),
            ("", "app"),
            ("Cốc Cốc", "coc-coc"),
            ("Ứng dụng Việt", "ung-dung-viet"),
            ("Tiếng Việt: ỹ ữ ợ", "tieng-viet-y-u-o"),
        ] {
            assert_eq!(make_id(name, []), expected, "{name}");
        }
    }

    #[test]
    fn make_id_avoids_duplicates_and_stays_valid() {
        assert_eq!(make_id("Zalo", ["zalo", "zalo-2"]), "zalo-3");

        let long = make_id(&"a".repeat(100), []);
        assert!(validate(&winget(&long, "A.B")).is_empty());
        assert_eq!(long.len(), 34);

        // Cắt ở 34 ký tự mà rơi đúng dấu gạch thì bỏ gạch thừa.
        let cut = make_id(&format!("{} b", "a".repeat(33)), []);
        assert_eq!(cut, "a".repeat(33));
    }
}
