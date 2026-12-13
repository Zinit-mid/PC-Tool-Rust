//! Chỉ lưu cấu hình HKCU theo cặp hãng/sản phẩm. Không xóa khóa, không nhập .reg.
use super::{
    AppState,
    fixes::{self, FixPreview},
    uninstall::program,
};
use pctool_core::framework::{CancelToken, Error, Fix, FixResult};
use pctool_core::system::{
    ProcessRunner, SystemProcessRunner,
    process::windows_path,
    registry::{Hive, RegKey},
};
use std::time::Duration;
const BASE: &str = r"Software\PCTool\BackupsV1";

fn valid(s: &str) -> bool {
    (3..=100).contains(&s.len())
        && s.trim() == s
        && !s.ends_with('.')
        && s.chars().next().is_some_and(char::is_alphanumeric)
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ._()-".contains(c))
}
fn allowed(v: &str, p: &str) -> bool {
    valid(v)
        && valid(p)
        && ![
            "microsoft",
            "classes",
            "policies",
            "windows",
            "wow6432node",
            "pctool",
            "clients",
            "registeredapplications",
            "environment",
            "activemovie",
            "odbc",
        ]
        .contains(&v.to_ascii_lowercase().as_str())
}
fn key(v: &str, p: &str) -> String {
    format!(r"Software\{v}\{p}")
}
fn backup(v: &str, p: &str) -> String {
    format!(r"{BASE}\{v}\{p}")
}
fn marker(snapshot: &str) -> String {
    format!(
        r"Software\PCTool\VerifiedV1\{}",
        snapshot
            .strip_prefix(BASE)
            .unwrap_or("")
            .trim_start_matches('\\')
    )
}
fn read(path: &str) -> Option<RegKey> {
    RegKey::open(Hive::CurrentUser, path)
}

pub fn candidates(
    state: &AppState,
    token: u64,
    index: usize,
) -> Result<Vec<(String, String, bool)>, String> {
    let app = program(state, token, index)?;
    if !pctool_core::uninstall::UninstallPolicy::evaluate(&app).allowed {
        return Err("Không sao lưu thành phần được bảo vệ.".into());
    }
    let mut pairs = vec![(app.publisher.as_str(), app.name.as_str())];
    let n = app.name.to_lowercase();
    if n.starts_with("wps office") {
        pairs.extend([("Kingsoft", "Office"), ("Kingsoft", "WPS Office")]);
    }
    if n.starts_with("kaspersky") {
        pairs.push(("KasperskyLab", &app.name));
    }
    pairs.sort_unstable();
    pairs.dedup();
    Ok(pairs
        .into_iter()
        .filter(|(v, p)| allowed(v, p) && read(&key(v, p)).is_some())
        .map(|(v, p)| (v.to_string(), p.to_string(), read(&backup(v, p)).is_some()))
        .collect())
}

pub fn saved() -> Vec<(String, String, bool)> {
    let mut rows = Vec::new();
    if let Some(base) = read(BASE) {
        for v in base.subkeys().into_iter().filter(|v| valid(v)).take(200) {
            if let Some(parent) = base.open_sub(&v) {
                for p in parent
                    .subkeys()
                    .into_iter()
                    .filter(|p| allowed(&v, p))
                    .take(200)
                {
                    if read(&marker(&backup(&v, &p))).is_some() {
                        rows.push((v.clone(), p.clone(), read(&key(&v, &p)).is_none()));
                    }
                    if rows.len() >= 500 {
                        return rows;
                    }
                }
            }
        }
    }
    rows
}

