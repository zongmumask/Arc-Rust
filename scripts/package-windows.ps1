param()

$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not $env:RELEASE_VERSION) { throw 'RELEASE_VERSION is required' }
if (-not $env:ARCPDF_PDFIUM_TARGET) { $env:ARCPDF_PDFIUM_TARGET = 'windows_x86_64' }
if (-not $env:RUST_TARGET) { $env:RUST_TARGET = 'x86_64-pc-windows-msvc' }

switch ($env:ARCPDF_PDFIUM_TARGET) {
  'windows_x86_64' { $archiveSuffix = 'windows-x86_64' }
  'windows_arm64'  { $archiveSuffix = 'windows-arm64' }
  default { throw "Unsupported Windows target: $($env:ARCPDF_PDFIUM_TARGET)" }
}

$version = $env:RELEASE_VERSION
$binName = 'arc-pdf-app.exe'
$binSrc = Join-Path "target/$env:RUST_TARGET/release" $binName
if (-not (Test-Path $binSrc)) { throw "Missing release binary: $binSrc" }

$outDir = 'dist/release'
if (Test-Path $outDir) { Remove-Item -Recurse -Force $outDir }
New-Item -ItemType Directory -Force $outDir | Out-Null

$portableName = "arc-pdf-$version-$archiveSuffix-portable.exe"
$setupName = "arc-pdf-$version-$archiveSuffix-setup.exe"
$portable = Join-Path $outDir $portableName
$setup = Join-Path $outDir $setupName

Copy-Item $binSrc $portable -Force

$stage = Join-Path $env:TEMP "arc-pdf-stage-$($env:ARCPDF_PDFIUM_TARGET)"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item $binSrc (Join-Path $stage $binName) -Force

$icon = (Resolve-Path 'assets/AppIcon.ico').Path
$license = if (Test-Path 'LICENSE') { (Resolve-Path 'LICENSE').Path } else { '' }
$stageResolved = (Resolve-Path $stage).Path
$setupResolved = Join-Path (Resolve-Path $outDir).Path $setupName

function Write-Checksum([string]$path) {
  $hash = (Get-FileHash $path -Algorithm SHA256).Hash.ToLowerInvariant()
  $leaf = Split-Path $path -Leaf
  [System.IO.File]::WriteAllText("$path.sha256", "$hash  $leaf`n", [System.Text.Encoding]::ASCII)
}

$licenseLine = ''
if ($license) { $licenseLine = "LicenseData `"$license`"" }

$nsi = @'
Name "Arc PDF __VERSION__"
OutFile "__SETUP__"
InstallDir "$PROGRAMFILES64\Arc PDF"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
Icon "__ICON__"
__LICENSE__
VIProductVersion "__FOUR_VERSION__"
VIFileVersion "__FOUR_VERSION__"
VIAddVersionKey "ProductName" "Arc PDF"
VIAddVersionKey "FileDescription" "Arc PDF Installer"
VIAddVersionKey "FileVersion" "__FOUR_VERSION__"
VIAddVersionKey "ProductVersion" "__FOUR_VERSION__"

Page directory
Page instfiles

UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  SetOutPath "$INSTDIR"
  File "__BINARY__"
  CreateDirectory "$SMPROGRAMS\Arc PDF"
  CreateShortCut "$SMPROGRAMS\Arc PDF\Arc PDF.lnk" "$INSTDIR\arc-pdf-app.exe" "" "$INSTDIR\arc-pdf-app.exe" 0
  CreateShortCut "$DESKTOP\Arc PDF.lnk" "$INSTDIR\arc-pdf-app.exe" "" "$INSTDIR\arc-pdf-app.exe" 0
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArcPDF" "DisplayName" "Arc PDF __VERSION__"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArcPDF" "DisplayVersion" "__VERSION__"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArcPDF" "Publisher" "Arc PDF"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArcPDF" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArcPDF" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArcPDF" "NoRepair" 1
  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\arc-pdf-app.exe"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\Arc PDF\Arc PDF.lnk"
  Delete "$DESKTOP\Arc PDF.lnk"
  RMDir "$SMPROGRAMS\Arc PDF"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArcPDF"
SectionEnd
'@
$fourVersion = "$version.0"
while (($fourVersion -split '\.').Count -lt 4) { $fourVersion += '.0' }
$nsi = $nsi.Replace('__VERSION__', $version)
$nsi = $nsi.Replace('__FOUR_VERSION__', $fourVersion)
$nsi = $nsi.Replace('__SETUP__', $setupResolved)
$nsi = $nsi.Replace('__ICON__', $icon)
$nsi = $nsi.Replace('__LICENSE__', $licenseLine)
$nsi = $nsi.Replace('__BINARY__', (Join-Path $stageResolved $binName))

$nsiPath = Join-Path $env:TEMP "arc-pdf-installer-$($env:ARCPDF_PDFIUM_TARGET).nsi"
[System.IO.File]::WriteAllText($nsiPath, $nsi, [System.Text.Encoding]::ASCII)

$makensis = Get-Command makensis -ErrorAction SilentlyContinue
if (-not $makensis) {
  $candidates = @(
    'C:\Program Files (x86)\NSIS\makensis.exe',
    'C:\Program Files\NSIS\makensis.exe'
  )
  foreach ($candidate in $candidates) {
    if (Test-Path $candidate) { $makensis = Get-Command $candidate; break }
  }
}
if (-not $makensis) { throw 'makensis is not available on PATH' }
& $makensis.Source "/V3" $nsiPath
if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code $LASTEXITCODE" }

if ($env:WINDOWS_CERT_THUMBPRINT) {
  $signtool = Get-Command signtool -ErrorAction SilentlyContinue
  if (-not $signtool) { throw 'WINDOWS_CERT_THUMBPRINT is set but signtool is not available' }
  $timestampArgs = @()
  if ($env:WINDOWS_TIMESTAMP_URL) { $timestampArgs = @('/tr', $env:WINDOWS_TIMESTAMP_URL, '/td', 'sha256') }
  foreach ($file in @($portable, $setup)) {
    & $signtool.Source sign /sha1 $env:WINDOWS_CERT_THUMBPRINT /fd sha256 @timestampArgs $file
    if ($LASTEXITCODE -ne 0) { throw "signtool failed for $file with exit code $LASTEXITCODE" }
  }
} else {
  Write-Output 'WINDOWS_CERT_THUMBPRINT not set; Windows artifacts are unsigned for CI validation only.'
}

Remove-Item -Recurse -Force $stage
Remove-Item -Force $nsiPath
Write-Checksum $portable
Write-Checksum $setup
Write-Output "Packaged: $portable"
Write-Output "Packaged: $setup"
