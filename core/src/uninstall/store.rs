//! Ứng dụng Microsoft Store (gói MSIX/Appx) của tài khoản đang dùng: đọc danh sách, chính sách
//! chặn gói lõi Windows, gỡ bằng Remove-AppxPackage. Viết lại từ PCTool.Core/Uninstall/StoreApps.cs (C#).

use std::sync::Arc;
use std::time::Duration;

use super::program::UninstallVerdict;
use super::text::{JsonObject, bool_of, cmp_ci, json_items, str_of, tail_chars, utf16_len};
use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::{PowerShellRunner, ScriptRunner};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreApp {
    pub name: String,
    pub package_full_name: String,
    pub version: String,
    pub publisher: String,
    pub is_framework: bool,
    pub non_removable: bool,
    pub signature_kind: String,
    pub is_resource: bool,
}

impl StoreApp {
    /// Tên nhà phát hành dễ đọc (phần `CN=...`).
    pub fn publisher_text(&self) -> String {
        let p = &self.publisher;
        let cn = p.find("CN=").map(|i| &p[i + 3..]).and_then(|rest| {
            let end = rest.find(',').unwrap_or(rest.len());
            (end > 0).then(|| &rest[..end])
        });
        cn.unwrap_or(p).trim_matches(['"', ' ']).to_string()
    }
}

/// Đoạn PowerShell cố định (CHỈ ĐỌC), giữ nguyên như bản C#.
pub const STORE_APPS_SCRIPT: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$out = @(Get-AppxPackage | ForEach-Object {
  [pscustomobject]@{
    name = [string]$_.Name; full = [string]$_.PackageFullName; version = [string]$_.Version; publisher = [string]$_.Publisher
    framework = [bool]$_.IsFramework; nonremovable = [bool]$_.NonRemovable; sig = [string]$_.SignatureKind; resource = [bool]$_.IsResourcePackage
  }
})
@($out) | ConvertTo-Json -Compress -Depth 3
"#;

pub fn scan_store_apps(
    run: &dyn ScriptRunner,
    cancel: &CancelToken,
) -> Result<Vec<StoreApp>, Error> {
    let r = run.run(STORE_APPS_SCRIPT, cancel)?;
    if r.exit_code != 0 {
        return Err(Error::other(format!(
            "Không đọc được danh sách ứng dụng Store: {}",
            r.error.trim()
        )));
    }
    parse_store_apps(&r.output)
}

pub fn parse_store_apps(json: &str) -> Result<Vec<StoreApp>, Error> {
    let items = json_items(json)
        .map_err(|_| Error::other("Không đọc được danh sách ứng dụng Store (kết quả lạ)."))?;
    let mut list: Vec<StoreApp> = items.iter().filter_map(app_from).collect();
    list.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    Ok(list)
}

fn app_from(e: &JsonObject) -> Option<StoreApp> {
    let name = str_of(e, "name").trim().to_string();
    let full = str_of(e, "full").trim().to_string();
    if name.is_empty() || full.is_empty() {
        return None;
    }
    Some(StoreApp {
        name,
        package_full_name: full,
        version: str_of(e, "version"),
        publisher: str_of(e, "publisher"),
        is_framework: bool_of(e, "framework"),
        non_removable: bool_of(e, "nonremovable"),
        signature_kind: str_of(e, "sig"),
        is_resource: bool_of(e, "resource"),
    })
}

