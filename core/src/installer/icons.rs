//! Icon gốc cho màn hình Cài nhanh: ghép app trong danh sách với chương trình ĐÃ CÀI trên máy
//! (đọc Registry, chỉ đọc), rồi lấy icon từ file exe/ico của chương trình đó thành ảnh PNG 32×32.
//!
//! - App chưa cài thì máy chưa có file icon: giao diện hiện ô chữ cái.
//! - Ghép theo TÊN nên có thể nhầm vài app tên giống nhau (chỉ ảnh hưởng icon và nhãn "Đã cài").
//! - Đường dẫn đưa vào đoạn PowerShell dạng Base64 (UTF-16LE), không ghép chữ vào lệnh.
//! - Ảnh trả về được kiểm tra: đúng PNG, không quá [`MAX_ICON_BASE64`].

use std::collections::BTreeMap;

use crate::framework::{CancelToken, Error};
use crate::system::{PowerShellRunner, ScriptRunner};
use crate::uninstall::{InstalledProgram, ProgramIcon, scan_installed_programs};

/// Ảnh icon (Base64) dài tối đa bấy nhiêu ký tự; lớn hơn thì bỏ, hiện ô chữ cái.
pub const MAX_ICON_BASE64: usize = 64 * 1024;
/// Mỗi lần chạy PowerShell lấy tối đa bấy nhiêu icon (giới hạn độ dài dòng lệnh của Windows).
pub const ICONS_PER_SCRIPT: usize = 12;
/// Tên app ngắn hơn bấy nhiêu ký tự thì không ghép (dễ nhầm).
const MIN_NAME_CHARS: usize = 3;

/// Kết quả cho một app trong danh sách.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppIcon {
    pub id: String,
    /// Tên chương trình đã cài trên máy (để hiện khi rê chuột).
    pub installed_as: String,
    /// `data:image/png;base64,...`; không lấy được thì `None` (giao diện hiện ô chữ cái).
    pub icon: Option<String>,
}

/// Tách tên thành các từ thường (chữ + số), bỏ phần trong ngoặc: "Videomass (cắt/ghép)" → ["videomass"].
fn words(name: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut depth = 0usize;
    for c in name.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn contains_run(hay: &[String], needle: &[String]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| hay[i..i + needle.len()] == *needle)
}

/// Tìm chương trình đã cài ứng với tên app: các từ của tên app phải nằm liền nhau trong tên
/// chương trình ("7-Zip" ↔ "7-Zip 23.01 (x64)", "OneDrive" ↔ "Microsoft OneDrive").
/// Ưu tiên tên bắt đầu bằng tên app, rồi tên ngắn hơn. Bỏ thành phần hệ thống và bản vá.
pub fn match_program<'a>(
    app_name: &str,
    programs: &'a [InstalledProgram],
) -> Option<&'a InstalledProgram> {
    let want = words(app_name);
    if want.iter().map(|w| w.chars().count()).sum::<usize>() < MIN_NAME_CHARS {
        return None;
    }
    programs
        .iter()
        .filter(|p| !p.is_system_component && p.parent_key.trim().is_empty())
        .filter_map(|p| contains_run(&words(&p.name), &want).map(|at| (at != 0, p.name.len(), p)))
        .min_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)))
        .map(|(_, _, p)| p)
}

