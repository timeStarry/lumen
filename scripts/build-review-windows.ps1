#Requires -Version 7.0
<#
Build an unpackaged Windows review copy with its own single-instance key,
catalog, WebView profile and CLI. Never replaces an installed executable.
Run from the repository root. Use a fresh numeric suffix for a fresh catalog.
#>
[CmdletBinding()]
param(
    [ValidatePattern('^[0-9]{1,20}$')]
    [string] $Suffix = (Get-Date -Format 'yyyyMMddHHmmss'),
    [string] $OutputDirectory,
    [ValidateRange(1, 12)]
    [int] $Jobs = 2,
    [switch] $UseExistingFrontend
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'This script builds the Windows desktop review copy.' }
$root = Split-Path -Parent $PSScriptRoot
$id = "app.nebulume.review.$Suffix"
$build = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) "Temp/LumenReviewBuild-$Suffix"
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $root "artifacts/review/$Suffix" }
$destination = [IO.Path]::GetFullPath($OutputDirectory, (Get-Location).Path)
$desktopCopy = Join-Path $destination 'lumen-review.exe'
$cliCopy = Join-Path $destination 'lumen-cli.exe'
foreach ($item in @($desktopCopy, $cliCopy)) {
    if (Test-Path -LiteralPath $item) { throw "Choose a new output directory. Already present: $item" }
}

function Get-ReviewFrontendManifest {
    $dist = Join-Path $root 'packages/ui/dist'
    $files = Get-ChildItem -LiteralPath $dist -Recurse -File -Force | Sort-Object FullName
    foreach ($item in $files) {
        $relative = [IO.Path]::GetRelativePath($dist, $item.FullName)
        "$relative`t$((Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash)"
    }
}

function Assert-ReviewFrontend([string] $Executable, [string[]] $Manifest) {
    $current = @(Get-ReviewFrontendManifest)
    if (($Manifest -join "`n") -cne ($current -join "`n")) {
        throw 'Frontend changed during the desktop build. Run the review build again.'
    }
    # Tauri compresses assets but keeps the Vite filenames in its lookup table.
    $embedded = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Executable))
    $assets = Get-ChildItem -LiteralPath (Join-Path $root 'packages/ui/dist/assets') -File |
        Where-Object Extension -in '.js', '.css'
    if (-not $assets) { throw 'No JavaScript or CSS in the production frontend.' }
    foreach ($asset in $assets) {
        if (-not $embedded.Contains($asset.Name, [StringComparison]::Ordinal)) {
            throw "Desktop binary is missing the current frontend asset $($asset.Name)."
        }
    }
}

$previous = @{}
foreach ($key in @('TAURI_CONFIG', 'LUMEN_REVIEW_IDENTIFIER', 'CARGO_TARGET_DIR')) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
}
Push-Location -LiteralPath $root
try {
    if (-not $UseExistingFrontend) {
        pnpm build
        if ($LASTEXITCODE -ne 0) { throw 'Production frontend build failed.' }
    }
    if (-not (Test-Path -LiteralPath 'packages/ui/dist/index.html' -PathType Leaf)) {
        throw 'Missing frontend. Run pnpm build first.'
    }
    $frontend = @(Get-ReviewFrontendManifest)
    $base = Get-Content -LiteralPath 'crates/neb-app/tauri.conf.json' -Raw | ConvertFrom-Json
    $windows = @($base.app.windows)
    $windows[0].title = 'Lumen · 独立预览'
    $windows[0].height = 900
    $env:TAURI_CONFIG = @{
        productName = 'Lumen Review'
        identifier = $id
        app = @{ windows = $windows }
    } | ConvertTo-Json -Depth 20 -Compress
    $env:LUMEN_REVIEW_IDENTIFIER = $id
    $env:CARGO_TARGET_DIR = $build
    cargo build --release --locked -p neb-app -p neb-cli --features tauri/custom-protocol -j $Jobs
    if ($LASTEXITCODE -ne 0) { throw 'Review build failed.' }
    $cli = Join-Path $build 'release/lumen-cli.exe'
    $desktop = Join-Path $build 'release/lumen.exe'
    $probe = Join-Path $build ('verification/' + [guid]::NewGuid().ToString('N'))
    $info = & $cli --data-dir $probe info --compact | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $info.review_identifier -ne $id -or $info.data_dir -ne $probe -or
        $info.version -ne $base.version) {
        throw 'The bundled CLI did not confirm the review identifier, catalog and version.'
    }
    Assert-ReviewFrontend -Executable $desktop -Manifest $frontend
    [IO.Directory]::CreateDirectory($destination) | Out-Null
    [IO.File]::Copy($cli, $cliCopy, $false)
    [IO.File]::Copy($desktop, $desktopCopy, $false)
    [pscustomobject]@{
        Desktop = $desktopCopy
        CLI = $cliCopy
        Identifier = $id
        Catalog = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) $id
        Version = $info.version
    } | Format-List
} finally {
    foreach ($key in $previous.Keys) {
        # PowerShell 7.5+ can coerce a missing value to an empty string. An
        # empty TAURI_CONFIG makes the next regular Tauri build fail to parse.
        if ($null -eq $previous[$key]) {
            Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue
        } else {
            [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
        }
    }
    Pop-Location
}
