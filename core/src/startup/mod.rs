//! Khởi động cùng Windows: liệt kê (CHỈ ĐỌC) 3 khóa Run, 2 thư mục Startup và tác vụ hẹn giờ chạy
//! khi đăng nhập / bật máy (bỏ qua tác vụ của Windows dưới `\Microsoft\`), và tắt / bật lại một mục
//! bằng đúng cách Task Manager làm (giá trị StartupApproved) hoặc đổi Enabled của tác vụ hẹn giờ.
//! Không xóa mục nào, không đụng chương trình. Viết lại từ PCTool.Core/Startup/StartupItems.cs.
//! Ý tưởng các nơi tự chạy tham khảo Autoruns (Sysinternals), không chép code.

use std::sync::Arc;

use serde::Deserialize;

use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::powershell::base64;
use crate::system::{PowerShellRunner, ScriptRunner};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum StartupLocation {
    Package,
    HkcuRun,
    HklmRun,
    HklmRun32,
    UserFolder,
    CommonFolder,
    Task,
}

impl StartupLocation {
    pub fn code(self) -> &'static str {
        match self {
            Self::Package => "Package",
            Self::HkcuRun => "HkcuRun",
            Self::HklmRun => "HklmRun",
            Self::HklmRun32 => "HklmRun32",
            Self::UserFolder => "UserFolder",
            Self::CommonFolder => "CommonFolder",
            Self::Task => "Task",
        }
    }

    /// Nơi đặt, tiếng Việt dễ hiểu.
    pub fn where_text(self) -> &'static str {
        match self {
            Self::Package => "Ứng dụng đóng gói của Windows",
            Self::HkcuRun => "Tài khoản của bạn",
            Self::HklmRun => "Mọi tài khoản",
            Self::HklmRun32 => "Mọi tài khoản (32-bit)",
            Self::UserFolder => "Thư mục Startup của bạn",
            Self::CommonFolder => "Thư mục Startup chung",
            Self::Task => "Tác vụ hẹn giờ (khi đăng nhập/bật máy)",
        }
    }

    pub fn is_folder(self) -> bool {
        matches!(self, Self::UserFolder | Self::CommonFolder)
    }

    fn run_key(self) -> Option<&'static str> {
        match self {
            Self::HkcuRun => Some(r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"),
            Self::HklmRun => Some(r"HKLM:\Software\Microsoft\Windows\CurrentVersion\Run"),
            Self::HklmRun32 => {
                Some(r"HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run")
            }
            _ => None,
        }
    }

    fn approved_key(self) -> Option<&'static str> {
        match self {
            Self::HkcuRun => Some(
                r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            ),
            Self::HklmRun => Some(
                r"HKLM:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            ),
            Self::HklmRun32 => Some(
                r"HKLM:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
            ),
            Self::UserFolder => Some(
                r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
            ),
            Self::CommonFolder => Some(
                r"HKLM:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
            ),
            Self::Task | Self::Package => None,
        }
    }

    /// Tên thư mục đặc biệt cho `[Environment]::GetFolderPath`.
    fn folder_name(self) -> Option<&'static str> {
        match self {
            Self::UserFolder => Some("Startup"),
            Self::CommonFolder => Some("CommonStartup"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupItem {
    pub location: StartupLocation,
    /// Tên giá trị Run, tên file trong thư mục Startup, hoặc `\Thư mục\Tên` của tác vụ.
    pub name: String,
    pub publisher: String,
    pub icon: String,
    pub command: String,
    pub enabled: bool,
}

/// Tác vụ của chính Windows (Defender, Update...) nằm dưới `\Microsoft\`: không liệt kê, không đụng.
pub fn is_windows_task(full_name: &str) -> bool {
    full_name
        .get(..11)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"\Microsoft\"))
}

/// Tách `\Hãng\Tên` thành thư mục `\Hãng` và tên `Tên`; `None` nếu sai dạng.
pub fn split_task(full: &str) -> Option<(String, String)> {
    if !full.starts_with('\\') || full.ends_with('\\') || full.contains(r"\\") {
        return None;
    }
    let i = full.rfind('\\')?;
    let folder = if i == 0 { "\\" } else { &full[..i] };
    let name = &full[i + 1..];
    (!name.is_empty()).then(|| (folder.to_string(), name.to_string()))
}

/// Đoạn PowerShell CHỈ ĐỌC. Mục bị tắt = byte đầu của giá trị StartupApproved là số lẻ
/// (cách Task Manager lưu). Giống bản C#.
pub fn scan_script() -> String {
    let l = |loc: StartupLocation| {
        format!(
            "  @{{ loc = '{}'; run = '{}'; ap = '{}' }}",
            loc.code(),
            loc.run_key().unwrap(),
            loc.approved_key().unwrap()
        )
    };
    let f = |loc: StartupLocation| {
        format!(
            "  @{{ loc = '{}'; dir = [Environment]::GetFolderPath('{}'); ap = '{}' }}",
            loc.code(),
            loc.folder_name().unwrap(),
            loc.approved_key().unwrap()
        )
    };
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$out = @()
foreach ($def in @(
{},
{},
{})) {{
  $rk = Get-Item -Path $def.run
  if (-not $rk) {{ continue }}
  $ak = Get-Item -Path $def.ap
  foreach ($n in $rk.GetValueNames()) {{
    if ($n -eq '') {{ continue }}
    $enabled = $true
    if ($ak) {{ $b = $ak.GetValue($n); if ($b -is [byte[]] -and $b.Length -gt 0 -and ($b[0] -band 1) -eq 1) {{ $enabled = $false }} }}
    $out += [ordered]@{{ loc = $def.loc; name = [string]$n; cmd = [string]$rk.GetValue($n); enabled = $enabled }}
  }}
}}
$sh = $null; try {{ $sh = New-Object -ComObject WScript.Shell }} catch {{ }}
foreach ($def in @(
{},
{})) {{
  if (-not $def.dir -or -not (Test-Path -LiteralPath $def.dir)) {{ continue }}
  $ak = Get-Item -Path $def.ap
  foreach ($f in Get-ChildItem -LiteralPath $def.dir -File) {{
    if ($f.Name -ieq 'desktop.ini') {{ continue }}
    $enabled = $true
    if ($ak) {{ $b = $ak.GetValue($f.Name); if ($b -is [byte[]] -and $b.Length -gt 0 -and ($b[0] -band 1) -eq 1) {{ $enabled = $false }} }}
    $cmd = $f.FullName
    if ($sh -and $f.Extension -ieq '.lnk') {{ try {{ $lnk = $sh.CreateShortcut($f.FullName); if ($lnk.TargetPath) {{ $cmd = ([string]$lnk.TargetPath + ' ' + [string]$lnk.Arguments).Trim() }} }} catch {{ }} }}
    $out += [ordered]@{{ loc = $def.loc; name = [string]$f.Name; cmd = [string]$cmd; enabled = $enabled }}
  }}
}}
foreach ($t in @(Get-ScheduledTask)) {{
  if ($t.TaskPath -like '\Microsoft\*') {{ continue }}
  $start = @($t.Triggers | Where-Object {{ $_.CimClass.CimClassName -in @('MSFT_TaskLogonTrigger', 'MSFT_TaskBootTrigger') }})
  if ($start.Count -eq 0) {{ continue }}
  $cmd = (@($t.Actions | ForEach-Object {{ ([string]$_.Execute + ' ' + [string]$_.Arguments).Trim() }}) -join ' ; ')
  $out += [ordered]@{{ loc = 'Task'; name = [string]($t.TaskPath + $t.TaskName); cmd = $cmd; enabled = ([string]$t.State -ne 'Disabled') }}
}}
# Packaged startup tasks: read only states exposed for the current user.
try {{
  $packages = 'HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData'
  foreach ($pkg in @(Get-AppxPackage -PackageTypeFilter Main)) {{
    $dir = Join-Path $packages $pkg.PackageFamilyName
    if (!(Test-Path -LiteralPath $dir)) {{ continue }}
    try {{
      $manifest = Get-AppxPackageManifest -Package $pkg.PackageFullName -ErrorAction Stop
      foreach ($node in $manifest.SelectNodes("//*[local-name()='StartupTask' and @TaskId]")) {{
        $id = $node.GetAttribute('TaskId')
        $value = Get-ItemProperty -LiteralPath (Join-Path $dir $id) -Name State -ErrorAction SilentlyContinue
        if (!$value -or $value.State -notin @(0,1,2,3,4)) {{ continue }}
        $name = $node.GetAttribute('DisplayName')
        if (!$name -or $name -like 'ms-resource:*') {{ $name = $pkg.Name }}
        $company = [string]$manifest.Package.Properties.PublisherDisplayName
        if ($company -like 'ms-resource:*') {{ $company = '' }}
        $out += [ordered]@{{loc='Package';name=$name;cmd=($pkg.PackageFamilyName+'!'+$id);enabled=($value.State -in @(2,4));publisher=$company}}
      }}
    }} catch {{}}
  }}
}} catch {{}}
Add-Type -AssemblyName System.Drawing
$cache = @{{}}
foreach ($row in $out) {{
  if ($row.loc -eq 'Package') {{ continue }}
  try {{
    $line = [Environment]::ExpandEnvironmentVariables($row.cmd.Trim())
    if ($line -notmatch '^"?([a-z]:\\[^"]+?\.exe)(?:"|\s|$)') {{ continue }}
    $path = $Matches[1]
    if (!$cache.ContainsKey($path)) {{
      $drive = [IO.DriveInfo]::new($path.Substring(0,1))
      if ($drive.DriveType -ne 'Fixed' -or ![IO.File]::Exists($path)) {{ continue }}
      $cache[$path] = @{{publisher=[string][Diagnostics.FileVersionInfo]::GetVersionInfo($path).CompanyName;icon=''}}
      $ico=$null; $bmp=$null; $stream=$null
      try {{
        $ico=[Drawing.Icon]::ExtractAssociatedIcon($path)
        if ($ico) {{
          $bmp=$ico.ToBitmap()
          $stream=[IO.MemoryStream]::new()
          $bmp.Save($stream,[Drawing.Imaging.ImageFormat]::Png)
          if ($stream.Length -le 16384) {{ $cache[$path].icon=[Convert]::ToBase64String($stream.ToArray()) }}
        }}
      }} finally {{
        if ($stream) {{ $stream.Dispose() }}
        if ($bmp) {{ $bmp.Dispose() }}
        if ($ico) {{ $ico.Dispose() }}
      }}
    }}
    $row['publisher']=$cache[$path].publisher
    $row['icon']=$cache[$path].icon
  }} catch {{}}
}}
ConvertTo-Json -InputObject @($out) -Compress -Depth 3
"#,
        l(StartupLocation::HkcuRun),
        l(StartupLocation::HklmRun),
        l(StartupLocation::HklmRun32),
        f(StartupLocation::UserFolder),
        f(StartupLocation::CommonFolder),
    )
}

fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

#[derive(Deserialize)]
struct RawItem {
    #[serde(default)]
    loc: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    cmd: Option<String>,
    #[serde(default)]
    publisher: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
}

/// Đọc JSON do [`scan_script`] in ra. Bỏ mục lạ, tác vụ của Windows và tên tác vụ sai dạng.
pub fn parse(json: &str) -> Result<Vec<StartupItem>, Error> {
    let text = json.trim();
    let text = if text.is_empty() { "[]" } else { text };
    let raw: Vec<serde_json::Value> = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Array(a)) => a,
        Ok(serde_json::Value::Object(o)) => vec![serde_json::Value::Object(o)],
        Ok(_) => Vec::new(),
        Err(_) => {
            return Err(Error::other(
                "Không đọc được danh sách khởi động (kết quả lạ).",
            ));
        }
    };
    let mut out = Vec::new();
    for v in raw {
        let Ok(r) = serde_json::from_value::<RawItem>(v) else {
            continue;
        };
        let Ok(location) =
            serde_json::from_value::<StartupLocation>(serde_json::Value::String(r.loc))
        else {
            continue;
        };
        let name = clean(r.name.as_deref().unwrap_or(""));
        if name.is_empty() {
            continue;
        }
        if location == StartupLocation::Task
            && (is_windows_task(&name) || split_task(&name).is_none())
        {
            continue;
        }
        out.push(StartupItem {
            location,
            name,
            publisher: clean(r.publisher.as_deref().unwrap_or("")),
            icon: r.icon.filter(|v| v.starts_with("iVBORw0KGgo") && v.len() <= 22000).unwrap_or_default(),
            command: clean(r.cmd.as_deref().unwrap_or("")),
            enabled: r.enabled != Some(false),
        });
    }
    Ok(out)
}

