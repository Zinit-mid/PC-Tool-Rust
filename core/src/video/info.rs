//! Thông tin chung cho công cụ video: tìm ffmpeg/ffprobe, đọc thời gian, kiểm tra file,
//! danh sách ghép, đặt tên file mới. Viết lại từ `VideoInfo` trong PCTool.Core/Video/VideoOps.cs.

use std::path::{Path, PathBuf};

use crate::installer::AppEntry;

/// Gói winget cài FFmpeg (có sẵn cả ffmpeg.exe và ffprobe.exe).
pub const WINGET_ID: &str = "Gyan.FFmpeg";
/// Tối đa số file mỗi lần ghép.
pub const MAX_MERGE_FILES: usize = 50;

/// Đuôi file video được nhận (chữ thường, có dấu chấm).
pub const EXTENSIONS: [&str; 11] = [
    ".mp4", ".mkv", ".mov", ".avi", ".webm", ".flv", ".wmv", ".m4v", ".ts", ".mpg", ".mpeg",
];

/// Đuôi chương trình: Windows là `.exe`. Ngoài Windows (chỉ dùng khi chạy test) thì không có.
pub const EXE_SUFFIX: &str = if cfg!(windows) { ".exe" } else { "" };

/// Dấu ngăn các thư mục trong biến PATH.
const PATH_SEP: char = if cfg!(windows) { ';' } else { ':' };

/// Mục "Cài FFmpeg" (cài bằng winget).
pub fn install_entry() -> AppEntry {
    let mut e = AppEntry::winget("ffmpeg", "FFmpeg", WINGET_ID);
    e.group = Some("Cắt ghép video".into());
    e
}

/// Tên file chương trình, ví dụ `ffmpeg.exe`.
pub fn exe_name(base: &str) -> String {
    format!("{base}{EXE_SUFFIX}")
}

/// Đường dẫn có gốc (ổ đĩa `C:\`, `\\máy\...` hoặc `/...`). Thư mục tương đối trong PATH
/// bị bỏ qua, để không chạy nhầm ffmpeg.exe nằm ở thư mục hiện tại.
fn is_rooted(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
        || s.starts_with('\\')
        || s.starts_with('/')
}

/// Tìm ffmpeg: trong PATH, thư mục Links của winget, thư mục gói Gyan.FFmpeg, rồi
/// Program Files\ffmpeg (giữ đúng thứ tự bản C#).
/// Các hàm `exists`/`sub_dirs` được truyền vào để kiểm thử không cần máy thật.
pub fn find_ffmpeg_with(
    exists: &dyn Fn(&Path) -> bool,
    sub_dirs: &dyn Fn(&Path) -> Vec<PathBuf>,
    path_env: &str,
    local_app_data: Option<&Path>,
    program_files: Option<&Path>,
) -> Option<PathBuf> {
    let exe = exe_name("ffmpeg");
    for dir in path_env.split(PATH_SEP) {
        let d = dir.trim().trim_matches('"');
        if d.is_empty() || !is_rooted(d) {
            continue;
        }
        let p = Path::new(d).join(&exe);
        if exists(&p) {
            return Some(p);
        }
    }

    if let Some(local) = local_app_data.filter(|p| !p.as_os_str().is_empty()) {
        let winget = local.join("Microsoft").join("WinGet");
        let link = winget.join("Links").join(&exe);
        if exists(&link) {
            return Some(link);
        }
        for pkg in sub_dirs(&winget.join("Packages")) {
            let is_gyan = pkg
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .is_some_and(|n| n.starts_with(&WINGET_ID.to_lowercase()));
            if !is_gyan {
                continue;
            }
            for build in sub_dirs(&pkg) {
                let p = build.join("bin").join(&exe);
                if exists(&p) {
                    return Some(p);
                }
            }
        }
    }

    if let Some(pf) = program_files.filter(|p| !p.as_os_str().is_empty()) {
        let p = pf.join("ffmpeg").join("bin").join(&exe);
        if exists(&p) {
            return Some(p);
        }
    }
    None
}

