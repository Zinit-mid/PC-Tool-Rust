# Only fixed paths from Windows special folders. No document-supplied code or DLL paths.
$bits = [IntPtr]::Size * 8
$root = $null
foreach ($base in @([Environment]::GetFolderPath('ProgramFilesX86'),[Environment]::GetFolderPath('ProgramFiles'))) {
  if (!$base) { continue }
  $candidate = Join-Path $base 'MathType'
  $dll = Join-Path $candidate "MathPage\$bits\MathPage.wll"
  $blank = Join-Path $candidate 'Office Support\BlankEqn.doc'
  if ([IO.File]::Exists($dll) -and [IO.File]::Exists($blank)) { $root = $candidate; break }
}
if (!$root) { throw "Can MathType 7 voi MathPage $bits-bit va BlankEqn.doc trong Program Files." }
$targets = New-Object Collections.ArrayList
foreach ($p in $d.Paragraphs) {
  $line = ([string]$p.Range.Text).TrimEnd([char]13)
  $formula = $line.Trim()
  if ($formula.StartsWith('$$') -and $formula.EndsWith('$$') -and $formula.Length -gt 4) {
    $formula = $formula.Substring(2,$formula.Length-4).Trim()
    if ($formula -notmatch '^[A-Za-z0-9+*/=^_().,{} \[\]\\-]{1,400}$' -or
        $formula -cmatch '\\(?!(frac|sqrt|pi|alpha|beta|gamma|theta|sin|cos|tan|log|ln|sum|int|infty|times|cdot|pm|leq|geq|neq|delta|Delta)(?![a-zA-Z]))') {
      throw 'Cong thuc TeX khong duoc ho tro. Kiem tra cac dong $$...$$.'
    }
  } elseif ($formula -notmatch '^[a-z0-9+*/^(). _-]+=[a-z0-9+*/^(). _-]+$' -or
            $formula.Length -gt 200 -or $formula -match '[a-z]{2}' -or $formula -notmatch '[a-z]' -or
            $formula -notmatch '[0-9+*/^_-]' -or $formula -match '[\^_]\d{2}') { continue }
  [void]$targets.Add(@{ pos=[int]$p.Range.Start; len=$line.Length; tex=$formula })
}
if (!$targets.Count) { throw 'Khong tim thay cong thuc. Dat rieng mot dong nhu x^2 + 1 = 5 hoac $$\frac{1}{2}$$.' }
$src = @'
using System;
using System.Runtime.InteropServices;
public static class PcMath {
 [DllImport(@"@LIB@",ExactSpelling=true)] public static extern int MTInitAPI(short mode, short timeout);
 [DllImport(@"@LIB@",ExactSpelling=true)] public static extern int MTTermAPI();
 [DllImport(@"@LIB@",ExactSpelling=true)] public static extern int MTSetEqnFromLangStr(IntPtr obj,int lang,[MarshalAs(UnmanagedType.LPWStr)] string tex,int len);
 [DllImport(@"@LIB@",ExactSpelling=true)] public static extern int MTCloseOleObject(int save,IntPtr obj);
}
'@
Add-Type -TypeDefinition ($src.Replace('@LIB@',$dll))
if ([PcMath]::MTInitAPI(0,30) -ne 0) { throw 'Khong khoi dong duoc MathType 7.' }
try {
  for ($i=$targets.Count-1; $i -ge 0; $i--) {
    $item = $targets[$i]
    $r = $d.Range($item.pos,($item.pos+$item.len))
    $r.InsertFile($blank,'MTBlankEqn',$false,$false,$false)
    $shape = $d.Range($item.pos,($item.pos+1)).InlineShapes.Item(1)
    if ($shape.Type -ne 1 -or $shape.OLEFormat.ProgID -ne 'Equation.DSMT4') { throw 'MathType OLE template mismatch' }
    $shape.OLEFormat.DoVerb(0)
    $ptr = [Runtime.InteropServices.Marshal]::GetIDispatchForObject($shape.OLEFormat.Object)
    try {
      $rc = [PcMath]::MTSetEqnFromLangStr($ptr,1,$item.tex,$item.tex.Length)
      $close = [PcMath]::MTCloseOleObject(1,$ptr)
      if ($rc -ne 0 -or $close -ne 0) { throw "MathType error $rc / $close" }
    } finally { [Runtime.InteropServices.Marshal]::Release($ptr) | Out-Null }
  }
} finally { [void][PcMath]::MTTermAPI() }
if ($d.InlineShapes.Count -ne $targets.Count) { throw 'MathType object count mismatch' }