/// Tiền tố tên gói của thành phần Windows (viết thường): gỡ có thể làm hỏng Start, tìm kiếm,
/// Store, cài đặt, bảo mật...
const PROTECTED_PREFIXES: &[&str] = &[
    "microsoft.windows.",
    "microsoft.windowsstore",
    "microsoft.storepurchaseapp",
    "microsoft.desktopappinstaller",
    "microsoft.vclibs",
    "microsoft.net.",
    "microsoft.ui.xaml",
    "microsoft.sechealthui",
    "microsoft.aad.",
    "microsoft.accountscontrol",
    "microsoft.lockapp",
    "microsoft.creddialoghost",
    "microsoft.ecapp",
    "microsoft.bioenrollment",
    "microsoft.asynctextservice",
    "microsoft.xboxidentityprovider",
    "microsoft.services.store",
    "microsoft.windowsappruntime",
    "microsoft.webview",
    "microsoft.microsoftedge",
    "microsoft.win32webviewhost",
    "microsoft.edge",
    "windows.",
    "microsoftwindows.",
    "ncsiuwpapp",
];

pub struct StoreAppPolicy;

impl StoreAppPolicy {
    /// Tên đầy đủ gói: `Tên_PhiênBản_KiếnTrúc_MãNgônNgữ_MãNhàPhátHành(13 ký tự)`.
    /// Giống regex C# `^[A-Za-z0-9.\-]+_[0-9.]+_[A-Za-z0-9]+_[A-Za-z0-9.\-]*_[a-z0-9]{13}$`.
    /// Không có dấu nháy/khoảng trắng nên không thể chèn lệnh.
    pub fn is_valid_full_name(s: &str) -> bool {
        if s.is_empty() || utf16_len(s) > 200 {
            return false;
        }
        let parts: Vec<&str> = s.split('_').collect();
        let [name, version, arch, resource, publisher_id] = parts.as_slice() else {
            return false;
        };
        let name_char = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
        !name.is_empty()
            && name.chars().all(name_char)
            && !version.is_empty()
            && version.chars().all(|c| c.is_ascii_digit() || c == '.')
            && !arch.is_empty()
            && arch.chars().all(|c| c.is_ascii_alphanumeric())
            && resource.chars().all(name_char)
            && publisher_id.len() == 13
            && publisher_id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    }

    fn is_protected(name: &str) -> bool {
        let lower = name.to_lowercase();
        PROTECTED_PREFIXES.iter().any(|p| lower.starts_with(p)) || starts_with_guid_like(&lower)
    }

    pub fn evaluate(a: &StoreApp) -> UninstallVerdict {
        if !Self::is_valid_full_name(&a.package_full_name) {
            return UninstallVerdict::blocked("Tên gói không hợp lệ.");
        }
        if a.is_framework {
            return UninstallVerdict::blocked(
                "Thư viện dùng chung của Windows/ứng dụng, không cho gỡ.",
            );
        }
        if a.is_resource {
            return UninstallVerdict::blocked("Gói tài nguyên (ngôn ngữ...), không cho gỡ riêng.");
        }
        if a.non_removable {
            return UninstallVerdict::blocked("Windows đánh dấu không thể gỡ.");
        }
        if a.signature_kind.eq_ignore_ascii_case("System") {
            return UninstallVerdict::blocked("Gói hệ thống của Windows, không cho gỡ.");
        }
        if Self::is_protected(&a.name) {
            return UninstallVerdict::blocked(
                "Thành phần lõi của Windows (Start, Store, Edge, cài đặt, bảo mật...), gỡ có thể làm hỏng máy.",
            );
        }
        UninstallVerdict::allowed(Some(
            "Gỡ cho tài khoản Windows đang dùng. Có thể cài lại từ Microsoft Store.",
        ))
    }
}

