//! Xếp tên "tự nhiên": số so theo giá trị ("2" trước "10", "Tập 9" trước "Tập 10").
//! Viết lại từ `NaturalComparer` (C#), thêm: chữ có dấu tiếng Việt xếp cạnh chữ gốc
//! (Á cạnh A, Đ cạnh D) thay vì bị đẩy ra sau chữ Z.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Chữ có dấu tiếng Việt, xếp theo chữ gốc.
const VIETNAMESE: [(char, &str); 7] = [
    ('A', "àáảãạăằắẳẵặâầấẩẫậ"),
    ('D', "đ"),
    ('E', "èéẻẽẹêềếểễệ"),
    ('I', "ìíỉĩị"),
    ('O', "òóỏõọôồốổỗộơờớởỡợ"),
    ('U', "ùúủũụưừứửữự"),
    ('Y', "ỳýỷỹỵ"),
];

/// Chữ dùng để so: bỏ dấu tiếng Việt, đổi sang chữ hoa.
fn fold(c: char) -> char {
    let lower = c.to_lowercase().next().unwrap_or(c);
    for (base, list) in VIETNAMESE {
        if list.contains(lower) {
            return base;
        }
    }
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// Dấu rời (kiểu tên file chép từ máy Mac: "a" + dấu sắc riêng). Bỏ qua khi so chữ.
fn is_combining_mark(c: char) -> bool {
    ('\u{0300}'..='\u{036F}').contains(&c)
}

/// So hai tên theo kiểu tự nhiên. Khi giống hệt nhau về chữ và số thì so từng ký tự gốc
/// để thứ tự luôn cố định.
pub fn natural_cmp(x: &str, y: &str) -> Ordering {
    let a: Vec<char> = x.chars().filter(|c| !is_combining_mark(*c)).collect();
    let b: Vec<char> = y.chars().filter(|c| !is_combining_mark(*c)).collect();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let na = trim_zeros(&a[si..i]);
            let nb = trim_zeros(&b[sj..j]);
            let c = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if c != Ordering::Equal {
                return c;
            }
        } else {
            let c = fold(a[i]).cmp(&fold(b[j]));
            if c != Ordering::Equal {
                return c;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| x.cmp(y))
}

fn trim_zeros(d: &[char]) -> &[char] {
    let start = d.iter().position(|c| *c != '0').unwrap_or(d.len());
    &d[start..]
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Xếp theo tên file (tự nhiên).
pub fn sort_by_name(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut v = files.to_vec();
    v.sort_by(|a, b| natural_cmp(&name_of(a), &name_of(b)));
    v
}

/// Xếp theo ngày sửa (cũ trước), cùng ngày thì theo tên.
pub fn sort_by_date(files: &[PathBuf]) -> Vec<PathBuf> {
    let modified = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH)
    };
    let mut v: Vec<(SystemTime, PathBuf)> =
        files.iter().map(|p| (modified(p), p.clone())).collect();
    v.sort_by(|(ta, a), (tb, b)| {
        ta.cmp(tb)
            .then_with(|| natural_cmp(&name_of(a), &name_of(b)))
    });
    v.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::{TestDir, set_modified, utc};

    fn names(v: &[PathBuf]) -> Vec<String> {
        v.iter().map(|p| name_of(p)).collect()
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|n| Path::new("v").join(n)).collect()
    }

    #[test]
    fn sort_by_name_is_natural_numbers_by_value() {
        // Giống SortByName_IsNatural_NumbersByValue (C#).
        let sorted = sort_by_name(&paths(&[
            "10.mp4",
            "2.mp4",
            "1.mp4",
            "Tap 9.mp4",
            "Tap 10.mp4",
            "Tap 09b.mp4",
        ]));
        assert_eq!(
            names(&sorted),
            [
                "1.mp4",
                "2.mp4",
                "10.mp4",
                "Tap 9.mp4",
                "Tap 09b.mp4",
                "Tap 10.mp4"
            ]
        );
    }

    #[test]
    fn vietnamese_letters_sort_next_to_their_base_letter() {
        let sorted = sort_by_name(&paths(&[
            "Zebra.mp4",
            "Ánh 2.mp4",
            "Đà Lạt.mp4",
            "Anh 1.mp4",
            "Dê.mp4",
            "Ánh 10.mp4",
            "ăn.mp4",
        ]));
        assert_eq!(
            names(&sorted),
            [
                "ăn.mp4",
                "Anh 1.mp4",
                "Ánh 2.mp4",
                "Ánh 10.mp4",
                "Đà Lạt.mp4",
                "Dê.mp4",
                "Zebra.mp4"
            ]
        );
    }

    #[test]
    fn vietnamese_episode_names_with_numbers() {
        let sorted = sort_by_name(&paths(&[
            "Tập 10 - Kết thúc.mp4",
            "Tập 2 - Gặp gỡ.mp4",
            "tập 1 - Mở đầu.mp4",
            "Tập 11.mp4",
        ]));
        assert_eq!(
            names(&sorted),
            [
                "tập 1 - Mở đầu.mp4",
                "Tập 2 - Gặp gỡ.mp4",
                "Tập 10 - Kết thúc.mp4",
                "Tập 11.mp4"
            ]
        );
    }

    #[test]
    fn decomposed_accents_sort_like_composed_ones() {
        // "Tập" viết kiểu Mac: "a" + dấu nặng rời (U+0323) + ...
        let mac = "Ta\u{0323}\u{0302}p 10.mp4";
        let sorted = sort_by_name(&paths(&[mac, "Tập 9.mp4"]));
        assert_eq!(names(&sorted), ["Tập 9.mp4", mac]);
    }

    #[test]
    fn huge_numbers_do_not_overflow_and_order_is_total() {
        let big = "a99999999999999999999999999999.mp4";
        let sorted = sort_by_name(&paths(&[big, "a2.mp4"]));
        assert_eq!(names(&sorted), ["a2.mp4", big]);
        assert_eq!(natural_cmp("a01", "a1"), "a01".cmp("a1"));
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
    }

    #[test]
    fn sort_by_date_oldest_first() {
        // Giống SortByDate_OldestFirst (C#).
        let d = TestDir::new("video-date");
        let a = d.file("a.mp4", 1, b'x');
        let b = d.file("b.mp4", 1, b'x');
        set_modified(&a, utc(2026, 1, 2));
        set_modified(&b, utc(2026, 1, 1));
        assert_eq!(names(&sort_by_date(&[a, b])), ["b.mp4", "a.mp4"]);
    }
}