/// Đọc danh sách (CHỈ ĐỌC).
pub fn scan(run: &dyn ScriptRunner, cancel: &CancelToken) -> Result<Vec<StartupItem>, Error> {
    let r = run.run(&scan_script(), cancel)?;
    if r.exit_code != 0 {
        let e = r.error.trim();
        return Err(Error::other(if e.is_empty() {
            "Không đọc được danh sách khởi động.".to_string()
        } else {
            e.to_string()
        }));
    }
    parse(&r.output)
}

/// Tắt / bật một mục khởi động cùng Windows. Không xóa mục, không đụng chương trình; bật lại được.
pub struct StartupToggleFix {
    item: StartupItem,
    enable: bool,
    title: String,
    run: Arc<dyn ScriptRunner>,
}

impl StartupToggleFix {
    pub fn for_this_pc(item: StartupItem, enable: bool) -> Result<Self, String> {
        Self::new(item, enable, Arc::new(PowerShellRunner::default()))
    }

    pub fn new(
        item: StartupItem,
        enable: bool,
        run: Arc<dyn ScriptRunner>,
    ) -> Result<Self, String> {
        if item.location == StartupLocation::Package {
            return Err("Hãy thay đổi ứng dụng này trong Cài đặt Windows → Ứng dụng → Khởi động.".into());
        }
        let n = &item.name;
        if n.trim().is_empty() || n.chars().count() > 200 || n.chars().any(char::is_control) {
            return Err("Tên mục khởi động không hợp lệ.".into());
        }
        if item.location.is_folder() && (n.contains(['\\', '/', ':']) || n == "." || n == "..") {
            return Err("Tên file trong thư mục Startup không hợp lệ.".into());
        }
        if item.location == StartupLocation::Task && (split_task(n).is_none() || is_windows_task(n))
        {
            return Err("Không đụng tới tác vụ hẹn giờ của Windows.".into());
        }
        let title = if enable {
            format!("Bật khởi động cùng Windows: {n}")
        } else {
            format!("Tắt khởi động cùng Windows: {n}")
        };
        Ok(Self {
            item,
            enable,
            title,
            run,
        })
    }

