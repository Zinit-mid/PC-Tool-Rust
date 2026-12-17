# Windows.Data.Pdf renders locally. Embed each PNG before disposing the page.
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$fileType = [Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime]
$pdfType = [Windows.Data.Pdf.PdfDocument,Windows.Data.Pdf,ContentType=WindowsRuntime]
$async = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
  $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and $_.GetGenericArguments().Count -eq 1
} | Select-Object -First 1
function WaitResult($op, $type) {
  $task = $async.MakeGenericMethod($type).Invoke($null,@($op))
  return $task.GetAwaiter().GetResult()
}
$file = WaitResult ($fileType::GetFileFromPathAsync($in)) $fileType
$pdf = WaitResult ($pdfType::LoadFromFileAsync($file)) $pdfType
$d = $w.Documents.Add($m,$false,0,$false)
for ($i=0; $i -lt $pdf.PageCount; $i++) {
  $page = $pdf.GetPage($i)
  $stream = [Windows.Storage.Streams.InMemoryRandomAccessStream,Windows.Storage.Streams,ContentType=WindowsRuntime]::new()
  try {
    $size = $page.Size
    $opt = [Windows.Data.Pdf.PdfPageRenderOptions,Windows.Data.Pdf,ContentType=WindowsRuntime]::new()
    $scale = [Math]::Min(2.25,3500.0/[Math]::Max($size.Width,$size.Height))
    $opt.DestinationWidth = [uint32]($size.Width*$scale)
    $opt.DestinationHeight = [uint32]($size.Height*$scale)
    $action = $page.RenderToStreamAsync($stream,$opt)
    [void][System.WindowsRuntimeSystemExtensions]::AsTask($action).GetAwaiter().GetResult()
    $stream.Seek(0)
    $png = Join-Path ([IO.Path]::GetDirectoryName($info)) ("page-$i.png")
    $target = [IO.File]::Open($png,[IO.FileMode]::CreateNew)
    try { [IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($stream).CopyTo($target) }
    finally { $target.Dispose() }
    if ($i -gt 0) {
      $end = $d.Content.End - 1
      $d.Range($end,$end).InsertBreak(2)
    }
    $setup = $d.Sections.Last.PageSetup
    $setup.TopMargin = 0
    $setup.BottomMargin = 0
    $setup.LeftMargin = 0
    $setup.RightMargin = 0
    $factor = [Math]::Min(0.75,1580.0/[Math]::Max($size.Width,$size.Height))
    $setup.PageWidth = $size.Width*$factor
    $setup.PageHeight = $size.Height*$factor
    $end = $d.Content.End - 1
    $anchor = $d.Range($end,$end)
    $shape = $d.Shapes.AddPicture($png,$false,$true,0,0,$setup.PageWidth,$setup.PageHeight,$anchor)
    $shape.WrapFormat.Type = 5
    $shape.RelativeHorizontalPosition = 1
    $shape.RelativeVerticalPosition = 1
    $shape.Left = 0
    $shape.Top = 0
  } finally { $stream.Dispose(); $page.Dispose() }
}
$d.Repaginate()
if ($d.Shapes.Count -ne $pdf.PageCount -or $d.ComputeStatistics(2) -ne $pdf.PageCount) {
  throw 'Word produced a different page count. Check the PDF page sizes.'
}
