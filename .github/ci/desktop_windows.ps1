param([switch]$CompilerKey, [switch]$PrepareSdkOnly)
$ErrorActionPreference = "Stop"
if ($CompilerKey -and $PrepareSdkOnly) { throw "Select either -CompilerKey or -PrepareSdkOnly" }
if (-not $PrepareSdkOnly) {
  $VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
  $VsPath = & $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
  if (-not $VsPath) { throw "Missing the Visual Studio C++ toolchain" }
  if ($CompilerKey) {
    $version = Get-Content -Raw -LiteralPath "$VsPath\VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt"
    return "msvc-$($version.Trim())"
  }

  $Workspace = if ($env:GITHUB_WORKSPACE) { $env:GITHUB_WORKSPACE } else { (Resolve-Path "$PSScriptRoot/../..").Path }
  $FfiLib = "$Workspace/core/easytier-v2.7.2/target/release/easytier_ffi.lib"
  if (-not (Test-Path -LiteralPath $FfiLib -PathType Leaf)) { throw "Missing $FfiLib" }
}

# Cache archives only. Recreate both SDKs from authenticated inputs for every job.
$TempRoot = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }
$SdkCache = Join-Path $TempRoot "vv-win-sdk-cache"
$SdkDir = if ($PrepareSdkOnly -or -not $env:RUNNER_TEMP) { "vv-win-sdk-$([guid]::NewGuid())" } else { "vv-win-sdk" }
$SdkRoot = (Join-Path $TempRoot $SdkDir) -replace '\\', '/'
$Sdl = & "$PSScriptRoot/expand_verified_sdk.ps1" -Cache $SdkCache -Destination "$SdkRoot/sdl2" `
  -Uri "https://github.com/libsdl-org/SDL/releases/download/release-2.30.11/SDL2-devel-2.30.11-VC.zip" `
  -Sha256 "6e524b5f0e3ecd9fe3b439336b5e7c3fe597e8823e8e62c8e3074d335e9ca7d9"
$SdlRoot = "$SdkRoot/sdl2/SDL2-2.30.11"

# FFmpeg-Builds retains month-end releases for two years. Pin the x64 GPL shared build.
$FfmpegPackage = "ffmpeg-n8.1.3-1018-g945159fc5b-win64-gpl-shared-8.1"
$Ffmpeg = & "$PSScriptRoot/expand_verified_sdk.ps1" -Cache $SdkCache -Destination "$SdkRoot/ffmpeg" `
  -Uri "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/$FfmpegPackage.zip" `
  -Sha256 "c857d67074b27ebbe31f22aaffea840dbf471d199c141b7fa89f1f18c28c4022"
$FfmpegRoot = "$SdkRoot/ffmpeg/$FfmpegPackage"
$RuntimeDlls = @(
  "$SdlRoot/lib/x64/SDL2.dll"
  "$FfmpegRoot/bin/avcodec-62.dll"
  "$FfmpegRoot/bin/avformat-62.dll"
  "$FfmpegRoot/bin/avutil-60.dll"
  "$FfmpegRoot/bin/swresample-6.dll"
  "$FfmpegRoot/bin/swscale-9.dll"
)
foreach ($file in $RuntimeDlls + @(
  "$SdlRoot/include/SDL.h", "$SdlRoot/lib/x64/SDL2.lib", "$FfmpegRoot/include/libavcodec/avcodec.h",
  "$FfmpegRoot/include/libavformat/avformat.h", "$FfmpegRoot/lib/avformat.lib",
  "$FfmpegRoot/lib/avcodec.lib", "$FfmpegRoot/lib/avutil.lib", "$FfmpegRoot/lib/swscale.lib"
)) {
  if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing SDK input $file" }
}

$Provenance = "$SdkRoot/windows-sdk-provenance.txt"
@(
  "SDL2_URL=$($Sdl.Uri)"
  "SDL2_SHA256=$($Sdl.Sha256)"
  "FFMPEG_URL=$($Ffmpeg.Uri)"
  "FFMPEG_SHA256=$($Ffmpeg.Sha256)"
) | Set-Content -LiteralPath $Provenance -Encoding utf8
if ($PrepareSdkOnly) {
  "SDL2_ROOT=$SdlRoot"
  "FFMPEG_ROOT=$FfmpegRoot"
  "PROVENANCE=$Provenance"
  return
}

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

Copy-Item -LiteralPath $RuntimeDlls -Destination "desktop/stage-worker/build/" -Force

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
Copy-Item -LiteralPath $RuntimeDlls -Destination "_native/" -Force
Copy-Item -LiteralPath $Provenance -Destination "_native/" -Force
