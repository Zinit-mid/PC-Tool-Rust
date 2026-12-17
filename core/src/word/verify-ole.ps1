  $d.Close([ref]0)
  $d = $null
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $zip = [IO.Compression.ZipFile]::OpenRead($out)
  try {
    $reader = New-Object IO.StreamReader($zip.GetEntry('word/document.xml').Open())
    try { [xml]$xml = $reader.ReadToEnd() } finally { $reader.Dispose() }
    $ole = $xml.SelectNodes("//*[local-name()='OLEObject' and @ProgID='Equation.DSMT4' and @Type='Embed']")
    $bins = @($zip.Entries | Where-Object { $_.FullName -like 'word/embeddings/*.bin' -and $_.Length -gt 512 })
    if ($ole.Count -ne $targets.Count -or $bins.Count -ne $targets.Count) { throw 'MathType OLE verification failed' }
  } finally { $zip.Dispose() }
