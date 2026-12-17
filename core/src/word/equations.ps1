# Only standalone linear equations. Never interpret document content as commands.
$count = $d.Paragraphs.Count
for ($i=$count; $i -ge 1; $i--) {
  $range = $d.Paragraphs.Item($i).Range
  if ($range.End - $range.Start -gt 220 -or $range.OMaths.Count -or $range.Fields.Count -or $range.InlineShapes.Count) { continue }
  $line = [string]$range.Text
  if ($line -cmatch '^[ \t]*([a-zA-Z0-9()+*/^_. \-]+=[a-zA-Z0-9()+*/^_. \-]+)\r$') {
    $expr = $Matches[1].Trim()
    if ($expr -match '[A-Za-z]{2}|^\s*=|=\s*$' -or $expr -notmatch '[a-zA-Z]' -or $expr -notmatch '[0-9+*/^_-]') { continue }
    $start = $range.Start + $line.IndexOf($expr)
    $eq = $d.OMaths.Add($d.Range($start,($start+$expr.Length)))
    $eq.OMaths.Item(1).BuildUp()
  }
}
Write-Output ("PCTOOL_EQUATIONS=" + $d.OMaths.Count)