pub fn preview(
    state: &AppState,
    token: Option<u64>,
    index: Option<usize>,
    vendor: String,
    product: String,
    restore: bool,
) -> Result<FixPreview, String> {
    if !allowed(&vendor, &product) {
        return Err("Khóa không hợp lệ.".into());
    }
    let found = if restore {
        saved()
    } else {
        candidates(
            state,
            token.ok_or("Chưa chọn danh sách")?,
            index.ok_or("Chưa chọn ứng dụng")?,
        )?
    };
    if !found
        .iter()
        .any(|(v, p, flag)| v == &vendor && p == &product && *flag == restore)
    {
        return Err("Không có nguồn phù hợp hoặc khóa đích đã tồn tại. Hãy quét lại.".into());
    }
    let original = key(&vendor, &product);
    let stored = backup(&vendor, &product);
    let (src, dst) = if restore {
        (stored, original)
    } else {
        (original, stored)
    };
    Ok(fixes::preview(
        state,
        Box::new(CopySettings { src, dst, restore }),
    ))
}
struct CopySettings {
    src: String,
    dst: String,
    restore: bool,
}
impl CopySettings {
    fn run(&self, op: &str, cancel: &CancelToken) -> Result<bool, Error> {
        let src = format!(r"HKCU\{}", self.src);
        let dst = format!(r"HKCU\{}", self.dst);
        let mut args = vec![op, &src, &dst, "/s"];
        if op == "compare" {
            args.push("/on");
        }
        let out = SystemProcessRunner.run(
            &windows_path(r"System32\reg.exe").to_string_lossy(),
            &args,
            Duration::from_secs(90),
            cancel,
        )?;
        Ok(!out.timed_out && out.exit_code == 0)
    }
}
impl Fix for CopySettings {
    fn title(&self) -> &str {
        if self.restore {
            "Khôi phục cấu hình Registry"
        } else {
            "Sao lưu cấu hình Registry"
        }
    }
    fn actions(&self) -> Vec<String> {
        vec![format!(r"Sao chép HKCU\{} sang HKCU\{}",self.src,self.dst),"Gồm các khóa con. Giữ nguyên nguồn, không ghi đè đích. Chỉ lưu trong tài khoản Windows này.".into()]
    }
    fn requires_restore_point(&self) -> bool {
        self.restore
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        cancel.check()?;
        if read(&self.src).is_none() || read(&self.dst).is_some() {
            return Ok(FixResult::failed(
                "Nguồn không đọc được hoặc đích đã tồn tại.",
            ));
        }
        progress(self.title());
        if !self.run("copy", cancel)? {
            return Ok(FixResult::failed(
                "Sao chép chưa hoàn tất. Nguồn được giữ nguyên. Hãy kiểm tra khóa đích.",
            ));
        }
        if !self.restore {
            if !self.run("compare", cancel)? {
                return Ok(FixResult::failed(
                    "Bản sao khác nguồn nên không cho khôi phục.",
                ));
            }
            let done = format!(r"HKCU\{}", marker(&self.dst));
            let r = SystemProcessRunner.run(
                &windows_path(r"System32\reg.exe").to_string_lossy(),
                &["add", &done],
                Duration::from_secs(10),
                cancel,
            )?;
            if r.timed_out || r.exit_code != 0 {
                return Ok(FixResult::failed(
                    "Không lưu được trạng thái xác minh bản sao.",
                ));
            }
        }
        Ok(FixResult::succeeded(format!(
            r"Đã sao chép vào HKCU\{}.",
            self.dst
        )))
    }
    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        self.run("compare", cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_shared_or_nested_paths() {
        assert!(allowed("Kingsoft", "WPS Office"));
        for s in [
            "Microsoft",
            "Classes",
            "Policies",
            "..",
            r"X\Y",
            "PCTool",
            "A/B",
            "foo.",
        ] {
            assert!(!allowed(s, "Example"));
        }
        assert!(!allowed("Kingsoft", r"Office\Other"));
    }

    // Máy ảo Windows dùng một lần của CI. Không chạm cấu hình ứng dụng đã cài.
    #[cfg(windows)]
    #[test]
    fn registry_roundtrip_on_ci() {
        if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
            return;
        }
        let id = format!(
            "PCToolFixture{}{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let src = key(&id, "Original");
        let dst = backup(&id, "Original");
        let target = key(&id, "Restored");
        assert!(read(&src).is_none() && read(&dst).is_none() && read(&target).is_none());
        let cancel = CancelToken::new();
        let fixture = format!(r"HKCU\{src}\Settings");
        let reg = windows_path(r"System32\reg.exe");
        let output = SystemProcessRunner
            .run(
                &reg.to_string_lossy(),
                &[
                    "add",
                    &fixture,
                    "/v",
                    "Theme",
                    "/t",
                    "REG_SZ",
                    "/d",
                    "Tiếng Việt",
                ],
                Duration::from_secs(15),
                &cancel,
            )
            .unwrap();
        assert_eq!(output.exit_code, 0, "{}", output.error);
        let first = CopySettings {
            src: src.clone(),
            dst: dst.clone(),
            restore: false,
        };
        let result = first.execute(&mut |_| {}, &cancel).unwrap();
        assert!(result.is_success(), "{}", result.message);
        assert!(first.verify(&cancel).unwrap());
        assert!(read(&marker(&dst)).is_some());
        assert!(!first.execute(&mut |_| {}, &cancel).unwrap().is_success());
        let back = CopySettings {
            src: dst,
            dst: target.clone(),
            restore: true,
        };
        assert!(back.execute(&mut |_| {}, &cancel).unwrap().is_success());
        assert!(back.verify(&cancel).unwrap());
        assert_eq!(
            read(&format!(r"{target}\Settings")).unwrap().text("Theme"),
            "Tiếng Việt"
        );
        assert!(!back.execute(&mut |_| {}, &cancel).unwrap().is_success());
    }
}
