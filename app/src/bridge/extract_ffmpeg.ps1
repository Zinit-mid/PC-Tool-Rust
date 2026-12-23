$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead((Join-Path $PWD 'package.zip'))
try {
  foreach ($name in 'ffmpeg','ffprobe') {
    $entry = $zip.GetEntry("ffmpeg-9.1-essentials_build/bin/$name.exe")
    if (!$entry -or $entry.Length -lt 1000000 -or $entry.Length -gt 400000000) { throw "Invalid ZIP entry: $name.exe" }
    [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $PWD "bin\$name.exe"), $false)
  }
} finally { $zip.Dispose() }