    fn b64(s: &str) -> String {
        base64(s.as_bytes())
    }

    /// Đoạn lệnh đổi cờ. Tên mục đưa vào dạng Base64 nên không thể chèn lệnh.
    pub fn build_script(&self) -> String {
        if self.item.location == StartupLocation::Task {
            return self.task_script(false);
        }
        let loc = self.item.location;
        let exists = match loc.folder_name() {
            Some(folder) => format!(
                "$dir = [Environment]::GetFolderPath('{folder}')\nif (-not (Test-Path -LiteralPath (Join-Path $dir $name) -PathType Leaf)) {{ throw 'File này không còn trong thư mục Startup.' }}"
            ),
            None => format!(
                "$rk = Get-Item -Path '{}'\nif ($null -eq $rk.GetValue($name)) {{ throw 'Mục này không còn trong danh sách khởi động.' }}",
                loc.run_key().unwrap_or_default()
            ),
        };
        format!(
            "$ErrorActionPreference = 'Stop'\n$name = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n{exists}\n$k = '{}'\nif (-not (Test-Path -Path $k)) {{ New-Item -Path $k -Force | Out-Null }}\n$flag = {}\n$bytes = [byte[]]($flag,0,0,0,0,0,0,0,0,0,0,0)\nSet-ItemProperty -Path $k -Name $name -Value $bytes -Type Binary\n",
            Self::b64(&self.item.name),
            loc.approved_key().unwrap_or_default(),
            if self.enable { 2 } else { 3 }
        )
    }

