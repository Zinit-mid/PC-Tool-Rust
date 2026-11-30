//! Chọn trang kiểu `1-3, 5, 8-` (đánh số từ 1). Viết lại từ `PageSpec.Parse` (C#).
//! Để trống, `all`, `tat ca` hoặc `tất cả` = mọi trang.

/// Chuỗi chọn trang dài hơn thì từ chối (giống C#).
pub const MAX_SPEC_CHARS: usize = 200;

/// Đổi chuỗi chọn trang thành danh sách số thứ tự trang (đếm từ 0), giữ đúng thứ tự gõ.
pub fn parse(spec: &str, page_count: usize) -> Result<Vec<usize>, String> {
    if page_count < 1 {
        return Err("File PDF không có trang nào.".into());
    }
    let s = spec.trim();
    let lower = s.to_lowercase();
    if s.is_empty() || lower == "all" || lower == "tat ca" || lower == "tất cả" {
        return Ok((0..page_count).collect());
    }
    if s.chars().count() > MAX_SPEC_CHARS {
        return Err("Danh sách trang quá dài.".into());
    }
    let num = |t: &str| t.trim().parse::<usize>().ok();
    let mut out = Vec::new();
    for raw in s.split(',').map(str::trim).filter(|r| !r.is_empty()) {
        let parts: Vec<&str> = raw.split('-').map(str::trim).collect();
        let (from, to) = match parts.as_slice() {
            [one] => {
                let n = num(one).ok_or_else(|| format!("\"{raw}\" không phải số trang."))?;
                (n, n)
            }
            [a, b] => {
                let from = num(a).ok_or_else(|| format!("\"{raw}\" không hợp lệ."))?;
                let to = if b.is_empty() {
                    page_count
                } else {
                    num(b).ok_or_else(|| format!("\"{raw}\" không hợp lệ."))?
                };
                (from, to)
            }
            _ => return Err(format!("\"{raw}\" không hợp lệ.")),
        };
        if from < 1 || to < from || to > page_count {
            return Err(format!("\"{raw}\" nằm ngoài 1-{page_count}."));
        }
        out.extend((from - 1)..to);
    }
    if out.is_empty() {
        return Err("Chưa chọn trang nào.".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tương đương test C# `PageSpec_Valid_And_Invalid`.
    #[test]
    fn valid_and_invalid() {
        assert_eq!(parse("1-3,5-", 6).unwrap(), [0, 1, 2, 4, 5]);
        assert_eq!(parse("", 5).unwrap().len(), 5);
        for bad in ["0", "3-1", "7", "a", "1-2-3", "1,,x"] {
            assert!(parse(bad, 6).is_err(), "{bad}");
        }
        assert!(parse("1", 0).is_err());
    }

    #[test]
    fn keeps_typed_order_spaces_and_vietnamese_all() {
        assert_eq!(parse(" 5 , 2 - 3 ", 6).unwrap(), [4, 1, 2]);
        assert_eq!(parse("Tất cả", 3).unwrap(), [0, 1, 2]);
        assert_eq!(parse("ALL", 2).unwrap(), [0, 1]);
        assert_eq!(parse("2-2", 2).unwrap(), [1]);
        assert!(parse(",", 3).is_err(), "không có trang nào");
        assert!(parse(&"1,".repeat(150), 3).is_err(), "quá dài");
        assert!(parse("-3", 5).is_err());
        assert!(parse("99999999999999999999999", 5).is_err());
    }
}
