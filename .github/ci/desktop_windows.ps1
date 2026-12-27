param(
  [switch]$CompilerKey,
  [switch]$PrepareSdkOnly
)

$ErrorActionPreference = "Stop"

function Resolve-VsPath {
  $VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
  $VsPath = & $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
  if (-not $VsPath) { throw "Missing the Visual Studio C++ toolchain" }
  return $VsPath
}

if ($CompilerKey) {
  $VsPath = Resolve-VsPath
  $version = Get-Content -Raw -LiteralPath "$VsPath\VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt"
  return "msvc-$($version.Trim())"
}

$Workspace = if ($env:GITHUB_WORKSPACE) {
  $env:GITHUB_WORKSPACE
} else {
  (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
}
$TempRoot = if ($env:RUNNER_TEMP) {
  $env:RUNNER_TEMP
} else {
  [System.IO.Path]::GetTempPath()
}

$SdlArchiveName = "SDL2-devel-2.30.11-VC.zip"
$SdlUrl = "https://github.com/libsdl-org/SDL/releases/download/release-2.30.11/$SdlArchiveName"
$SdlSha256 = "6e524b5f0e3ecd9fe3b439336b5e7c3fe597e8823e8e62c8e3074d335e9ca7d9"

$FfmpegArchiveName = "ffmpeg-8.1.2-full_build-shared.zip"
$FfmpegUrl = "https://github.com/GyanD/codexffmpeg/releases/download/8.1.2/$FfmpegArchiveName"
$FfmpegSha256 = "274923c68904a9b76c73b908f57923dafba81155856cd742138515ded570d066"

$ArchiveCache = Join-Path $TempRoot "vv-win-sdk-cache"
$SdkDir = Join-Path $TempRoot "vv-win-native-sdk"
New-Item -ItemType Directory -Force -Path $ArchiveCache, $SdkDir | Out-Null

function Get-VerifiedArchive {
  param(
    [Parameter(Mandatory = $true)][string]$Name,
    [Parameter(Mandatory = $true)][string]$Url,
    [Parameter(Mandatory = $true)][string]$ExpectedSha256,
    [Parameter(Mandatory = $true)][string]$ArchivePath,
    [Parameter(Mandatory = $true)][string]$ExtractDir
  )

  $ExpectedNorm = $ExpectedSha256.ToLowerInvariant()
  if (-not (Test-Path -LiteralPath $ArchivePath)) {
    $TempDownload = "$ArchivePath.tmp"
    try {
      Invoke-WebRequest -Uri $Url -OutFile $TempDownload
      $DownloadSha256 = (Get-FileHash -LiteralPath $TempDownload -Algorithm SHA256).Hash.ToLowerInvariant()
      if ($DownloadSha256 -ne $ExpectedNorm) {
        throw "$Name SHA-256 mismatch for downloaded $Url : expected $ExpectedNorm, got $DownloadSha256"
      }
      Move-Item -LiteralPath $TempDownload -Destination $ArchivePath -Force
    } finally {
      if (Test-Path -LiteralPath $TempDownload) {
        Remove-Item -LiteralPath $TempDownload -Force
      }
    }
  }

  $ActualSha256 = (Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($ActualSha256 -ne $ExpectedNorm) {
    throw "$Name SHA-256 mismatch for cached $ArchivePath ($Url): expected $ExpectedNorm, got $ActualSha256"
  }

  if (Test-Path -LiteralPath $ExtractDir) {
    Remove-Item -LiteralPath $ExtractDir -Recurse -Force
  }
  Expand-Archive -LiteralPath $ArchivePath -DestinationPath $ExtractDir -Force
}

$SdlZip = Join-Path $ArchiveCache $SdlArchiveName
$SdlExtractDir = Join-Path $SdkDir "sdl2"
Get-VerifiedArchive -Name "SDL2" -Url $SdlUrl -ExpectedSha256 $SdlSha256 -ArchivePath $SdlZip -ExtractDir $SdlExtractDir
$SdlHeader = Get-ChildItem -Path $SdlExtractDir -Recurse -Filter "SDL.h" | Select-Object -First 1
if (-not $SdlHeader) { throw "Failed to locate SDL.h in $SdlExtractDir" }
$SdlRoot = ($SdlHeader.Directory.Parent.FullName -replace '\\', '/')

$FfmpegZip = Join-Path $ArchiveCache $FfmpegArchiveName
$FfmpegExtractDir = Join-Path $SdkDir "ffmpeg"
Get-VerifiedArchive -Name "FFmpeg" -Url $FfmpegUrl -ExpectedSha256 $FfmpegSha256 -ArchivePath $FfmpegZip -ExtractDir $FfmpegExtractDir
$AvHeader = Get-ChildItem -Path $FfmpegExtractDir -Recurse -Filter "avcodec.h" | Select-Object -First 1
if (-not $AvHeader) { throw "Failed to locate avcodec.h in $FfmpegExtractDir" }
$FfmpegRoot = ($AvHeader.Directory.Parent.Parent.FullName -replace '\\', '/')

$ProvenanceFile = Join-Path $SdkDir "windows-sdk-provenance.txt"
@(
  "Verified Windows x64 native SDK archives for VV Remote"
  "SDL2_URL=$SdlUrl"
  "SDL2_SHA256=$SdlSha256"
  "FFMPEG_URL=$FfmpegUrl"
  "FFMPEG_SHA256=$FfmpegSha256"
) | Set-Content -LiteralPath $ProvenanceFile -Encoding utf8

if ($PrepareSdkOnly) {
  Write-Output "SDL2_ROOT=$SdlRoot"
  Write-Output "FFMPEG_ROOT=$FfmpegRoot"
  Write-Output "PROVENANCE=$ProvenanceFile"
  exit 0
}

$FfiLib = "$Workspace/core/easytier-v2.7.2/target/release/easytier_ffi.lib"
if (-not (Test-Path $FfiLib)) { throw "Missing $FfiLib" }

$VsPath = Resolve-VsPath
& "$VsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
cmake -S desktop/stage-worker -B desktop/stage-worker/build -G Ninja `
  -DCMAKE_BUILD_TYPE=Release `
  -DCMAKE_C_COMPILER_LAUNCHER=sccache `
  -DCMAKE_CXX_COMPILER_LAUNCHER=sccache `
  -DFETCHCONTENT_BASE_DIR="$Workspace/.cmake-fetchcontent-cache" `
  -DEASYTIER_FFI_STATIC_LIB="$FfiLib" `
  -DSDL2_ROOT="$SdlRoot" `
  -DFFMPEG_ROOT="$FfmpegRoot" `
  -DVIBE_STAGE_BUILD_TESTS=ON `
  -DVIBE_BUILD_HOST_DAEMON=ON `
  -DVIBE_BUILD_VIBEPOLLO_IPC_AND_E2E_TESTS=ON
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cmake --build desktop/stage-worker/build --parallel
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Copy-Item "$SdlRoot/lib/x64/SDL2.dll" -Destination "desktop/stage-worker/build/" -Force
Get-ChildItem "$FfmpegRoot/bin" -Filter "*.dll" | ForEach-Object {
  if ($_.Name -match '^(avcodec|avutil|swscale|swresample)-.*\.dll$') {
    Copy-Item $_.FullName -Destination "desktop/stage-worker/build/" -Force
  }
}

sccache --show-stats --stats-format=json > desktop/stage-worker/build/sccache.json
sccache --stop-server
ctest --test-dir desktop/stage-worker/build --output-on-failure --verbose --no-tests=error
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

& ./desktop/stage-worker/tests/test_update_guard.ps1 -Guard ./desktop/stage-worker/build/vv-update-guard.exe
New-Item -ItemType Directory -Force -Path "_native" | Out-Null
foreach ($BinName in @("vv-stage-worker.exe", "vv-host-daemon.exe", "vv-update-guard.exe")) {
  $BinPath = "desktop/stage-worker/build/$BinName"
  if (-not (Test-Path $BinPath) -or (Get-Item $BinPath).Length -le 1024) { throw "Missing $BinPath" }
  Copy-Item $BinPath -Destination "_native/" -Force
}
Copy-Item "desktop/stage-worker/build/*.dll" -Destination "_native/" -Force
Copy-Item -LiteralPath $ProvenanceFile -Destination "_native/windows-sdk-provenance.txt" -Force