    pub fn verify_script(&self) -> String {
        if self.item.location == StartupLocation::Task {
            return self.task_script(true);
        }
        format!(
            "$ErrorActionPreference = 'Stop'\n$name = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$ak = Get-Item -Path '{}'\n$b = $ak.GetValue($name)\nif ($b -is [byte[]] -and $b.Length -gt 0 -and ($b[0] -band 1) -eq 1) {{ 'OFF' }} else {{ 'ON' }}\n",
            Self::b64(&self.item.name),
            self.item.location.approved_key().unwrap_or_default()
        )
    }

    /// Tác vụ hẹn giờ: mở đúng thư mục + tên qua COM Schedule.Service (không dùng ký tự đại diện),
    /// chỉ đổi Enabled.
    fn task_script(&self, verify: bool) -> String {
        let (folder, name) = split_task(&self.item.name).unwrap_or_default();
        let action = if verify {
            "if ($t.Enabled) { 'ON' } else { 'OFF' }".to_string()
        } else {
            format!(
                "$t.Enabled = ${}",
                if self.enable { "true" } else { "false" }
            )
        };
        format!(
            "$ErrorActionPreference = 'Stop'\n$folder = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$name = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\nif ($folder -like '\\Microsoft*') {{ throw 'Không đụng tới tác vụ của Windows.' }}\n$svc = New-Object -ComObject Schedule.Service\n$svc.Connect()\n$t = $svc.GetFolder($folder).GetTask($name)\n{action}\n",
            Self::b64(&folder),
            Self::b64(&name)
        )
    }
}