/// Tìm ffmpeg trên máy này.
pub fn find_ffmpeg() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir=PathBuf::from(local).join("PCTool/ffmpeg/9.1");
        if dir.is_absolute() && dir.join("ffmpeg.exe").is_file() && dir.join("ffprobe.exe").is_file() {
            return Some(dir.join("ffmpeg.exe"));
        }
    }
    let path_env = std::env::var("PATH").unwrap_or_default();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from);
    find_ffmpeg_with(
        &|p| p.is_file(),
        &|d| {
            std::fs::read_dir(d)
                .map(|it| {
                    it.filter_map(Result::ok)
                        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                        .map(|e| e.path())
                        .collect()
                })
                .unwrap_or_default()
        },
        &path_env,
        local.as_deref(),
        pf.as_deref(),
    )
}

/// ffprobe nằm cùng thư mục với ffmpeg (gói Gyan.FFmpeg và Chocolatey đều như vậy).
pub fn ffprobe_next_to(ffmpeg: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let p = ffmpeg.with_file_name(exe_name("ffprobe"));
    exists(&p).then_some(p)
}

fn all_digits(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// Phần lẻ `.5`, `.25`, `.125` (1 đến 3 chữ số). Trả số giây lẻ.
fn fraction(s: &str) -> Option<f64> {
    let digits = s.strip_prefix('.')?;
    if !all_digits(digits, 1, 3) {
        return None;
    }
    format!("0.{digits}").parse().ok()
}

/// Đọc thời gian: "90", "1:30", "01:02:03", "00:01:30.5". Sai thì trả lỗi tiếng Việt.
pub fn parse_time(text: Option<&str>) -> Result<f64, String> {
    let t = text.unwrap_or("").trim();
    if t.is_empty() {
        return Err("Chưa nhập thời gian.".into());
    }

    // Dạng số giây: ^\d{1,6}(\.\d{1,3})?$
    let (int_part, frac_part) = match t.find('.') {
        Some(i) => (&t[..i], Some(&t[i..])),
        None => (t, None),
    };
    if all_digits(int_part, 1, 6) {
        let frac = match frac_part {
            None => Some(0.0),
            Some(f) => fraction(f),
        };
        if let Some(frac) = frac {
            return Ok(int_part.parse::<f64>().unwrap_or(0.0) + frac);
        }
    }

    // Dạng đồng hồ: ^(?:(\d{1,3}):)?(\d{1,2}):(\d{1,2})(\.\d{1,3})?$
    const FORMAT: &str =
        "Thời gian phải dạng giờ:phút:giây, ví dụ 00:01:30 (hoặc 1:30, hoặc số giây như 90).";
    let parts: Vec<&str> = int_part.split(':').collect();
    let (h, m, s) = match parts.as_slice() {
        [m, s] => ("0", *m, *s),
        [h, m, s] if all_digits(h, 1, 3) => (*h, *m, *s),
        _ => return Err(FORMAT.into()),
    };
    if !all_digits(m, 1, 2) || !all_digits(s, 1, 2) {
        return Err(FORMAT.into());
    }
    let frac = match frac_part {
        None => 0.0,
        Some(f) => fraction(f).ok_or_else(|| FORMAT.to_string())?,
    };
    let (h, m, s): (u32, u32, u32) = (
        h.parse().unwrap_or(0),
        m.parse().unwrap_or(0),
        s.parse().unwrap_or(0),
    );
    if m > 59 || s > 59 {
        return Err("Phút và giây phải nhỏ hơn 60.".into());
    }
    Ok(f64::from(h * 3600 + m * 60 + s) + frac)
}

/// Số giây gọn: tối đa 3 chữ số lẻ, bỏ số 0 thừa ("60", "90.5"). Giống "0.###" của C#.
pub fn fmt_seconds(seconds: f64) -> String {
    let s = format!("{seconds:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

/// Thời lượng dễ đọc: "1 giờ 02 phút 03 giây", "1 phút 30 giây", "4,5 giây".
pub fn human_duration(seconds: f64) -> String {
    let total = seconds.max(0.0);
    let whole = total.floor() as u64;
    let (h, m, s) = (whole / 3600, (whole % 3600) / 60, whole % 60);
    if h > 0 {
        format!("{h} giờ {m:02} phút {s:02} giây")
    } else if m > 0 {
        format!("{m} phút {s:02} giây")
    } else {
        format!(
            "{} giây",
            fmt_seconds((total * 10.0).round() / 10.0).replace('.', ",")
        )
    }
}

/// Đường dẫn đầy đủ, không cần file tồn tại.
pub fn full_path(path: &Path) -> Option<PathBuf> {
    std::path::absolute(path).ok()
}

fn extension_lower(p: &Path) -> String {
    p.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

/// Kiểm tra một file video người dùng chọn. `None` = dùng được.
pub fn check_video(path: Option<&Path>) -> Option<String> {
    check_video_with(path, &EXTENSIONS)
}

/// DAV chỉ dùng làm đầu vào khi đổi định dạng. Cắt nhanh không thể xuất lại DAV.
pub fn check_dav(path: &Path) -> Option<String> {
    check_video_with(Some(path), &[".dav"])
}

fn check_video_with(path: Option<&Path>, allowed: &[&str]) -> Option<String> {
    let path = match path {
        Some(p) if !p.as_os_str().is_empty() && !p.to_string_lossy().trim().is_empty() => p,
        _ => return Some("Chưa chọn file.".into()),
    };
    let Some(full) = full_path(path) else {
        return Some("Đường dẫn không hợp lệ.".into());
    };
    let text = full.to_string_lossy();
    if text.starts_with(r"\\") {
        return Some("Chưa hỗ trợ đường dẫn mạng; hãy chép file về ổ máy.".into());
    }
    if text.chars().any(char::is_control) {
        return Some("Đường dẫn có ký tự lạ.".into());
    }
    if !allowed.contains(&extension_lower(&full).as_str()) {
        return Some(format!("Chỉ nhận file video: {}", allowed.join(", ")));
    }
    if !full.is_file() {
        let name = full
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Some(format!("Không thấy file: {name}"));
    }
    None
}

/// Dòng `file '...'` cho bộ ghép concat của FFmpeg: dùng dấu `/` và thoát dấu nháy đơn.
pub fn concat_list_text(files: &[PathBuf]) -> String {
    let mut out = String::new();
    for f in files {
        let full = full_path(f).unwrap_or_else(|| f.clone());
        let p = full
            .to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "'\\''");
        out.push_str("file '");
        out.push_str(&p);
        out.push_str("'\n");
    }
    out
}

/// File (hoặc lối tắt) đã có ở đường dẫn này chưa.
pub(crate) fn path_taken(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// Tên file chưa có trong `dir`: `base.ext`, rồi `base (2).ext`, `base (3).ext`...
/// Bỏ ký tự Windows không cho dùng trong tên file. Giống `PdfOps.UniquePath` của C#.
pub fn unique_path(dir: &Path, base_name: &str, ext: &str) -> PathBuf {
    const INVALID: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let mut name: String = base_name
        .chars()
        .filter(|c| !INVALID.contains(c) && !c.is_control())
        .collect();
    if name.is_empty() {
        name = "PCTool".into();
    }
    let mut p = dir.join(format!("{name}{ext}"));
    let mut i = 2;
    while path_taken(&p) && i < 10_000 {
        p = dir.join(format!("{name} ({i}){ext}"));
        i += 1;
    }
    p
}

/// Nơi lưu người dùng chọn ở hộp "Lưu file" (nút Chọn nơi lưu...). Luôn trả về một file MỚI:
/// đuôi bị ép thành `ext` (ví dụ `.mp4`), tên đã có thì thêm "(2)", "(3)"..., không bao giờ ghi đè.
/// Từ chối thư mục hệ thống (Windows, Program Files), đường dẫn mạng, thư mục không tồn tại.
pub fn chosen_output(chosen: &Path, ext: &str) -> Result<PathBuf, String> {
    chosen_output_with(chosen, ext, &crate::word::input::system_dirs())
}

pub(crate) fn chosen_output_with(
    chosen: &Path,
    ext: &str,
    forbidden: &[PathBuf],
) -> Result<PathBuf, String> {
    if chosen.as_os_str().is_empty() || chosen.to_string_lossy().trim().is_empty() {
        return Err("Chưa chọn nơi lưu.".into());
    }
    let full = full_path(chosen).ok_or("Nơi lưu không hợp lệ.")?;
    let dir = full.parent().ok_or("Nơi lưu không hợp lệ.")?;
    if let Some(e) = crate::word::input::check_output_dir_with(Some(dir), forbidden) {
        return Err(e);
    }
    let base = stem(&full);
    if base.trim().is_empty() {
        return Err("Chưa đặt tên file.".into());
    }
    Ok(unique_path(dir, &base, ext))
}

/// Tên file không có đuôi.
pub(crate) fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Đuôi file giữ nguyên chữ hoa/thường (có dấu chấm), ví dụ ".MKV".
pub(crate) fn extension_of(p: &Path) -> String {
    p.extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default()
}

/// Tên file để hiện cho người dùng.
pub(crate) fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::installer::entry::validate;

    #[test]
    fn parse_time_accepts() {
        // Giống TryParseTime_Accepts (C#).
        for (s, expected) in [
            ("90", 90.0),
            ("1:30", 90.0),
            ("01:02:03", 3723.0),
            ("00:01:30.5", 90.5),
            (" 0 ", 0.0),
            ("12.25", 12.25),
        ] {
            let v = parse_time(Some(s)).unwrap_or_else(|e| panic!("{s}: {e}"));
            assert!((v - expected).abs() < 0.001, "{s} -> {v}");
        }
    }

    #[test]
    fn parse_time_rejects() {
        // Giống TryParseTime_Rejects (C#), thêm vài trường hợp.
        assert!(parse_time(None).is_err());
        for s in [
            "",
            "abc",
            "1:75",
            "-5",
            "1:30; calc",
            "1:2:3:4",
            "1.2345",
            "1234567",
            "1:30.",
            "1000:00:00",
            "١٢",
        ] {
            assert!(parse_time(Some(s)).is_err(), "{s:?} phải bị từ chối");
        }
        assert_eq!(
            parse_time(Some("1:75")).unwrap_err(),
            "Phút và giây phải nhỏ hơn 60."
        );
    }

    #[test]
    fn fmt_seconds_is_short() {
        assert_eq!(fmt_seconds(60.0), "60");
        assert_eq!(fmt_seconds(90.5), "90.5");
        assert_eq!(fmt_seconds(1.23456), "1.235");
        assert_eq!(fmt_seconds(0.0), "0");
    }

    #[test]
    fn human_duration_reads_well() {
        assert_eq!(human_duration(3723.0), "1 giờ 02 phút 03 giây");
        assert_eq!(human_duration(90.0), "1 phút 30 giây");
        assert_eq!(human_duration(4.5), "4,5 giây");
    }

    /// Thư mục gốc giả: `C:\` trên Windows, `/` nơi khác.
    fn root(rel: &str) -> PathBuf {
        let mut p = PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" });
        for part in rel.split('/') {
            p.push(part);
        }
        p
    }

    #[test]
    fn find_ffmpeg_path_then_winget_links_then_packages() {
        // Giống FindFfmpeg_PathThenWingetLinksThenPackages (C#).
        let exe = exe_name("ffmpeg");
        let path_env = format!(
            "{}{PATH_SEP}{}{PATH_SEP}relative",
            root("a").display(),
            root("b").display()
        );
        let local = root("L");
        let pf = root("PF");
        let none = |_: &Path| Vec::new();

        assert_eq!(
            find_ffmpeg_with(&|_| false, &none, &path_env, Some(&local), Some(&pf)),
            None
        );

        let in_b = root("b").join(&exe);
        assert_eq!(
            find_ffmpeg_with(&|p| p == in_b, &none, &path_env, Some(&local), Some(&pf)),
            Some(in_b.clone())
        );

        let link = local
            .join("Microsoft")
            .join("WinGet")
            .join("Links")
            .join(&exe);
        assert_eq!(
            find_ffmpeg_with(&|p| p == link, &none, "", Some(&local), Some(&pf)),
            Some(link.clone())
        );

        let pkg_root = local.join("Microsoft").join("WinGet").join("Packages");
        let pkg = pkg_root.join("Gyan.FFmpeg_x");
        let other = pkg_root.join("Other.App");
        let build = pkg.join("ffmpeg-7-full_build");
        let target = build.join("bin").join(&exe);
        let (pr, pk, b) = (pkg_root.clone(), pkg.clone(), build.clone());
        let dirs = move |d: &Path| {
            if d == pr {
                vec![pk.clone(), other.clone()]
            } else if d == pk {
                vec![b.clone()]
            } else {
                Vec::new()
            }
        };
        assert_eq!(
            find_ffmpeg_with(&|p| p == target, &dirs, "", Some(&local), Some(&pf)),
            Some(target.clone())
        );

        let in_pf = pf.join("ffmpeg").join("bin").join(&exe);
        assert_eq!(
            find_ffmpeg_with(&|p| p == in_pf, &none, "", Some(&local), Some(&pf)),
            Some(in_pf.clone())
        );
    }

    #[test]
    fn find_ffmpeg_ignores_relative_path_entries() {
        let rel = Path::new("relative").join(exe_name("ffmpeg"));
        let found = find_ffmpeg_with(&|p| p == rel, &|_| Vec::new(), "relative", None, None);
        assert_eq!(found, None);
    }

    #[test]
    fn ffprobe_is_looked_up_next_to_ffmpeg() {
        let ff = root("f").join(exe_name("ffmpeg"));
        let probe = root("f").join(exe_name("ffprobe"));
        assert_eq!(ffprobe_next_to(&ff, &|p| p == probe), Some(probe.clone()));
        assert_eq!(ffprobe_next_to(&ff, &|_| false), None);
    }

    #[test]
    fn install_entry_is_valid_winget() {
        // Giống InstallEntry_IsValidWinget (C#).
        assert!(validate(&install_entry()).is_empty());
        assert_eq!(install_entry().winget_id.as_deref(), Some(WINGET_ID));
    }

    #[test]
    fn concat_list_escapes_quotes_uses_forward_slashes() {
        // Giống ConcatList_EscapesQuotes_UsesForwardSlashes (C#).
        let t = concat_list_text(&[root("Video/a b'c.mp4")]);
        let expected_root = if cfg!(windows) { "C:/" } else { "/" };
        assert_eq!(t, format!("file '{expected_root}Video/a b'\\''c.mp4'\n"));
    }

    #[test]
    fn check_video_validations() {
        let d = TestDir::new("video-check");
        let ok = d.file("Tập 1 – Đà Lạt.mp4", 1, b'x');
        let exe = d.file("a.exe", 1, b'x');
        assert_eq!(check_video(Some(&ok)), None);
        assert_eq!(check_video(None), Some("Chưa chọn file.".into()));
        assert!(
            check_video(Some(&exe))
                .unwrap()
                .starts_with("Chỉ nhận file video")
        );
        let missing = d.join("khong-co.mp4");
        assert!(
            check_video(Some(&missing))
                .unwrap()
                .contains("khong-co.mp4")
        );
        assert!(
            check_video(Some(Path::new(r"\\may\chung\a.mp4"))).is_some(),
            "đường dẫn mạng phải bị từ chối"
        );
        let upper = d.file("PHIM.MKV", 1, b'x');
        assert_eq!(check_video(Some(&upper)), None);
    }

    #[test]
    fn chosen_output_forces_extension_and_never_overwrites() {
        let d = TestDir::new("video-chosen");
        let got = chosen_output_with(&d.join("ket qua.avi"), ".mp4", &[]).unwrap();
        assert_eq!(got, d.join("ket qua.mp4"));
        d.file("ket qua.mp4", 1, b'x');
        let got = chosen_output_with(&d.join("ket qua.mp4"), ".mp4", &[]).unwrap();
        assert_eq!(got, d.join("ket qua (2).mp4"));
        let got = chosen_output_with(&d.join("khong-duoi"), ".mkv", &[]).unwrap();
        assert_eq!(got, d.join("khong-duoi.mkv"));
    }

    #[test]
    fn chosen_output_rejects_bad_places() {
        let d = TestDir::new("video-chosen-bad");
        assert!(chosen_output_with(Path::new(""), ".mp4", &[]).is_err());
        assert!(chosen_output_with(&d.join("khong-co").join("a.mp4"), ".mp4", &[]).is_err());
        let sys = vec![d.path.clone()];
        let e = chosen_output_with(&d.join("a.mp4"), ".mp4", &sys).unwrap_err();
        assert!(e.contains("hệ thống"), "{e}");
    }

    #[test]
    fn unique_path_adds_numbers_and_strips_bad_chars() {
        let d = TestDir::new("video-unique");
        assert_eq!(unique_path(&d.path, "a-cat", ".mp4"), d.join("a-cat.mp4"));
        d.file("a-cat.mp4", 1, b'x');
        assert_eq!(
            unique_path(&d.path, "a-cat", ".mp4"),
            d.join("a-cat (2).mp4")
        );
        assert_eq!(unique_path(&d.path, "a:b?", ".mp4"), d.join("ab.mp4"));
        assert_eq!(unique_path(&d.path, "<>", ".mp4"), d.join("PCTool.mp4"));
    }
}
