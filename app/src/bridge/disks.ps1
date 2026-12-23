$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$WarningPreference = 'SilentlyContinue'
Import-Module Storage -ErrorAction Stop
$parts = @(Get-Partition)
$drives = @(Get-Volume | Where-Object DriveLetter | ForEach-Object { [string]$_.DriveLetter })
$drives += @(Get-PSDrive -PSProvider FileSystem | ForEach-Object { $_.Name })
$drives += @($parts | Where-Object DriveLetter | ForEach-Object { [string]$_.DriveLetter })
$encrypted = @()
try { $encrypted = @(Get-BitLockerVolume -ErrorAction Stop) } catch {}
$cimEncrypted = @()
try { $cimEncrypted = @(Get-CimInstance -Namespace root/CIMV2/Security/MicrosoftVolumeEncryption -ClassName Win32_EncryptableVolume -ErrorAction Stop) } catch {}
$pageFiles = @()
$pageFilesKnown = $false
try { $pageFiles = @(Get-CimInstance Win32_PageFileUsage -ErrorAction Stop | ForEach-Object { $_.Name }); $pageFilesKnown = $true } catch {}
function Encryption($letter) {
    if ($letter -notmatch '^[A-Z]$') { return 'Unknown' }
    $mount = "${letter}:"
    $b = @($encrypted | Where-Object MountPoint -eq $mount)
    if ($b.Count -eq 1) {
        if ([string]$b[0].VolumeStatus -eq 'FullyDecrypted' -and [string]$b[0].ProtectionStatus -eq 'Off') { return 'Clear' }
        return 'Encrypted'
    }
    $b = @($cimEncrypted | Where-Object DriveLetter -eq $mount)
    if ($b.Count -eq 1) {
        try {
            $c = Invoke-CimMethod -InputObject $b[0] -MethodName GetConversionStatus -ErrorAction Stop
            $p = Invoke-CimMethod -InputObject $b[0] -MethodName GetProtectionStatus -ErrorAction Stop
            if ($c.ReturnValue -eq 0 -and $p.ReturnValue -eq 0) {
                if ($c.ConversionStatus -eq 0 -and $p.ProtectionStatus -eq 0) { return 'Clear' }
                return 'Encrypted'
            }
        } catch {}
    }
    return 'Unknown'
}
function Fingerprint($d, $ps) {
    $fields = @([string]$d.UniqueId,[string]$d.Number,[string]$d.Size,[string]$d.PartitionStyle)
    foreach ($p in $ps) {
        $fields += @([string]$p.PartitionNumber,[string]$p.Offset,[string]$p.Size,[string]$p.DriveLetter,[string]$p.Guid,[string]$p.Type)
    }
    $json = ConvertTo-Json -InputObject $fields -Compress
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($json)))).Replace('-','').ToLowerInvariant() }
    finally { $sha.Dispose() }
}
function ReadDisk($d) {
    $ps = @($parts | Where-Object DiskNumber -eq $d.Number | Sort-Object Offset)
    $writable = (-not $d.IsOffline -and -not $d.IsReadOnly -and [string]$d.HealthStatus -eq 'Healthy' -and $d.PartitionStyle -in @('GPT','MBR') -and -not [string]::IsNullOrWhiteSpace($d.UniqueId))
    $views = @()
    foreach ($p in $ps) {
        $letter = ([string]$p.DriveLetter).Trim([char]0)
        $v = $null
        try { $v = Get-Volume -Partition $p -ErrorAction Stop } catch {}
        $fs = [string]$v.FileSystem
        $basic = ($p.Type -eq 'Basic' -and ([string]$p.GptType).Trim('{}') -eq 'ebd0a0a2-b9e5-4433-87c0-68b6b72699c7') -or ($d.PartitionStyle -eq 'MBR' -and $p.Type -eq 'IFS' -and [int]$p.MbrType -eq 7)
        $os = ($p.IsBoot -and "${letter}:" -ieq $env:SystemDrive)
        $protected = (-not $basic -or $p.IsSystem -or $p.IsHidden -or $p.IsReadOnly -or $p.IsOffline -or ($p.IsBoot -and -not $os) -or $letter -notmatch '^[A-Z]$')
        $enc = Encryption $letter
        $healthy = $null -ne $v -and [string]$v.HealthStatus -eq 'Healthy'
        $page = @($pageFiles | Where-Object { $_ -like "${letter}:*" }).Count -gt 0
        $eligible = $writable -and -not $protected -and $enc -eq 'Clear' -and $healthy -and $pageFilesKnown
        $resize = $eligible -and $fs -eq 'NTFS' -and (-not $page -or $os)
        $edit = $eligible -and -not $os -and -not $p.IsActive -and -not $page -and $fs -in @('NTFS','exFAT','FAT32')
        $min = [uint64]$p.Size
        $max = [uint64]$p.Size
        if ($resize) {
            try {
                $bounds = Get-PartitionSupportedSize -InputObject $p -ErrorAction Stop
                if ($bounds.SizeMin -gt 0 -and $bounds.SizeMin -le $p.Size -and $bounds.SizeMax -ge $p.Size) {
                    $min = [uint64]$bounds.SizeMin
                    $max = [uint64]$bounds.SizeMax
                }
            } catch {}
        }
        $views += [ordered]@{
            number=[uint32]$p.PartitionNumber; offset=[uint64]$p.Offset; size=[uint64]$p.Size
            letter=$letter; kind=[string]$p.Type; fs=$fs; label=[string]$v.FileSystemLabel
            free=[uint64]$v.SizeRemaining; encryption=$enc; protected=[bool]$protected; os=[bool]$os
            min=$min; max=$max; edit=[bool]$edit
        }
    }
    # Aligned free regions, excluding the header and tail reserved by the disk partition table.
    $gaps = @()
    $cursor = [uint64]1MB
    # Keep all disk geometry as UInt64. Math.Max(0, huge_number) selects Int32 in PS 5.1.
    $limit = [uint64]0
    if ($d.Size -gt 1MB) { $limit = [uint64]($d.Size - 1MB) }
    foreach ($p in @($ps) + @([pscustomobject]@{Offset=$limit;Size=0})) {
        $start = [uint64]$cursor
        $remainder = [uint64]($start % 1MB)
        if ($remainder -ne 0) { $start = [uint64]($start + (1MB - $remainder)) }
        $end = [uint64]($p.Offset - ($p.Offset % 1MB))
        if ($end -gt $start -and ($end - $start) -ge 1MB) {
            $gaps += [ordered]@{offset=$start;size=[uint64]($end-$start)}
        }
        $partitionEnd = [uint64]($p.Offset + $p.Size)
        if ($partitionEnd -gt $cursor) { $cursor = $partitionEnd }
    }
    return [ordered]@{
        number=[uint32]$d.Number; id=[string]$d.UniqueId; token=(Fingerprint $d $ps)
        name=[string]$d.FriendlyName; bus=[string]$d.BusType; style=[string]$d.PartitionStyle
        size=[uint64]$d.Size; health=[string]$d.HealthStatus; writable=[bool]$writable
        partitions=@($views); gaps=@($gaps)
    }
}
function LetterFree($letter) {
    if ($letter -notmatch '^[D-Z]$' -or $letter -in $drives) { throw 'Drive letter is unavailable.' }
}
if ($mode -eq 'scan') {
    $disks = @(Get-Disk | Sort-Object Number | ForEach-Object { ReadDisk $_ })
    ConvertTo-Json -InputObject @{disks=@($disks);usedLetters=@($drives | Where-Object { $_ -match '^[A-Z]$' } | Sort-Object -Unique)} -Depth 8 -Compress
    return
}
if ($mode -ne 'apply') { throw 'Invalid operation mode.' }
# All mutations happen only after a fresh inspection; never interpolate raw user text as code.
$d = Get-Disk -Number ([uint32]$request.disk)
$parts = @(Get-Partition)
$view = ReadDisk $d
if (-not $view.writable -or $view.token -cne $request.token) { throw 'Disk layout changed or disk is not writable. Scan again.' }
if (@(Get-Disk | Where-Object UniqueId -eq $d.UniqueId).Count -ne 1) { throw 'Disk identity is ambiguous.' }
$fresh = @(Get-Partition | Where-Object DiskNumber -eq $d.Number | Sort-Object Offset)
if ((Fingerprint $d $fresh) -cne $request.token) { throw 'Disk layout changed. Scan again.' }
if ($request.op -eq 'create') {
    LetterFree $request.letter
    $gap = @($view.gaps | Where-Object offset -eq ([uint64]$request.offset))
    if ($gap.Count -ne 1 -or $request.size -lt 64MB -or $request.size -gt $gap[0].size -or $request.size -gt $d.LargestFreeExtent -or $request.size % 1MB -ne 0) { throw 'Free region no longer fits.' }
    if ($request.fs -notin @('NTFS','exFAT')) { throw 'Unsupported file system.' }
    $made = New-Partition -InputObject $d -Offset ([uint64]$request.offset) -Size ([uint64]$request.size) -DriveLetter ([char]$request.letter) -Confirm:$false
    if ($null -eq $made -or $made.DiskNumber -ne $d.Number -or $made.Offset -ne $request.offset -or $made.Size -ne $request.size -or [string]$made.DriveLetter -ne $request.letter) { throw 'Created partition differs from preview. Not formatting; scan again.' }
    $new = Get-Partition -DiskId $d.UniqueId -Offset $made.Offset
    if ($new.Size -ne $made.Size -or $new.PartitionNumber -ne $made.PartitionNumber -or [string]$new.DriveLetter -ne $request.letter) { throw 'New partition identity changed. Not formatting.' }
    Format-Volume -Partition $new -FileSystem $request.fs -NewFileSystemLabel $request.label -Confirm:$false | Out-Null
} else {
    $pv = @($view.partitions | Where-Object number -eq ([uint32]$request.partition))
    if ($pv.Count -ne 1 -or $pv[0].protected -or $pv[0].encryption -ne 'Clear') { throw 'Protected or encrypted partition.' }
    $pv = $pv[0]
    $p = Get-Partition -DiskId $d.UniqueId -Offset $pv.offset
    if ($p.Size -ne $pv.size -or [string]$p.DriveLetter -ne $pv.letter) { throw 'Partition changed. Scan again.' }
    switch ($request.op) {
        'resize' {
            if ($request.size -lt $pv.min -or $request.size -gt $pv.max -or $request.size -eq $pv.size -or $request.size % 1MB -ne 0) { throw 'Requested size is outside Windows supported limits.' }
            Resize-Partition -InputObject $p -Size ([uint64]$request.size) -Confirm:$false | Out-Null
        }
        'letter' {
            if (-not $pv.edit) { throw 'Drive letter change is blocked.' }
            LetterFree $request.letter
            Set-Partition -DiskId $d.UniqueId -Offset $p.Offset -NewDriveLetter ([char]$request.letter) -Confirm:$false
        }
        'label' {
            if (-not $pv.edit) { throw 'Rename is blocked.' }
            $v = Get-Volume -Partition $p
            Set-Volume -InputObject $v -NewFileSystemLabel $request.label -Confirm:$false | Out-Null
        }
        default { throw 'Unsupported operation.' }
    }
}
'OK'
