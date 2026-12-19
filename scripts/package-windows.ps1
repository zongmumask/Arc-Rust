param()

$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not $env:RELEASE_VERSION) { throw 'RELEASE_VERSION is required' }
if (-not $env:ARCPDF_PDFIUM_TARGET) { $env:ARCPDF_PDFIUM_TARGET = 'windows_x86_64' }
if (-not $env:RUST_TARGET) { $env:RUST_TARGET = 'x86_64-pc-windows-msvc' }

$binName = 'arc-pdf-app.exe'
$binSrc = Join-Path "target/$env:RUST_TARGET/release" $binName
if (-not (Test-Path $binSrc)) { throw "Missing release binary: $binSrc" }

$outDir = 'dist/release'
if (Test-Path $outDir) { Remove-Item -Recurse -Force $outDir }
$pkgName = "arc-pdf-$($env:RELEASE_VERSION)-$($env:ARCPDF_PDFIUM_TARGET)"
$stage = Join-Path $outDir $pkgName
$zip = Join-Path $outDir "$pkgName.zip"
$checksum = "$zip.sha256"

if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
New-Item -ItemType Directory -Force $outDir | Out-Null

Copy-Item $binSrc (Join-Path $stage $binName) -Force
if (Test-Path LICENSE) { Copy-Item LICENSE $stage -Force }

@"
Arc PDF $($env:RELEASE_VERSION) ($($env:ARCPDF_PDFIUM_TARGET))

Run:
  .\$binName [optional.pdf]

This is a minimal zip distribution. MSI/installer packaging can be added
once signing and installer branding are finalized.
"@ | Set-Content -Encoding UTF8 (Join-Path $stage 'README.txt')

if (Test-Path $zip) { Remove-Item -Force $zip }
if (Test-Path $checksum) { Remove-Item -Force $checksum }
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -Force

$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
$leaf = Split-Path $zip -Leaf
[System.IO.File]::WriteAllText($checksum, "$hash  $leaf`n", [System.Text.Encoding]::ASCII)
Write-Output "Packaged: $zip"