/// Đoạn PowerShell cố định: với mỗi đường dẫn (Base64) lấy icon kèm file, thu về PNG 32×32.
/// In ra mảng JSON, mỗi phần tử là Base64 của PNG hoặc chuỗi rỗng, cùng thứ tự đầu vào.
pub fn icon_script(paths: &[String]) -> String {
    let list: Vec<String> = paths
        .iter()
        .map(|p| format!("'{}'", PowerShellRunner::encode(p)))
        .collect();
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.Drawing
$list = @({})
$out = @()
foreach ($b in $list) {{
  $png = ''
  try {{
    $p = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($b))
    $ico = [System.Drawing.Icon]::ExtractAssociatedIcon($p)
    if ($ico) {{
      $src = $ico.ToBitmap()
      $bmp = New-Object System.Drawing.Bitmap 32, 32
      $g = [System.Drawing.Graphics]::FromImage($bmp)
      $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $g.DrawImage($src, 0, 0, 32, 32)
      $ms = New-Object System.IO.MemoryStream
      $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
      $png = [Convert]::ToBase64String($ms.ToArray())
      $g.Dispose(); $bmp.Dispose(); $src.Dispose(); $ico.Dispose(); $ms.Dispose()
    }}
  }} catch {{ $png = '' }}
  $out += $png
}}
ConvertTo-Json -InputObject @($out) -Compress
"#,
        list.join(",")
    )
}

/// PNG bắt đầu bằng 8 byte `89 50 4E 47 0D 0A 1A 0A`, Base64 là `iVBORw0KGgo`.
const PNG_B64_PREFIX: &str = "iVBORw0KGgo";

/// Kiểm tra một ảnh Base64 và đổi thành data URL. Sai dạng / quá lớn thì `None`.
pub fn png_data_url(b64: &str) -> Option<String> {
    let b64 = b64.trim();
    if b64.len() > MAX_ICON_BASE64 || !b64.starts_with(PNG_B64_PREFIX) || b64.len() % 4 != 0 {
        return None;
    }
    if !b64
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/' || c == b'=')
    {
        return None;
    }
    Some(format!("data:image/png;base64,{b64}"))
}

/// Đọc kết quả của [`icon_script`]: đúng `count` phần tử, phần tử lỗi thành `None`.
pub fn parse_icon_output(json: &str, count: usize) -> Vec<Option<String>> {
    let parsed: Vec<serde_json::Value> = match serde_json::from_str(json.trim()) {
        Ok(serde_json::Value::Array(a)) => a,
        Ok(v @ serde_json::Value::String(_)) => vec![v],
        _ => Vec::new(),
    };
    (0..count)
        .map(|i| {
            parsed
                .get(i)
                .and_then(|v| v.as_str())
                .and_then(png_data_url)
        })
        .collect()
}

/// Lấy ảnh PNG (data URL) cho từng đường dẫn file icon, mỗi lần PowerShell tối đa
/// [`ICONS_PER_SCRIPT`] file. Đường dẫn nào lỗi thì không có trong kết quả (không làm hỏng cả danh sách).
pub fn load_images(
    run: &dyn ScriptRunner,
    paths: &[String],
    cancel: &CancelToken,
) -> Result<BTreeMap<String, String>, Error> {
    let mut images: BTreeMap<String, String> = BTreeMap::new();
    for chunk in paths.chunks(ICONS_PER_SCRIPT) {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let Ok(out) = run.run(&icon_script(chunk), cancel) else {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            continue;
        };
        if out.exit_code != 0 {
            continue;
        }
        for (path, img) in chunk
            .iter()
            .zip(parse_icon_output(&out.output, chunk.len()))
        {
            if let Some(img) = img {
                images.insert(path.clone(), img);
            }
        }
    }
    Ok(images)
}

/// Ghép danh sách app (`(mã, tên)`) với chương trình đã cài rồi lấy icon.
/// `file_exists` để test; bản thật kiểm tra file có trên máy.
pub fn load_icons_with(
    run: &dyn ScriptRunner,
    apps: &[(String, String)],
    file_exists: &dyn Fn(&str) -> bool,
    cancel: &CancelToken,
) -> Result<Vec<AppIcon>, Error> {
    let programs = scan_installed_programs(run, cancel)?;
    let mut found: Vec<(String, String, Option<String>)> = Vec::new();
    for (id, name) in apps {
        if let Some(p) = match_program(name, &programs) {
            let path = ProgramIcon::path_from(&p.display_icon, &p.uninstall_string, file_exists);
            found.push((id.clone(), p.name.clone(), path));
        }
    }

    // Mỗi file icon chỉ đọc một lần.
    let mut unique: Vec<String> = found.iter().filter_map(|f| f.2.clone()).collect();
    unique.sort();
    unique.dedup();
    let images = load_images(run, &unique, cancel)?;

    Ok(found
        .into_iter()
        .map(|(id, installed_as, path)| AppIcon {
            id,
            installed_as,
            icon: path.and_then(|p| images.get(&p).cloned()),
        })
        .collect())
}

