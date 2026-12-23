$ErrorActionPreference = 'Stop'
$apps = New-Object Collections.ArrayList
$notes = New-Object Collections.ArrayList
$keys = @(
  'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
  'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall',
  'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
  'HKCU:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall'
)
foreach ($key in $keys) {
  if (!(Test-Path -LiteralPath $key)) { continue }
  try {
    foreach ($item in (Get-ChildItem -LiteralPath $key)) {
      try {
        $a = Get-ItemProperty -LiteralPath $item.PSPath
        if (!$a.DisplayName -or $a.SystemComponent -eq 1) { continue }
        $loc = ([string]$a.InstallLocation).Trim().Trim('"')
        if ($loc -match '^[a-bd-z]:\\') { continue }
        [void]$apps.Add(@{name=[string]$a.DisplayName; version=[string]$a.DisplayVersion; path=$loc; kind='registry'})
      } catch { [void]$notes.Add('registry') }
    }
  } catch { [void]$notes.Add('registry') }
}
try {
  Get-AppxPackage -PackageTypeFilter Main | ForEach-Object {
    if (!$_.IsFramework -and !$_.NonRemovable -and $_.InstallLocation -like 'C:\*') {
      [void]$apps.Add(@{name=[string]$_.Name; version=[string]$_.Version; path=[string]$_.InstallLocation; kind='store'})
    }
  }
} catch { [void]$notes.Add('store') }
ConvertTo-Json -InputObject @{apps=@($apps); notes=@($notes | Select-Object -Unique)} -Depth 5 -Compress
