  $d = $w.Documents.Open($in, $false, $true, $false, $pw, $pw, $false, $pw, $pw, $m, $m, $false, $false, $m, $true)
  $d.Repaginate()
  $plan = [IO.File]::ReadAllLines($info)
  $count = [int]$d.ComputeStatistics(2)
  if ($count -ne [int]$plan[0]) { throw 'PCTOOL_PAGE_MISMATCH' }
  for ($i = 1; $i -lt $plan.Length; $i++) {
    $target = $w.Documents.Add($m, $false, 0, $false)
    try {
      $first = $true
      foreach ($item in $plan[$i].Split(',')) {
        $n = [int]$item
        $start = $d.GoTo(1, 1, $n).Start
        $end = $d.Content.End
        if ($n -lt $count) { $end = $d.GoTo(1, 1, ($n + 1)).Start }
        if ($end -lt $start) { throw 'PCTOOL_PAGE_MISMATCH' }
        if ($end -gt $start -and $d.Range(($end - 1), $end).Text -eq [string][char]12) { $end-- }
        $part = $d.Range($start, $end)
        if ($first) {
          $setup = $part.Sections.Item(1).PageSetup
          foreach ($key in 'Orientation','PageWidth','PageHeight','LeftMargin','RightMargin','TopMargin','BottomMargin') {
            $target.PageSetup.$key = $setup.$key
          }
          $first = $false
        } else {
          $pos = $target.Content.End - 1
          $target.Range($pos, $pos).InsertBreak(7)
        }
        $pos = $target.Content.End - 1
        $slot = $target.Range($pos, ($pos + 1))
        if ($part.End -gt $part.Start) { $slot.FormattedText = $part.FormattedText }
      }
      $file = [IO.Path]::Combine($out, "$i.docx")
      $target.SaveAs([ref]$file, [ref]$fmt)
    } finally {
      $target.Close([ref]0)
    }
  }
