#requires -Version 7
# Compare two packaged Windows CLIs on a card already present in a local directory.
# All input is generated in a new private fixture. The command never executes a plan.
# For the 3.13 GB scenario pass -PairCount 83 -MiBPerPair 36 -Runs 4.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][string]$Reference,
    [ValidateRange(1, 10)][int]$Runs = 4,
    [ValidateRange(1, 200)][int]$PairCount = 83,
    [ValidateRange(2, 48)][int]$MiBPerPair = 4
)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'This benchmark expects the Windows desktop CLI.' }
if ($null -eq $env:LOCALAPPDATA) { throw 'Local application data unavailable.' }
if ($PairCount * $MiBPerPair -gt 3200) { throw 'Maximum size is 3200 MiB on each side.' }

function Resolve-LocalCli([string]$File) {
    $full = [IO.Path]::GetFullPath($File, $PWD.Path)
    if ($full -notmatch '^[A-Za-z]:\\' -or [IO.DriveInfo]::new($full.Substring(0, 2)).DriveType -ne 'Fixed') { throw 'Use a local binary.' }
    $exe = Get-Item -LiteralPath $full -Force
    if ($exe.PSIsContainer -or $exe.Name -cne 'lumen-cli.exe' -or $exe.LinkType) { throw 'Expected a regular lumen-cli.exe.' }
    return $exe.FullName
}
$bins = @{ Reference = Resolve-LocalCli $Reference; Candidate = Resolve-LocalCli $Candidate }
$hashes = @{ Reference = (Get-FileHash -LiteralPath $bins.Reference).Hash; Candidate = (Get-FileHash -LiteralPath $bins.Candidate).Hash }
$parent = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Temp'
if ($parent -notmatch '^[A-Za-z]:\\' -or (Get-Item -LiteralPath $parent -Force).LinkType) { throw 'Unexpected temporary directory.' }
$drive = [IO.DriveInfo]::new($parent.Substring(0, 2))
if ($drive.DriveType -ne 'Fixed' -or $drive.AvailableFreeSpace -lt 2L * $PairCount * $MiBPerPair * 1MB + 2GB) { throw 'Not enough local scratch space.' }
$parent = (Resolve-Path -LiteralPath $parent).ProviderPath
$tag = 'lumen-compare-' + [guid]::NewGuid().ToString('N')
$root = Join-Path $parent $tag
$card = Join-Path $root 'card'
$source = Join-Path $card 'DCIM\100CAM'
$library = Join-Path $root 'library'
$target = Join-Path $library '2026\12\2026-12-06'
$clients = @{}
$files = @{}
$timings = [Collections.Generic.List[object]]::new()
$utf8 = [Text.UTF8Encoding]::new($false)
function Open-MeasurementCli([string]$Which) {
    $psi = [Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $bins[$Which]
    $psi.WorkingDirectory = $root
    $psi.CreateNoWindow = $true
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.StandardInputEncoding = $utf8
    $psi.StandardOutputEncoding = $utf8
    [void]$psi.Environment.Remove('NEBULUME_DATA_DIR')
    foreach ($arg in @('--data-dir', (Join-Path $root ('profile-' + $Which)), 'stdio')) { $psi.ArgumentList.Add($arg) }
    return [Diagnostics.Process]::Start($psi)
}
function Invoke-Measurement([string]$Which, [string]$Command, [hashtable]$Arguments) {
    $process = $clients[$Which]
    $frame = ConvertTo-Json -InputObject @{id=1;command=$Command;params=$Arguments} -Depth 10 -Compress
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $process.StandardInput.WriteLine($frame)
    $process.StandardInput.Flush()
    $message = $process.StandardOutput.ReadLineAsync()
    if (-not $message.Wait(600000)) { throw 'No planning reply within ten minutes.' }
    $clock.Stop()
    $reply = ConvertFrom-Json -InputObject $message.Result -AsHashtable -Depth 32
    if ($reply.id -ne 1 -or $reply.error -or -not $reply.Contains('result')) { throw "Invalid $Which response to $Command $($reply.error.code)" }
    return @{data=$reply.result;ms=[Math]::Round($clock.Elapsed.TotalMilliseconds, 2)}
}
function Get-MedianMilliseconds([double[]]$Values) {
    $sorted = @($Values | Sort-Object)
    return [Math]::Round(($sorted[[Math]::Floor(($sorted.Count-1)/2)] + $sorted[[Math]::Floor($sorted.Count/2)]) / 2, 2)
}
$rootEntry = New-Item -ItemType Directory -Path $root
try {
    if ($rootEntry.FullName -cne $root -or $rootEntry.LinkType -or $rootEntry.Parent.FullName -cne $parent) { throw 'Unexpected generated folder.' }
    [void][IO.Directory]::CreateDirectory($source)
    [void][IO.Directory]::CreateDirectory($target)
    $block = [byte[]]::new(1MB)
    [Random]::new(20261213).NextBytes($block)
    # Minimal TIFF with ExifIFD → DateTimeOriginal, optionally enclosed in APP1.
    [byte[]]$tiff = (73,73,42,0,8,0,0,0,1,0,105,135,4,0,1,0,0,0,26,0,0,0,0,0,0,0,1,0,3,144,2,0,20,0,0,0,44,0,0,0,0,0,0,0)
    $tiff += [Text.Encoding]::ASCII.GetBytes('2026:12:06 14:12:13')
    $tiff += [byte]0
    [byte[]]$jpeg = [byte[]](255,216,255,225,0,72,69,120,105,102,0,0) + $tiff + [byte[]](255,217)
    $jpgMiB = [int][Math]::Max(1.0, [Math]::Floor($MiBPerPair * 0.28))
    $sizes = @{JPG=$jpgMiB; NEF=($MiBPerPair-$jpgMiB)}
    $total = 0L
    for ($n = 0; $n -lt $PairCount; $n++) {
        foreach ($ext in @('JPG', 'NEF')) {
            $name = 'DSC_{0:D4}.{1}' -f $n, $ext
            $file = Join-Path $source $name
            if ($ext -eq 'JPG') { $jpeg.CopyTo($block, 0) } else { $tiff.CopyTo($block, 0) }
            ([BitConverter]::GetBytes([int]$n)).CopyTo($block, 128)
            $stream = [IO.File]::Open($file, 'CreateNew', 'Write', 'None')
            $digest = [Security.Cryptography.IncrementalHash]::CreateHash('SHA256')
            try {
                for ($i = 0; $i -lt $sizes[$ext]; $i++) {
                    $block[132] = [byte]$i
                    $stream.Write($block, 0, $block.Length)
                    $digest.AppendData($block)
                }
                $stream.Write($block, 0, $n)
                $digest.AppendData($block, 0, $n)
                $files[$name] = @{len=$stream.Length;sha=[Convert]::ToHexString($digest.GetHashAndReset())}
                $total += $stream.Length
            } finally { $stream.Dispose(); $digest.Dispose() }
            [IO.File]::Copy($file, (Join-Path $target $name), $false)
        }
    }
    foreach ($which in @('Reference','Candidate')) {
        $clients[$which] = Open-MeasurementCli $which
        foreach ($check in @('library.list','storage.list')) {
            if ((Invoke-Measurement $which $check @{}).data.Count -ne 0) { throw 'Expected an empty test profile.' }
        }
    }
    for ($pass = 1; $pass -le $Runs; $pass++) {
        $order = if ($pass % 2) { @('Reference','Candidate') } else { @('Candidate','Reference') }
        foreach ($which in $order) {
            $scan = 'trial_' + $pass
            $request = @{source=$card;destination=$library;deduplicate=$true;rules=@{date_basis='capture';date_layout='Y/M/Y-M-D'};scan_id=$scan}
            $reply = Invoke-Measurement $which 'import.plan' $request
            $plan = $reply.data
            if ($plan.items.Count -ne $files.Count -or $plan.duplicate_count -ne $files.Count -or $plan.total_bytes -ne 0 -or $plan.warnings.Count) { throw 'Plan did not account for every duplicate.' }
            $seen = @{}
            $samples = 0
            foreach ($item in $plan.items) {
                $key = [IO.Path]::GetFileName($item.source)
                if ($seen.ContainsKey($key) -or -not $files.ContainsKey($key) -or $item.status -ne 'duplicate' -or $item.date_source -ne 'exif' -or $item.sha256 -ne $files[$key].sha -or $item.size -ne $files[$key].len -or $item.duplicate_path -cne ('2026/12/2026-12-06/' + $key)) { throw 'Unexpected duplicate evidence.' }
                $seen[$key] = $true
                if ($item.quick_fingerprint) { $samples++ }
            }
            $status = (Invoke-Measurement $which 'import.plan.status' @{scan_id=$scan}).data
            if ($status.status -ne 'completed') { throw 'Expected a completed review.' }
            $timings.Add([ordered]@{
                pass = $pass
                cli = $which
                elapsedMs = $reply.ms
                sampled = $samples
                matches = $plan.duplicate_count
                completedStage = $status.progress.stage
                completedUnits = $status.progress.done
            })
        }
    }
    foreach ($folder in @($source, $target)) {
        foreach ($name in $files.Keys) {
            $item = Get-Item -LiteralPath (Join-Path $folder $name)
            if ($item.LinkType -or $item.Length -ne $files[$name].len -or (Get-FileHash -LiteralPath $item.FullName).Hash -ne $files[$name].sha) { throw 'A generated file changed.' }
        }
    }
    $verified = $files.Count * 2
} finally {
    foreach ($client in $clients.Values) {
        $client.StandardInput.Close()
        if (-not $client.WaitForExit(30000)) { throw 'Temporary process did not exit. Test directory retained.' }
        $client.Dispose()
    }
    $cleanup = Get-Item -LiteralPath $root -Force
    if ($tag -cnotmatch '^lumen-compare-[0-9a-f]{32}$' -or $cleanup.LinkType -or $cleanup.Parent.FullName -cne $parent -or (Resolve-Path -LiteralPath $root).ProviderPath -cne (Join-Path $parent $tag)) { throw 'Unexpected cleanup path.' }
    foreach ($child in Get-ChildItem -LiteralPath $root -Recurse -Force) {
        if ($child.LinkType -or ($child.Attributes -band [IO.FileAttributes]::ReparsePoint) -or -not $child.FullName.StartsWith($root + '\', [StringComparison]::Ordinal)) { throw 'Unexpected link in the synthetic fixture.' }
        if ($child.PSIsContainer) { continue }
        $relative = $child.FullName.Substring($root.Length + 1).Replace('\','/')
        if ($relative -match '^profile-(Reference|Candidate)/(catalog|storage|remote-cache|ingest)/[^/]+[./].*$' -and $child.Extension -in @('.lock','.sqlite3','.sqlite3-shm','.sqlite3-wal','.json')) { continue }
        if ($child.DirectoryName -notin @($source, $target) -or $child.Name -cnotmatch '^DSC_[0-9]{4}\.(JPG|NEF)$') { throw 'Unexpected file. Scratch directory retained.' }
    }
    Remove-Item -LiteralPath $root -Force -Recurse -ErrorAction Stop
    if (Test-Path -LiteralPath $root) { throw 'Scratch folder remains.' }
}
$oldMs = Get-MedianMilliseconds (($timings | Where-Object cli -eq 'Reference').elapsedMs)
$newMs = Get-MedianMilliseconds (($timings | Where-Object cli -eq 'Candidate').elapsedMs)
[ordered]@{
    sha256 = $hashes
    localOnly = $true
    runs = $Runs
    filesPerSide = $files.Count
    bytesPerSide = $total
    trials = $timings
    referenceMedianMs = $oldMs
    candidateMedianMs = $newMs
    verifiedFiles = $verified
    temporaryDirectoryRemoved = $true
} | ConvertTo-Json -Depth 8