/// Bắt đầu bằng `xxxxxxxx-xxxx-` (x là chữ số hex), như regex C# `[0-9a-f]{8}-[0-9a-f]{4}-`.
fn starts_with_guid_like(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 14
        && b[..14].iter().enumerate().all(|(i, c)| match i {
            8 | 13 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Gỡ một ứng dụng Store (Remove-AppxPackage) cho tài khoản đang dùng, qua FixExecutor.
pub struct StoreAppFix {
    app: StoreApp,
    title: String,
    run: Arc<dyn ScriptRunner>,
}

impl StoreAppFix {
    /// Gỡ gói lớn có thể lâu: cho PowerShell tối đa 5 phút.
    pub const TIMEOUT: Duration = Duration::from_secs(300);

    pub fn for_this_pc(app: StoreApp) -> Result<Self, String> {
        Self::new(app, Arc::new(PowerShellRunner::new(Self::TIMEOUT)))
    }

    /// Kiểm tra chính sách lần nữa ngay ở đây (trước khi chạy quyền Admin).
    pub fn new(app: StoreApp, run: Arc<dyn ScriptRunner>) -> Result<Self, String> {
        let v = StoreAppPolicy::evaluate(&app);
        if !v.allowed {
            return Err(v.reason);
        }
        Ok(Self {
            title: format!("Gỡ ứng dụng Store {}", app.name),
            app,
            run,
        })
    }

    /// Đoạn lệnh gỡ. Tên gói đã qua [`StoreAppPolicy::is_valid_full_name`] (chỉ chữ, số, `._-`).
    pub fn script(&self) -> String {
        format!(
            "try {{ Remove-AppxPackage -Package '{}' -ErrorAction Stop }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}",
            self.app.package_full_name
        )
    }
}

impl Fix for StoreAppFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Gỡ ứng dụng Store \"{}\" {} (gói {}) khỏi tài khoản Windows đang dùng",
                self.app.name, self.app.version, self.app.package_full_name
            ),
            "Dữ liệu của ứng dụng trong tài khoản này sẽ mất".into(),
            "Có thể cài lại từ Microsoft Store".into(),
            "Sau đó đọc lại danh sách để kiểm tra gói đã biến mất chưa".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        true
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress(&format!("Đang gỡ {}...", self.app.name));
        let r = self.run.run(&self.script(), cancel)?;
        if r.exit_code != 0 {
            return Ok(FixResult::failed(format!(
                "Không gỡ được: {}",
                tail_chars(r.error.trim(), 300)
            )));
        }
        Ok(FixResult::succeeded(format!("Đã gỡ {}.", self.app.name)))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let now = scan_store_apps(self.run.as_ref(), cancel)?;
        Ok(!now.iter().any(|a| {
            a.package_full_name
                .eq_ignore_ascii_case(&self.app.package_full_name)
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};
    use crate::system::PowerShellOutput;

    const FULL: &str = "Microsoft.XboxGamingOverlay_7.1.0.0_x64__8wekyb3d8bbwe";

    fn a() -> StoreApp {
        StoreApp {
            name: "Microsoft.XboxGamingOverlay".into(),
            package_full_name: FULL.into(),
            version: "7.1.0.0".into(),
            publisher: "CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond".into(),
            signature_kind: "Store".into(),
            ..Default::default()
        }
    }

    fn with(f: impl FnOnce(&mut StoreApp)) -> StoreApp {
        let mut x = a();
        f(&mut x);
        x
    }

    fn allowed(x: &StoreApp) -> bool {
        StoreAppPolicy::evaluate(x).allowed
    }

    fn out(code: i32, output: &str, error: &str) -> Result<PowerShellOutput, Error> {
        Ok(PowerShellOutput {
            exit_code: code,
            output: output.into(),
            error: error.into(),
            timed_out: false,
        })
    }

    fn real() -> FixOptions {
        FixOptions {
            dry_run: false,
            safe_mode: false,
            create_restore_point: false,
        }
    }

    fn run(fix: &dyn Fix, options: FixOptions) -> crate::framework::FixResult {
        FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            fix,
            options,
            &mut |_| {},
            &CancelToken::new(),
        )
    }

    #[test]
    fn parse_array_single_garbage_and_publisher_text() {
        let json = r#"[{"name":"Zeta","full":"Zeta_1.0.0.0_x64__8wekyb3d8bbwe","version":"1.0.0.0","publisher":"CN=Zeta Inc, O=Zeta","framework":false,"nonremovable":false,"sig":"Store","resource":false},{"name":"alpha","full":"alpha_2.0.0.0_x64__8wekyb3d8bbwe","version":"2","publisher":"","framework":true,"nonremovable":true,"sig":"System","resource":false},{"name":"","full":"x"}]"#;
        let list = parse_store_apps(json).unwrap();
        let names: Vec<&str> = list.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta"]);
        assert_eq!(list[1].publisher_text(), "Zeta Inc");
        assert!(list[0].is_framework);
        assert_eq!(list[0].publisher_text(), "");
        assert_eq!(
            parse_store_apps(r#"{"name":"One","full":"One_1.0.0.0_x64__8wekyb3d8bbwe"}"#)
                .unwrap()
                .len(),
            1
        );
        assert!(parse_store_apps("").unwrap().is_empty());
        assert!(parse_store_apps("không phải json").is_err());
    }

    #[test]
    fn scan_script_is_read_only() {
        for bad in ["Remove-", "Set-", "New-Item", "Stop-", "Add-AppxPackage"] {
            assert!(!STORE_APPS_SCRIPT.contains(bad), "{bad}");
        }
    }

    #[test]
    fn scan_reports_script_failure() {
        let r = |_: &str, _: &CancelToken| out(1, "", "lỗi");
        assert!(scan_store_apps(&r, &CancelToken::new()).is_err());
    }

    #[test]
    fn policy_allows_normal_store_app() {
        let v = StoreAppPolicy::evaluate(&a());
        assert!(v.allowed);
        assert!(v.warning.is_some());
    }

    #[test]
    fn policy_blocks_core_windows_packages() {
        for name in [
            "Microsoft.Windows.ShellExperienceHost",
            "Microsoft.WindowsStore",
            "Microsoft.DesktopAppInstaller",
            "Microsoft.VCLibs.140.00",
            "Microsoft.UI.Xaml.2.8",
            "Microsoft.SecHealthUI",
            "Microsoft.MicrosoftEdge.Stable",
            "MicrosoftWindows.Client.CBS",
            "Windows.PrintDialog",
            "c5e2524a-ea46-4f67-841f-6a9465d9d515",
            "C5E2524A-EA46-4f67-841f-6a9465d9d515",
            "Microsoft.WindowsAppRuntime.1.5",
        ] {
            assert!(!allowed(&with(|x| x.name = name.into())), "{name}");
        }
        assert!(allowed(&with(
            |x| x.name = "Microsoft.WindowsCalculator".into()
        )));
        assert!(allowed(&with(|x| x.name = "SpotifyAB.SpotifyMusic".into())));
    }

    #[test]
    fn policy_blocks_framework_resource_non_removable_system_and_bad_name() {
        assert!(!allowed(&with(|x| x.is_framework = true)));
        assert!(!allowed(&with(|x| x.is_resource = true)));
        assert!(!allowed(&with(|x| x.non_removable = true)));
        assert!(!allowed(&with(|x| x.signature_kind = "System".into())));
        assert!(!allowed(&with(
            |x| x.package_full_name = "x'; calc; '_1.0_x64__8wekyb3d8bbwe".into()
        )));
        assert!(!allowed(&with(|x| x.package_full_name.clear())));
    }

    #[test]
    fn full_name_validation() {
        assert!(StoreAppPolicy::is_valid_full_name(FULL));
        assert!(StoreAppPolicy::is_valid_full_name(
            "Foo-Bar.App_1.2.3.4_neutral_en-us_8wekyb3d8bbwe"
        ));
        assert!(!StoreAppPolicy::is_valid_full_name(
            "a b_1.0_x64__8wekyb3d8bbwe"
        ));
        assert!(!StoreAppPolicy::is_valid_full_name("a_1.0_x64__short"));
        assert!(!StoreAppPolicy::is_valid_full_name(""));
        assert!(!StoreAppPolicy::is_valid_full_name(
            "a_1.0_x64__8WEKYB3D8BBWE"
        ));
        assert!(!StoreAppPolicy::is_valid_full_name(
            "a_1.0_x64_x_y_8wekyb3d8bbwe"
        ));
        assert!(!StoreAppPolicy::is_valid_full_name(&format!("{FULL}\n")));
    }

    #[test]
    fn fix_refuses_blocked_app() {
        let never = Arc::new(|_: &str, _: &CancelToken| out(0, "", ""));
        assert!(
            StoreAppFix::new(
                with(|x| x.name = "Microsoft.WindowsStore".into()),
                never.clone()
            )
            .is_err()
        );
        assert!(StoreAppFix::new(with(|x| x.is_framework = true), never).is_err());
    }

    #[test]
    fn fix_metadata_and_script_contains_only_validated_name() {
        let fix =
            StoreAppFix::new(a(), Arc::new(|_: &str, _: &CancelToken| out(0, "", ""))).unwrap();
        assert!(fix.requires_restore_point());
        assert!(!fix.is_undoable());
        let script = fix.script();
        assert!(script.contains(&format!("'{FULL}'")));
        assert!(script.contains("Remove-AppxPackage"));
        assert!(!script.contains("-AllUsers"));
        assert!(fix.actions().iter().any(|x| x.contains(FULL)));
    }

    #[test]
    fn fix_dry_run_never_runs_script() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let fix = StoreAppFix::new(
            a(),
            Arc::new(move |_: &str, _: &CancelToken| {
                c.fetch_add(1, Ordering::SeqCst);
                out(0, "", "")
            }),
        )
        .unwrap();
        assert_eq!(
            run(&fix, FixOptions::default()).outcome,
            FixOutcome::Simulated
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn fix_succeeds_when_package_gone_after_remove() {
        let scripts = Arc::new(Mutex::new(Vec::<String>::new()));
        let sc = scripts.clone();
        let fix = StoreAppFix::new(
            a(),
            Arc::new(move |s: &str, _: &CancelToken| {
                sc.lock().unwrap().push(s.to_string());
                out(
                    0,
                    if s.contains("Remove-AppxPackage") {
                        ""
                    } else {
                        "[]"
                    },
                    "",
                )
            }),
        )
        .unwrap();
        let res = run(&fix, real());
        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        assert!(
            scripts
                .lock()
                .unwrap()
                .iter()
                .any(|s| s.contains("Remove-AppxPackage"))
        );
    }

    #[test]
    fn fix_reports_still_present_when_package_remains() {
        let json = r#"[{"name":"Microsoft.XboxGamingOverlay","full":"Microsoft.XboxGamingOverlay_7.1.0.0_x64__8wekyb3d8bbwe","version":"7.1.0.0","publisher":"","framework":false,"nonremovable":false,"sig":"Store","resource":false}]"#;
        let fix = StoreAppFix::new(
            a(),
            Arc::new(move |s: &str, _: &CancelToken| {
                out(
                    0,
                    if s.contains("Remove-AppxPackage") {
                        ""
                    } else {
                        json
                    },
                    "",
                )
            }),
        )
        .unwrap();
        assert_eq!(run(&fix, real()).outcome, FixOutcome::StillPresent);
    }

    #[test]
    fn fix_fails_when_script_fails() {
        let fix = StoreAppFix::new(
            a(),
            Arc::new(|_: &str, _: &CancelToken| out(1, "", "0x80073CFA: bị chặn")),
        )
        .unwrap();
        let res = run(&fix, real());
        assert_eq!(res.outcome, FixOutcome::Failed);
        assert!(res.message.contains("0x80073CFA"));
    }

    #[test]
    fn fix_error_message_keeps_last_300_chars() {
        let long = format!("{}CUỐI", "x".repeat(500));
        let fix = StoreAppFix::new(
            a(),
            Arc::new(move |_: &str, _: &CancelToken| out(1, "", &long)),
        )
        .unwrap();
        let res = run(&fix, real());
        assert!(res.message.ends_with("CUỐI"));
        assert!(res.message.chars().count() < 330);
    }
}