impl Fix for StartupToggleFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let n = &self.item.name;
        let is_task = self.item.location == StartupLocation::Task;
        let mut list = vec![
            if self.enable {
                format!("Cho \"{n}\" tự chạy lại khi bật máy")
            } else {
                format!("Ngăn \"{n}\" tự chạy khi bật máy")
            },
            if is_task {
                "Chỉ đổi tác vụ hẹn giờ sang Tắt/Bật (như trong Task Scheduler), không xóa tác vụ"
                    .into()
            } else {
                "Không xóa chương trình, không xóa mục; chỉ đổi cờ bật/tắt như Task Manager làm"
                    .into()
            },
            "Hoàn tác bằng nút ngược lại".into(),
        ];
        if is_task && !self.enable && n.to_lowercase().contains("update") {
            list.push(
                "Lưu ý: đây có vẻ là tác vụ tự cập nhật; tắt đi thì app đó không tự cập nhật nữa"
                    .into(),
            );
        }
        list
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress(&self.title);
        let r = self.run.run(&self.build_script(), cancel)?;
        Ok(if r.exit_code == 0 {
            FixResult::succeeded(if self.enable {
                "Đã bật lại. Có hiệu lực từ lần bật máy sau."
            } else {
                "Đã tắt. Có hiệu lực từ lần bật máy sau."
            })
        } else {
            let e = r.error.trim();
            FixResult::failed(if e.is_empty() {
                "Không đổi được."
            } else {
                e
            })
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let r = self.run.run(&self.verify_script(), cancel)?;
        if r.exit_code != 0 {
            return Err(Error::other("Không đọc lại được trạng thái."));
        }
        Ok(r.output.trim() == if self.enable { "ON" } else { "OFF" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::PowerShellOutput;
    use std::sync::Mutex;

    fn item(loc: StartupLocation, name: &str) -> StartupItem {
        StartupItem {
            location: loc,
            name: name.into(),
            icon: String::new(),
            publisher: String::new(),
            command: String::new(),
            enabled: true,
        }
    }

    // Tương đương StartupMoreTests.Parse_FoldersAndTasks_SkipsWindowsTasks (C#).
    #[test]
    fn parse_folders_and_tasks_skips_windows_tasks() {
        let items = parse(r#"[{"loc":"UserFolder","name":"OneNote.lnk","cmd":"C:\\o.exe /tray","enabled":false},{"loc":"Task","name":"\\GoogleUpdateTaskMachineUA","cmd":"g.exe","enabled":true},{"loc":"Task","name":"\\Microsoft\\Windows\\Defender\\Scan","cmd":"x","enabled":true},{"loc":"Task","name":"khong-gach","cmd":"x","enabled":true},{"loc":"La","name":"x"},{"loc":"HkcuRun","name":" Zalo\u0007 ","cmd":"z.exe"}]"#).unwrap();
        assert_eq!(items.len(), 3);
        assert!(items[0].location.is_folder());
        assert!(!items[0].enabled);
        assert_eq!(items[1].location, StartupLocation::Task);
        assert_eq!(items[1].name, r"\GoogleUpdateTaskMachineUA");
        assert_eq!(items[2].name, "Zalo");
        assert!(items[2].enabled, "thiếu enabled = đang bật");
        let s = scan_script();
        assert!(s.contains("Get-ScheduledTask"));
        assert!(s.contains(r"\Microsoft\*"));
        assert!(!s.contains("Disable-") && !s.contains("Set-"));
        assert!(s.contains("GetFolderPath('CommonStartup')"));
        assert!(parse("").unwrap().is_empty());
        assert_eq!(
            parse(r#"{"loc":"HklmRun","name":"A","cmd":"a"}"#)
                .unwrap()
                .len(),
            1
        );
        assert!(parse("không phải json").is_err());
    }

    #[test]
    fn split_task_valid_and_invalid() {
        let ok = |f: &str, a: &str, b: &str| {
            assert_eq!(split_task(f), Some((a.to_string(), b.to_string())), "{f}")
        };
        ok(r"\Google\Update", r"\Google", "Update");
        ok(r"\Adobe Acrobat Update", r"\", "Adobe Acrobat Update");
        ok(r"\A\B\C", r"\A\B", "C");
        for bad in ["", "NoSlash", r"\Folder\", r"\A\\B"] {
            assert_eq!(split_task(bad), None, "{bad}");
        }
        assert!(is_windows_task(r"\microsoft\Windows\X"));
        assert!(!is_windows_task(r"\MicrosoftEdgeUpdateTaskMachineUA"));
    }

    fn recorder(out: &'static str) -> (Arc<Mutex<Vec<String>>>, Arc<dyn ScriptRunner>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = Arc::clone(&seen);
        let run = move |s: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            s2.lock().unwrap().push(s.to_string());
            Ok(PowerShellOutput {
                exit_code: 0,
                output: out.into(),
                error: String::new(),
                timed_out: false,
            })
        };
        (seen, Arc::new(run))
    }

    // Tương đương Toggle_Task_UsesComByExactName_NeverWindowsTasks (C#).
    #[test]
    fn toggle_task_uses_com_by_exact_name_never_windows_tasks() {
        let (seen, run) = recorder("OFF");
        let it = item(StartupLocation::Task, r"\Hãng'x\Cập nhật$(calc)");
        let fix = StartupToggleFix::new(it.clone(), false, Arc::clone(&run)).unwrap();
        let r = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert!(r.is_success());
        let script = seen.lock().unwrap()[0].clone();
        assert!(script.contains("Schedule.Service"));
        assert!(script.contains("$t.Enabled = $false"));
        assert!(!script.contains("calc") && !script.contains("Hãng'x"));
        assert!(!script.contains("Remove-") && !script.contains("Unregister"));
        assert!(fix.verify(&CancelToken::new()).unwrap());
        assert!(
            StartupToggleFix::new(it, true, Arc::clone(&run))
                .unwrap()
                .build_script()
                .contains("$t.Enabled = $true")
        );
        assert!(fix.is_undoable());
        assert!(
            StartupToggleFix::new(
                item(StartupLocation::Task, r"\Microsoft\Windows\Defender\Scan"),
                false,
                Arc::clone(&run)
            )
            .is_err()
        );
        assert!(
            StartupToggleFix::new(
                item(StartupLocation::Task, "khong-gach"),
                false,
                Arc::clone(&run)
            )
            .is_err()
        );
        let upd = StartupToggleFix::new(
            item(StartupLocation::Task, r"\GoogleUpdateTaskMachineUA"),
            false,
            run,
        )
        .unwrap();
        assert!(upd.actions().iter().any(|a| a.contains("tự cập nhật")));
    }

    // Tương đương Toggle_Folder_UsesStartupFolderFlag (C#).
    #[test]
    fn toggle_folder_uses_startup_folder_flag() {
        let (_, run) = recorder("ON");
        let fix = StartupToggleFix::new(
            item(StartupLocation::UserFolder, "Zalo.lnk"),
            false,
            Arc::clone(&run),
        )
        .unwrap();
        let s = fix.build_script();
        assert!(s.contains(r"StartupApproved\StartupFolder"));
        assert!(s.contains("GetFolderPath('Startup')"));
        assert!(s.contains("$flag = 3"));
        assert!(!s.contains("Zalo"), "tên đi qua Base64");
        assert!(
            StartupToggleFix::new(
                item(StartupLocation::CommonFolder, "a.lnk"),
                true,
                Arc::clone(&run)
            )
            .unwrap()
            .build_script()
            .contains("CommonStartup")
        );
        for bad in [r"..\x.lnk", "..", "a/b.lnk", "C:x.lnk"] {
            assert!(
                StartupToggleFix::new(
                    item(StartupLocation::UserFolder, bad),
                    false,
                    Arc::clone(&run)
                )
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn toggle_run_key_checks_entry_and_sets_flag() {
        let (_, run) = recorder("ON");
        let fix =
            StartupToggleFix::new(item(StartupLocation::HklmRun32, "Steam"), true, run).unwrap();
        let s = fix.build_script();
        assert!(s.contains(r"WOW6432Node\Microsoft\Windows\CurrentVersion\Run'"));
        assert!(s.contains(r"StartupApproved\Run32'"));
        assert!(s.contains("$flag = 2"));
        assert!(fix.verify(&CancelToken::new()).unwrap());
        assert!(!fix.requires_restore_point());
    }

    /// Đọc thật trên Windows (CI): chạy được, không lỗi, không có tác vụ \Microsoft\.
    #[cfg(windows)]
    #[test]
    fn real_scan_runs() {
        let items = scan(&PowerShellRunner::default(), &CancelToken::new()).unwrap();
        assert!(items.iter().all(|i| !is_windows_task(&i.name)));
    }
}

#[cfg(test)]
#[test]
fn packaged_startup_is_read_only() {
    let json = r#"[{"loc":"Package","name":"Demo","publisher":"Acme","enabled":false}]"#;
    let item = parse(json).unwrap().pop().unwrap();
    assert_eq!(item.publisher, "Acme");
    assert!(!item.enabled);
    assert!(StartupToggleFix::for_this_pc(item, true).is_err());
}
