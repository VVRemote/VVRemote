param([switch]$CompilerKey)
$ErrorActionPreference = "Stop"
$VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$VsPath = & $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $VsPath) { throw "Missing the Visual Studio C++ toolchain" }
if ($CompilerKey) {
  $version = Get-Content -Raw -LiteralPath "$VsPath\VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt"
  return "msvc-$($version.Trim())"
}

$FfiLib = "$env:GITHUB_WORKSPACE/core/easytier-v2.7.2/target/release/easytier_ffi.lib"
if (-not (Test-Path $FfiLib)) { throw "Missing $FfiLib" }

$SdkCache = "$env:GITHUB_WORKSPACE/.win-native-sdk"
New-Item -ItemType Directory -Force -Path $SdkCache | Out-Null

$SdlHeader = Get-ChildItem -Path $SdkCache -Recurse -Filter "SDL.h" -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $SdlHeader) {
  $SdlZip = "$env:RUNNER_TEMP/sdl2-vc.zip"
  Invoke-WebRequest -Uri "https://github.com/libsdl-org/SDL/releases/download/release-2.30.11/SDL2-devel-2.30.11-VC.zip" -OutFile $SdlZip
  Expand-Archive -Path $SdlZip -DestinationPath "$SdkCache/sdl2" -Force
  $SdlHeader = Get-ChildItem -Path "$SdkCache/sdl2" -Recurse -Filter "SDL.h" | Select-Object -First 1
}
if (-not $SdlHeader) { throw "Failed to locate SDL.h in $SdkCache" }
$SdlRoot = ($SdlHeader.Directory.Parent.FullName -replace '\\', '/')

$AvHeader = Get-ChildItem -Path $SdkCache -Recurse -Filter "avcodec.h" -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $AvHeader) {
  $FfZip = "$env:RUNNER_TEMP/ffmpeg-win64-shared.zip"
  try {
    Invoke-WebRequest -Uri "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-n8.1-latest-win64-gpl-shared-8.1.zip" -OutFile $FfZip
  } catch {
    Invoke-WebRequest -Uri "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl-shared.zip" -OutFile $FfZip
  }
  Expand-Archive -Path $FfZip -DestinationPath "$SdkCache/ffmpeg" -Force
  $AvHeader = Get-ChildItem -Path "$SdkCache/ffmpeg" -Recurse -Filter "avcodec.h" | Select-Object -First 1
}
if (-not $AvHeader) { throw "Failed to locate avcodec.h in $SdkCache" }
$FfmpegRoot = ($AvHeader.Directory.Parent.Parent.FullName -replace '\\', '/')

& "$VsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
cmake -S desktop/stage-worker -B desktop/stage-worker/build -G Ninja `
  -DCMAKE_BUILD_TYPE=Release `
  -DCMAKE_C_COMPILER_LAUNCHER=sccache `
  -DCMAKE_CXX_COMPILER_LAUNCHER=sccache `
  -DFETCHCONTENT_BASE_DIR="$env:GITHUB_WORKSPACE/.cmake-fetchcontent-cache" `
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