/// Như [`load_icons_with`], kiểm tra file icon có thật trên máy.
pub fn load_icons(
    run: &dyn ScriptRunner,
    apps: &[(String, String)],
    cancel: &CancelToken,
) -> Result<Vec<AppIcon>, Error> {
    load_icons_with(run, apps, &|p| std::path::Path::new(p).is_file(), cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::PowerShellOutput;
    use std::sync::Mutex;

    fn ok(out: impl Into<String>) -> PowerShellOutput {
        PowerShellOutput {
            exit_code: 0,
            output: out.into(),
            error: String::new(),
            timed_out: false,
        }
    }

    fn prog(name: &str, icon: &str) -> InstalledProgram {
        InstalledProgram {
            hive: "HKLM".into(),
            key: name.into(),
            name: name.into(),
            display_icon: icon.into(),
            ..Default::default()
        }
    }

    fn names(list: &[InstalledProgram], app: &str) -> Option<String> {
        match_program(app, list).map(|p| p.name.clone())
    }

    #[test]
    fn matches_by_whole_words() {
        let mut sys = prog("Zalo Helper", "");
        sys.is_system_component = true;
        let mut patch = prog("Zalo", "");
        patch.parent_key = "X".into();
        let list = vec![
            prog("7-Zip 23.01 (x64)", ""),
            prog("Microsoft OneDrive", ""),
            prog("Zoom Plugin for Microsoft Outlook", ""),
            prog("Zoom Workplace", ""),
            prog("VLC media player", ""),
            prog("Mozilla Firefox (x64 en-US)", ""),
            prog("Cốc Cốc", ""),
            prog("Videomass", ""),
            sys,
            patch,
        ];
        assert_eq!(names(&list, "7-Zip").as_deref(), Some("7-Zip 23.01 (x64)"));
        assert_eq!(
            names(&list, "OneDrive").as_deref(),
            Some("Microsoft OneDrive")
        );
        assert_eq!(names(&list, "Zoom").as_deref(), Some("Zoom Workplace"));
        assert_eq!(names(&list, "VLC").as_deref(), Some("VLC media player"));
        assert_eq!(
            names(&list, "Firefox").as_deref(),
            Some("Mozilla Firefox (x64 en-US)")
        );
        assert_eq!(names(&list, "Cốc Cốc").as_deref(), Some("Cốc Cốc"));
        assert_eq!(
            names(&list, "Videomass (cắt/ghép video)").as_deref(),
            Some("Videomass")
        );
        // Không ghép nửa từ, tên quá ngắn, thành phần hệ thống, bản vá.
        assert_eq!(names(&list, "Zipper"), None);
        assert_eq!(names(&list, "7"), None);
        assert_eq!(names(&list, "Zalo"), None);
        assert_eq!(names(&list, "Brave"), None);
    }

    #[test]
    fn png_is_checked() {
        let ok = "iVBORw0KGgoAAAA=";
        assert_eq!(
            png_data_url(ok).as_deref(),
            Some("data:image/png;base64,iVBORw0KGgoAAAA=")
        );
        assert!(png_data_url("R0lGODlhAQABAAAAACw=").is_none(), "GIF");
        assert!(png_data_url("iVBORw0KGgo<>\"'").is_none());
        assert!(png_data_url("iVBORw0KGgoAA").is_none(), "độ dài sai");
        let huge = format!("{PNG_B64_PREFIX}{}", "A".repeat(MAX_ICON_BASE64 + 1));
        assert!(png_data_url(&huge).is_none(), "ảnh quá lớn bị bỏ");
        assert_eq!(png_data_url(""), None);
    }

    #[test]
    fn parse_output_keeps_order_and_count() {
        let got = parse_icon_output(r#"["iVBORw0KGgoAAAA=","","bad"]"#, 3);
        assert!(got[0].is_some());
        assert_eq!(got[1..], [None, None]);
        assert_eq!(parse_icon_output("\"iVBORw0KGgoAAAA=\"", 1).len(), 1);
        assert!(parse_icon_output("\"iVBORw0KGgoAAAA=\"", 1)[0].is_some());
        assert_eq!(parse_icon_output("rác", 2), vec![None, None]);
    }

    #[test]
    fn script_never_contains_raw_path() {
        let p = r"C:\Program Files\A'; Remove-Item C:\ -Recurse; '\a.exe".to_string();
        let s = icon_script(std::slice::from_ref(&p));
        assert!(!s.contains("Remove-Item"));
        assert!(s.contains(&PowerShellRunner::encode(&p)));
        assert!(s.contains("ExtractAssociatedIcon"));
    }

    #[test]
    fn load_icons_matches_reads_once_and_survives_icon_errors() {
        let programs = r#"[
            {"hive":"HKLM","key":"chrome","name":"Google Chrome","icon":"C:\\c\\chrome.exe,0"},
            {"hive":"HKLM","key":"7z","name":"7-Zip 23.01","icon":"C:\\7\\7z.exe"},
            {"hive":"HKLM","key":"vlc","name":"VLC media player","icon":"C:\\khong-co.ico"}
        ]"#;
        let calls = Mutex::new(0usize);
        let run = |script: &str, _c: &CancelToken| -> Result<PowerShellOutput, Error> {
            if script.contains("Uninstall") {
                return Ok(ok(programs));
            }
            *calls.lock().unwrap() += 1;
            // Đường dẫn xếp thứ tự: 7z trước chrome.
            assert!(script.contains(&PowerShellRunner::encode(r"C:\7\7z.exe")));
            Ok(ok(r#"["","iVBORw0KGgoAAAA="]"#))
        };
        let apps: Vec<(String, String)> = [
            ("chrome", "Google Chrome"),
            ("chrome2", "Chrome"),
            ("7zip", "7-Zip"),
            ("vlc", "VLC"),
            ("brave", "Brave"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let exists = |p: &str| p != r"C:\khong-co.ico";
        let got = load_icons_with(&run, &apps, &exists, &CancelToken::new()).unwrap();
        assert_eq!(*calls.lock().unwrap(), 1, "2 file icon, một lần chạy");
        let by = |id: &str| got.iter().find(|a| a.id == id).cloned();
        assert!(
            by("chrome")
                .unwrap()
                .icon
                .unwrap()
                .starts_with("data:image/png")
        );
        assert!(by("chrome2").unwrap().icon.is_some(), "cùng file icon");
        let z = by("7zip").unwrap();
        assert_eq!(z.installed_as, "7-Zip 23.01");
        assert_eq!(z.icon, None, "icon lỗi thì để ô chữ cái");
        assert_eq!(by("vlc").unwrap().icon, None, "file icon không có");
        assert!(by("brave").is_none(), "chưa cài");
    }

    #[test]
    fn icon_script_failure_still_lists_installed() {
        let run = |script: &str, _c: &CancelToken| -> Result<PowerShellOutput, Error> {
            if script.contains("Uninstall") {
                Ok(ok(
                    r#"[{"hive":"HKLM","key":"z","name":"Zalo","icon":"C:\\z.exe"}]"#,
                ))
            } else {
                Err(Error::other("hỏng"))
            }
        };
        let apps = vec![("zalo".to_string(), "Zalo".to_string())];
        let got = load_icons_with(&run, &apps, &|_| true, &CancelToken::new()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].icon, None);
    }
}
