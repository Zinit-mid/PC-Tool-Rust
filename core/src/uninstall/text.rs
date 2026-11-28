//! Hàm phụ dùng chung cho phần Gỡ ứng dụng: đọc JSON từ PowerShell, so chữ không phân biệt hoa
//! thường, kiểm tra đường dẫn kiểu Windows (viết tay vì không dùng thư viện regex).

use serde_json::{Map, Value};

pub(crate) type JsonObject = Map<String, Value>;

/// Đọc kết quả `ConvertTo-Json`: mảng, một đối tượng (khi chỉ có 1 mục) hoặc rỗng.
/// `Err(())` nếu không phải JSON.
pub(crate) fn json_items(json: &str) -> Result<Vec<JsonObject>, ()> {
    let json = json.trim().trim_start_matches('\u{FEFF}').trim();
    if json.is_empty() {
        return Ok(Vec::new());
    }
    let value: Value = serde_json::from_str(json).map_err(|_| ())?;
    Ok(match value {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|e| match e {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .collect(),
        Value::Object(m) => vec![m],
        _ => Vec::new(),
    })
}

/// Chuỗi của trường `k` (không phải chuỗi thì là rỗng, giống bản C#).
pub(crate) fn str_of(m: &JsonObject, k: &str) -> String {
    m.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// `true` chỉ khi trường `k` đúng là `true`.
pub(crate) fn bool_of(m: &JsonObject, k: &str) -> bool {
    matches!(m.get(k), Some(Value::Bool(true)))
}

/// Số nguyên của trường `k` (không phải số nguyên thì là 0).
pub(crate) fn i64_of(m: &JsonObject, k: &str) -> i64 {
    m.get(k).and_then(Value::as_i64).unwrap_or(0)
}

/// So sánh tên không phân biệt hoa thường (để xếp danh sách theo tên).
pub(crate) fn cmp_ci(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// Độ dài tính như C# (`string.Length` đếm theo UTF-16).
pub(crate) fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Ký tự "chữ" theo nghĩa `\w` của regex: chữ, số hoặc `_`.
pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Tìm `needle` (chữ ASCII thường) trong `hay` không phân biệt hoa thường.
/// Trả vị trí byte hợp lệ trong `hay` gốc (vì chỉ so các byte ASCII).
pub(crate) fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

pub(crate) fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

pub(crate) fn ends_with_ci(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.as_bytes()[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

/// Bỏ tiền tố (không phân biệt hoa thường), trả phần còn lại.
pub(crate) fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    // Tiền tố là ASCII nên cắt ở `prefix.len()` luôn đúng ranh giới ký tự khi khớp.
    starts_with_ci(s, prefix).then(|| &s[prefix.len()..])
}

/// Có chứa `needle` như một "từ" không. `left`/`right` = đòi ranh giới từ (`\b`) ở bên trái/phải.
/// `hay` và `needle` phải đã viết thường.
pub(crate) fn has_word(hay: &str, needle: &str, left: bool, right: bool) -> bool {
    hay.match_indices(needle).any(|(i, m)| {
        let before = hay[..i].chars().next_back();
        let after = hay[i + m.len()..].chars().next();
        (!left || !before.is_some_and(is_word)) && (!right || !after.is_some_and(is_word))
    })
}

/// Đường dẫn đầy đủ trên ổ đĩa: `X:\...` hoặc `X:/...`. Đường dẫn mạng (`\\máy\...`),
/// đường dẫn tương đối và `X:abc` đều bị từ chối.
pub(crate) fn is_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// Tên file cuối cùng của một đường dẫn Windows.
pub(crate) fn win_file_name(s: &str) -> &str {
    s.rsplit(['\\', '/']).next().unwrap_or(s)
}

/// Đuôi file (có dấu chấm), ví dụ `.exe`; không có thì rỗng.
pub(crate) fn win_extension(s: &str) -> &str {
    let name = win_file_name(s);
    name.rfind('.').map(|i| &name[i..]).unwrap_or("")
}

/// Thay `%TÊN%` bằng biến môi trường (giống `Environment.ExpandEnvironmentVariables`):
/// biến không có thì giữ nguyên.
pub(crate) fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('%') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let name = &after[..j];
        match (!name.is_empty())
            .then(|| std::env::var(name).ok())
            .flatten()
        {
            Some(v) => {
                out.push_str(&v);
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Đường dẫn chuẩn hóa để so sánh: dùng `\`, bỏ `\` ở cuối, viết thường.
pub(crate) fn norm_path(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Lấy `n` ký tự cuối.
pub(crate) fn tail_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_items_handles_array_object_empty_and_garbage() {
        assert_eq!(json_items("[{\"a\":1},2,{\"b\":2}]").unwrap().len(), 2);
        assert_eq!(json_items("{\"a\":1}").unwrap().len(), 1);
        assert!(json_items("  ").unwrap().is_empty());
        assert!(json_items("\u{FEFF}[]").unwrap().is_empty());
        assert!(json_items("5").unwrap().is_empty());
        assert!(json_items("không phải json").is_err());
    }

    #[test]
    fn word_boundaries() {
        assert!(has_word("avg free", "avg", false, true));
        assert!(!has_word("avgx", "avg", false, true));
        assert!(has_word("x360", "360", false, false));
        assert!(!has_word("x360", "360", true, true));
        assert!(has_word("tool 360 total", "360", true, true));
    }

    #[test]
    fn path_helpers() {
        assert!(is_drive_path(r"C:\a"));
        assert!(!is_drive_path(r"\\srv\x"));
        assert!(!is_drive_path("C:a"));
        assert!(!is_drive_path("a.exe"));
        assert_eq!(win_file_name(r"C:\a\b.EXE"), "b.EXE");
        assert_eq!(win_extension(r"C:\a.b\c"), "");
        assert_eq!(win_extension(r"C:\a\c.ico"), ".ico");
        assert_eq!(find_ci("C:\\Ứng\\X.EXE /S", ".exe"), Some(10));
        assert_eq!(norm_path(r"C:/A\B\"), r"c:\a\b");
        assert_eq!(tail_chars("abcdé", 2), "dé");
    }

    #[test]
    fn expand_env_keeps_unknown_variables() {
        assert_eq!(
            expand_env("%PCTOOL_KHONG_CO_BIEN_NAY%\\x"),
            "%PCTOOL_KHONG_CO_BIEN_NAY%\\x"
        );
        assert_eq!(expand_env("50% off"), "50% off");
        let path = std::env::var("PATH").unwrap_or_default();
        assert_eq!(expand_env("%PATH%"), path);
    }
}
