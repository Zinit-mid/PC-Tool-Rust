$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$apps = New-Object Collections.ArrayList
$notes = New-Object Collections.ArrayList
$skipped = 0
$windows = ([string]$env:windir).TrimEnd('\')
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
        if (!$a.DisplayName) { continue }
        $loc = [Environment]::ExpandEnvironmentVariables(([string]$a.InstallLocation).Trim().Trim('"'))
        # Installed application evidence, not a system component or an update/subpackage.
        if ($a.SystemComponent -eq 1 -or $a.NoRemove -eq 1 -or $a.ParentKeyName -or
            $a.ReleaseType -match 'Update|Hotfix|Service Pack|Security Patch' -or
            (!$a.UninstallString -and !$a.QuietUninstallString) -or
            ($windows -and ($loc -ieq $windows -or $loc.StartsWith($windows + '\', [StringComparison]::OrdinalIgnoreCase)))) {
          $skipped++
          continue
        }
        [void]$apps.Add(@{name=[string]$a.DisplayName; version=[string]$a.DisplayVersion; path=$loc; kind='registry'})
      } catch { [void]$notes.Add('registry') }
    }
  } catch { [void]$notes.Add('registry') }
}
# Provisioned apps are part of the Windows image/new-user setup. If this lookup
# fails, do not guess which Store packages were installed by the user.
$provisioned = @{}
$provisionedOk = $false
try {
  Get-AppxProvisionedPackage -Online -ErrorAction Stop | ForEach-Object {
    if ($_.DisplayName) { $provisioned[[string]$_.DisplayName] = $true }
  }
  $provisionedOk = $true
} catch { [void]$notes.Add('provisioned') }
if ($provisionedOk) {
  try {
    foreach ($p in (Get-AppxPackage -PackageTypeFilter Main -ErrorAction Stop)) {
      if ($p.IsFramework -or $p.IsResourcePackage -or $p.NonRemovable -or
          [string]$p.SignatureKind -eq 'System' -or $provisioned.ContainsKey([string]$p.Name)) {
        $skipped++
        continue
      }
      [void]$apps.Add(@{name=[string]$p.Name; version=[string]$p.Version; path=[string]$p.InstallLocation; kind='store'})
    }
  } catch { [void]$notes.Add('store') }
}
ConvertTo-Json -InputObject @{apps=@($apps); notes=@($notes | Select-Object -Unique); skipped=$skipped} -Depth 5 -Compress
