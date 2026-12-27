//! Host virtual audio sink status probe and user-confirmed direct Valve official CDN installer.
//!
//! Compliance & copyright invariant:
//! - Zero bytes of Valve Corporation proprietary driver binaries are stored in this repository,
//!   CI build artifacts, or installer bundles.
//! - Existing installed virtual sinks (`Steam Streaming Speakers`, `VB-Audio Virtual Cable`, etc.)
//!   are discovered and reused automatically.
//! - Downloading `SteamStreamingSpeakers` occurs ONLY on the user's own Windows PC after the user
//!   reads the copyright/source disclosure dialog in Host Settings and explicitly passes
//!   `confirmed == true`, connecting directly over HTTPS to Valve's official first-party CDN
//!   (`cdn.akamai.steamstatic.com` / `media.steampowered.com`) and verifying both the manifest
//!   SHA-256 and Microsoft's `CN=Microsoft Windows Hardware Compatibility Publisher` WHQL signature.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::host_ipc_client::HostIpcClient;

pub const VALVE_CDN_PRIMARY_BASE: &str = "https://cdn.akamai.steamstatic.com/client";
pub const VALVE_CDN_FALLBACK_BASE: &str = "https://media.steampowered.com/client";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostAudioDriverStatus {
    pub supported_os: bool,
    pub physical_render_count: u32,
    pub virtual_sink_installed: bool,
    pub virtual_sink_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostAudioDriverInstallResult {
    pub ok: bool,
    pub status: HostAudioDriverStatus,
    pub message: String,
}

/// Parses Valve's `steam_client_win32` VDF manifest and returns `(bins_win32_zip_file, sha256_hex)`.
pub fn parse_valve_bins_win32_manifest(manifest_text: &str) -> Result<(String, String), String> {
    let idx = manifest_text
        .find("\"bins_win32\"")
        .ok_or_else(|| crate::ui_language::valve_missing().to_string())?;
    let tail = &manifest_text[idx..];
    let open_brace = tail
        .find('{')
        .ok_or_else(|| crate::ui_language::valve_open().to_string())?;
    let after_open = &tail[open_brace + 1..];
    let close_brace = after_open
        .find('}')
        .ok_or_else(|| crate::ui_language::valve_close().to_string())?;
    let block = &after_open[..close_brace];

    let mut file_val = String::new();
    let mut sha2_val = String::new();
    for line in block.lines() {
        let mut tokens = Vec::new();
        let mut rem = line.trim();
        while let Some(q1) = rem.find('"') {
            let after_q1 = &rem[q1 + 1..];
            let Some(q2) = after_q1.find('"') else {
                break;
            };
            tokens.push(&after_q1[..q2]);
            rem = &after_q1[q2 + 1..];
        }
        if tokens.len() >= 2 {
            match tokens[0] {
                "file" => file_val = tokens[1].trim().to_string(),
                "sha2" => sha2_val = tokens[1].trim().to_ascii_lowercase(),
                _ => {}
            }
        }
    }

    let valid_file = file_val.starts_with("bins_win32.zip.")
        && file_val.len() == "bins_win32.zip.".len() + 40
        && file_val["bins_win32.zip.".len()..]
            .chars()
            .all(|c| c.is_ascii_hexdigit());
    if !valid_file {
        return Err(crate::ui_language::driver_name().into());
    }
    let valid_sha2 = sha2_val.len() == 64 && sha2_val.chars().all(|c| c.is_ascii_hexdigit());
    if !valid_sha2 {
        return Err(crate::ui_language::driver_digest().into());
    }
    Ok((file_val, sha2_val))
}

/// Finds the byte offset of an embedded PKZip archive inside a PE self-extracting archive.
pub fn find_embedded_pkzip_offset(pe_bytes: &[u8]) -> Option<usize> {
    if pe_bytes.len() < 34 {
        return None;
    }
    for i in 0..=(pe_bytes.len() - 34) {
        if pe_bytes[i] == 0x50
            && pe_bytes[i + 1] == 0x4B
            && pe_bytes[i + 2] == 0x03
            && pe_bytes[i + 3] == 0x04
        {
            let version_needed = u16::from_le_bytes([pe_bytes[i + 4], pe_bytes[i + 5]]);
            let method = u16::from_le_bytes([pe_bytes[i + 8], pe_bytes[i + 9]]);
            let name_len = u16::from_le_bytes([pe_bytes[i + 26], pe_bytes[i + 27]]) as usize;
            if (10..=63).contains(&version_needed)
                && (method == 0 || method == 8)
                && (1..=256).contains(&name_len)
                && i + 30 + name_len <= pe_bytes.len()
            {
                return Some(i);
            }
        }
    }
    None
}

pub async fn query_host_audio_driver_status(host_ipc: &HostIpcClient) -> HostAudioDriverStatus {
    let diagnostics = host_ipc
        .call_raw_ipc("host.get_diagnostics", json!({}))
        .await
        .unwrap_or_default();
    audio_status_from_diagnostics(&diagnostics).await
}

/// Bootstrap already has the complete diagnostics snapshot. Do not make a
/// second host request or enumerate audio endpoints twice.
pub(crate) async fn audio_status_from_diagnostics(
    diag: &serde_json::Value,
) -> HostAudioDriverStatus {
    if let Some(supported) = diag.get("audio_supported_os").and_then(|v| v.as_bool()) {
        let phys = diag
            .get("audio_physical_render_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let installed = diag
            .get("audio_virtual_sink_installed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let name = diag
            .get("audio_virtual_sink_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        return HostAudioDriverStatus {
            supported_os: supported,
            physical_render_count: phys,
            virtual_sink_installed: installed,
            virtual_sink_name: name,
        };
    }
    fallback_os_audio_probe().await
}

#[cfg(not(target_os = "windows"))]
async fn fallback_os_audio_probe() -> HostAudioDriverStatus {
    HostAudioDriverStatus {
        supported_os: false,
        physical_render_count: 1,
        virtual_sink_installed: false,
        virtual_sink_name: String::new(),
    }
}

#[cfg(target_os = "windows")]
fn resolve_powershell_64_exe() -> std::path::PathBuf {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let sysnative = std::path::Path::new(&sys_root)
        .join("Sysnative")
        .join("WindowsPowerShell\\v1.0\\powershell.exe");
    if sysnative.is_file() {
        return sysnative;
    }
    std::path::Path::new(&sys_root)
        .join("System32")
        .join("WindowsPowerShell\\v1.0\\powershell.exe")
}

#[cfg(target_os = "windows")]
async fn fallback_os_audio_probe() -> HostAudioDriverStatus {
    tokio::task::spawn_blocking(|| {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("pnputil.exe")
            .args(["/enum-devices", "/class", "Media", "/connected"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let mut sink_name = String::new();
        if let Ok(res) = out {
            let text = String::from_utf8_lossy(&res.stdout).to_ascii_lowercase();
            if text.contains("steamstreamingspeakers") || text.contains("steam streaming speakers")
            {
                sink_name = "Steam Streaming Speakers".into();
            } else if text.contains("vb-audio") || text.contains("vbvirtualaudio") {
                sink_name = "VB-Audio Virtual Cable".into();
            }
        }
        HostAudioDriverStatus {
            supported_os: true,
            physical_render_count: 1,
            virtual_sink_installed: !sink_name.is_empty(),
            virtual_sink_name: sink_name,
        }
    })
    .await
    .unwrap_or(HostAudioDriverStatus {
        supported_os: true,
        physical_render_count: 1,
        virtual_sink_installed: false,
        virtual_sink_name: String::new(),
    })
}

pub async fn install_valve_virtual_audio_driver(
    confirmed: bool,
    host_ipc: &HostIpcClient,
) -> Result<HostAudioDriverInstallResult, String> {
    if !confirmed {
        return Err(crate::ui_language::driver_consent().into());
    }
    install_valve_driver_platform(host_ipc).await
}

#[cfg(not(target_os = "windows"))]
async fn install_valve_driver_platform(
    host_ipc: &HostIpcClient,
) -> Result<HostAudioDriverInstallResult, String> {
    let _ = host_ipc;
    Err(crate::ui_language::driver_platform().into())
}

#[cfg(target_os = "windows")]
async fn install_valve_driver_platform(
    host_ipc: &HostIpcClient,
) -> Result<HostAudioDriverInstallResult, String> {
    let current = query_host_audio_driver_status(host_ipc).await;
    if current.virtual_sink_installed {
        return Ok(HostAudioDriverInstallResult {
            ok: true,
            message: crate::ui_language::driver_detected(&current.virtual_sink_name),
            status: current,
        });
    }

    let step_msg = tokio::task::spawn_blocking(|| {
        let nefcon_hint = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("drivers\\sudovda\\nefconc.exe")))
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        run_windows_valve_cdn_install(&nefcon_hint)
    })
    .await
    .map_err(|e| crate::ui_language::driver_stopped(&e))??;

    // Allow AudioEndpointBuilder to finish publishing the newly registered endpoint.
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    let updated = query_host_audio_driver_status(host_ipc).await;
    if !updated.virtual_sink_installed {
        return Err(crate::ui_language::driver_pending().into());
    }
    Ok(HostAudioDriverInstallResult {
        ok: true,
        status: updated,
        message: step_msg,
    })
}

#[cfg(target_os = "windows")]
fn run_windows_valve_cdn_install(nefcon_path: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let ps64 = resolve_powershell_64_exe();
    let unique = format!(
        "vvremote-valve-audio-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let work_dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&work_dir).map_err(|e| crate::ui_language::driver_workdir(&e))?;

    let cleanup = || {
        let _ = std::fs::remove_dir_all(&work_dir);
    };

    // Step 1: Fetch official Valve manifest unless local Steam driver files already exist on disk.
    let local_steam_dir = std::env::var("CommonProgramFiles(x86)")
        .ok()
        .map(|p| std::path::PathBuf::from(p).join("Steam\\drivers\\Windows10\\x64"))
        .filter(|d| {
            d.join("SteamStreamingSpeakers.inf").is_file()
                && d.join("steamstreamingspeakers.cat").is_file()
                && d.join("SteamStreamingSpeakers.sys").is_file()
        });

    let (zip_file, zip_sha256) = if local_steam_dir.is_some() {
        (String::new(), String::new())
    } else {
        let fetch_manifest_script = format!(
            "$ErrorActionPreference='Stop'; \
             [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; \
             try {{ (Invoke-WebRequest -Uri '{VALVE_CDN_PRIMARY_BASE}/steam_client_win32' -UseBasicParsing -TimeoutSec 20).Content }} \
             catch {{ (Invoke-WebRequest -Uri '{VALVE_CDN_FALLBACK_BASE}/steam_client_win32' -UseBasicParsing -TimeoutSec 20).Content }}"
        );
        let manifest_out = std::process::Command::new(&ps64)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &fetch_manifest_script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| {
                cleanup();
                crate::ui_language::valve_unreachable(&e)
            })?;
        if !manifest_out.status.success() {
            cleanup();
            return Err(crate::ui_language::valve_offline().into());
        }
        let manifest_text = String::from_utf8_lossy(&manifest_out.stdout);
        match parse_valve_bins_win32_manifest(&manifest_text) {
            Ok(pair) => pair,
            Err(e) => {
                cleanup();
                return Err(e);
            }
        }
    };

    // Step 2: Download (if needed), verify SHA-256 + Microsoft WHQL signature, install via UAC DiInstallDriverW,
    // and preserve the user's current everyday default physical speaker.
    let ps_script_path = work_dir.join("stage_and_install.ps1");
    let driver_dir = work_dir.join("driver");
    let script_body = r#"
param(
  [string]$WorkDir,
  [string]$DriverDir,
  [string]$LocalSteamDir,
  [string]$CdnPrimary,
  [string]$CdnFallback,
  [string]$ZipFile,
  [string]$ExpectedSha256,
  [string]$NefconPath
)
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
New-Item -ItemType Directory -Force -Path $DriverDir | Out-Null

if ($LocalSteamDir -and (Test-Path -LiteralPath $LocalSteamDir)) {
  foreach ($f in @('SteamStreamingSpeakers.inf','steamstreamingspeakers.cat','SteamStreamingSpeakers.sys')) {
    Copy-Item -LiteralPath (Join-Path $LocalSteamDir $f) -Destination (Join-Path $DriverDir $f) -Force
  }
} else {
  $zipPath = Join-Path $WorkDir 'bins_win32.zip'
  try {
    Invoke-WebRequest -Uri "$CdnPrimary/$ZipFile" -OutFile $zipPath -UseBasicParsing -TimeoutSec 180
  } catch {
    Invoke-WebRequest -Uri "$CdnFallback/$ZipFile" -OutFile $zipPath -UseBasicParsing -TimeoutSec 180
  }
  $actualHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actualHash -cne $ExpectedSha256) {
    throw "SHA256_MISMATCH:$actualHash"
  }
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $outer = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
  try {
    $drvEntry = $outer.Entries | Where-Object { ($_.FullName -replace '\\','/') -ieq 'bin/drivers.exe' } | Select-Object -First 1
    if ($null -eq $drvEntry) { throw 'MISSING_DRIVERS_EXE' }
    $drvExe = Join-Path $WorkDir 'drivers.exe'
    [System.IO.Compression.ZipFileExtensions]::ExtractToFile($drvEntry, $drvExe, $true)
  } finally {
    $outer.Dispose()
  }

  $raw = [System.IO.File]::ReadAllBytes($drvExe)
  $pkOffset = -1
  for ($i = 0; $i -lt ($raw.Length - 34); $i++) {
    if ($raw[$i] -eq 0x50 -and $raw[$i+1] -eq 0x4B -and $raw[$i+2] -eq 0x03 -and $raw[$i+3] -eq 0x04) {
      $ver = [BitConverter]::ToUInt16($raw, $i + 4)
      $method = [BitConverter]::ToUInt16($raw, $i + 8)
      $nameLen = [BitConverter]::ToUInt16($raw, $i + 26)
      if ($ver -ge 10 -and $ver -le 63 -and ($method -eq 0 -or $method -eq 8) -and $nameLen -ge 1 -and $nameLen -le 256) {
        $pkOffset = $i
        break
      }
    }
  }
  if ($pkOffset -lt 0) { throw 'MISSING_INNER_PKZIP' }
  $innerZip = Join-Path $WorkDir 'inner_drivers.zip'
  $fs = [System.IO.File]::Create($innerZip)
  try { $fs.Write($raw, $pkOffset, $raw.Length - $pkOffset) } finally { $fs.Close() }

  $inner = [System.IO.Compression.ZipFile]::OpenRead($innerZip)
  try {
    foreach ($e in $inner.Entries) {
      $norm = $e.FullName -replace '\\','/'
      if ($norm -imatch '^drivers/Windows10/x64/(SteamStreamingSpeakers\.inf|SteamStreamingSpeakers\.sys|steamstreamingspeakers\.cat)$') {
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($e, (Join-Path $DriverDir $e.Name), $true)
      }
    }
  } finally {
    $inner.Dispose()
  }
}

$infPath = Join-Path $DriverDir 'SteamStreamingSpeakers.inf'
$catPath = Join-Path $DriverDir 'steamstreamingspeakers.cat'
$sysPath = Join-Path $DriverDir 'SteamStreamingSpeakers.sys'
foreach ($req in @($infPath, $catPath, $sysPath)) {
  if (-not (Test-Path -LiteralPath $req -PathType Leaf)) { throw 'INCOMPLETE_DRIVER_FILES' }
}

$infContent = Get-Content -LiteralPath $infPath -Raw
if ($infContent -notmatch 'ROOT\\SteamStreamingSpeakers') { throw 'INVALID_INF_HWID' }

foreach ($signedFile in @($catPath, $sysPath)) {
  $sig = Get-AuthenticodeSignature -LiteralPath $signedFile -ErrorAction Stop
  if ($sig.Status -ne 'Valid' -or $null -eq $sig.SignerCertificate -or
      $sig.SignerCertificate.Subject -notlike 'CN=Microsoft Windows Hardware Compatibility Publisher*') {
    throw 'WHQL_SIGNATURE_REJECTED'
  }
}

$elevScript = Join-Path $WorkDir 'elevated_install.ps1'
$resultFile = Join-Path $WorkDir 'install_result.txt'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDevEnumCom {}
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumeratorCom {
  int EnumAudioEndpoints(int dataFlow, uint dwStateMask, out IMMDeviceCollectionCom ppDevices);
  int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDeviceCom ppEndpoint);
}
[Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceCollectionCom {
  int GetCount(out uint pcDevices);
  int Item(uint nDevice, out IMMDeviceCom ppDevice);
}
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceCom {
  int Activate(ref Guid iid, uint dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
  int OpenPropertyStore(uint stgmAccess, IntPtr ppProperties);
  int GetId([MarshalAs(UnmanagedType.LPWStr)] out string ppstrId);
  int GetState(out uint pdwState);
}
[ComImport, Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9")] class PolicyConfigCom {}
[Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPolicyConfigCom {
  int Unused0(); int Unused1(); int Unused2(); int Unused3(); int Unused4();
  int Unused5(); int Unused6(); int Unused7(); int Unused8(); int Unused9();
  int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string wszDeviceId, int role);
  int SetEndpointVisibility([MarshalAs(UnmanagedType.LPWStr)] string wszDeviceId, int bVisible);
}
public static class VibeAudioGuard {
  public static string[] SnapshotDefaultRenderIds() {
    var ids = new string[3];
    try {
      var en = (IMMDeviceEnumeratorCom)(new MMDevEnumCom());
      for (int r = 0; r < 3; r++) {
        IMMDeviceCom dev;
        if (en.GetDefaultAudioEndpoint(0, r, out dev) == 0 && dev != null) {
          string id;
          if (dev.GetId(out id) == 0) ids[r] = id;
        }
      }
    } catch {}
    return ids;
  }
  public static void RestoreDefaultRenderIdsIfPresent(string[] savedIds) {
    if (savedIds == null) return;
    try {
      var pol = (IPolicyConfigCom)(new PolicyConfigCom());
      for (int r = 0; r < 3 && r < savedIds.Length; r++) {
        if (!string.IsNullOrEmpty(savedIds[r])) {
          pol.SetDefaultEndpoint(savedIds[r], r);
        }
      }
    } catch {}
  }
}
'@
$savedDefaults = [VibeAudioGuard]::SnapshotDefaultRenderIds()
$hadPhysicalDefault = ($null -ne $savedDefaults) -and (-not [string]::IsNullOrEmpty($savedDefaults[0]))

$elevCode = @"
`$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class VibeNewDev {
  [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  public static extern bool DiInstallDriverW(IntPtr hwndParent, string FullInfPath, uint Flags, out bool NeedReboot);
}
'@
try {
  `$reboot = `$false
  `$ok = [VibeNewDev]::DiInstallDriverW([IntPtr]::Zero, '$($infPath.Replace("'","''"))', 0, [ref]`$reboot)
  `$err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
  `$check = & pnputil.exe /enum-devices /class Media /connected 2>`$null | Out-String
  if ((-not `$ok -or `$check -notmatch 'SteamStreamingSpeakers') -and '$($NefconPath.Replace("'","''"))' -ne '' -and (Test-Path -LiteralPath '$($NefconPath.Replace("'","''"))')) {
    & '$($NefconPath.Replace("'","''"))' --create-device-node --class-name Media --class-guid "{4d36e96c-e325-11ce-bfc1-08002be10318}" --hardware-id "ROOT\SteamStreamingSpeakers" | Out-Null
    `$ok = [VibeNewDev]::DiInstallDriverW([IntPtr]::Zero, '$($infPath.Replace("'","''"))', 2, [ref]`$reboot)
    `$err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
  }
  if (`$ok) {
    Set-Content -LiteralPath '$($resultFile.Replace("'","''"))' -Value 'OK' -Encoding UTF8
    exit 0
  }
  Set-Content -LiteralPath '$($resultFile.Replace("'","''"))' -Value ("ERR:" + `$err) -Encoding UTF8
  exit 1
} catch {
  Set-Content -LiteralPath '$($resultFile.Replace("'","''"))' -Value ("EX:" + `$_.Exception.Message) -Encoding UTF8
  exit 1
}
"@
Set-Content -LiteralPath $elevScript -Value $elevCode -Encoding UTF8

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
$isAdmin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$psExe = (Get-Process -Id $PID).Path
if ($isAdmin) {
  & $psExe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $elevScript
} else {
  try {
    $p = Start-Process -FilePath $psExe -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList @(
      '-NoLogo','-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',$elevScript
    )
  } catch {
    throw 'UAC_CANCELLED'
  }
}

if (-not (Test-Path -LiteralPath $resultFile)) { throw 'UAC_CANCELLED' }
$resText = (Get-Content -LiteralPath $resultFile -Raw).Trim()
if ($resText -ne 'OK') { throw $resText }
if ($hadPhysicalDefault) {
  for ($attempt = 0; $attempt -lt 5; $attempt++) {
    Start-Sleep -Milliseconds 300
    [VibeAudioGuard]::RestoreDefaultRenderIdsIfPresent($savedDefaults)
  }
}
Write-Output 'INSTALLED_OK'
"#;

    if let Err(e) = std::fs::write(&ps_script_path, script_body) {
        cleanup();
        return Err(crate::ui_language::driver_write(&e));
    }

    let local_steam_arg = local_steam_dir
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let run_out = std::process::Command::new(&ps64)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &ps_script_path.to_string_lossy(),
            "-WorkDir",
            &work_dir.to_string_lossy(),
            "-DriverDir",
            &driver_dir.to_string_lossy(),
            "-LocalSteamDir",
            &local_steam_arg,
            "-CdnPrimary",
            VALVE_CDN_PRIMARY_BASE,
            "-CdnFallback",
            VALVE_CDN_FALLBACK_BASE,
            "-ZipFile",
            &zip_file,
            "-ExpectedSha256",
            &zip_sha256,
            "-NefconPath",
            nefcon_path,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    cleanup();

    let out = run_out.map_err(|e| crate::ui_language::driver_start(&e))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.success() && stdout.contains("INSTALLED_OK") {
        return Ok(crate::ui_language::driver_ready().into());
    }
    if stderr.contains("UAC_CANCELLED") || stderr.contains("ERR:1223") {
        return Err(crate::ui_language::driver_cancelled().into());
    }
    if stderr.contains("SHA256_MISMATCH") {
        return Err(crate::ui_language::driver_mismatch().into());
    }
    if stderr.contains("WHQL_SIGNATURE_REJECTED") {
        return Err(crate::ui_language::driver_unsigned().into());
    }
    let detail = stderr
        .lines()
        .next()
        .unwrap_or(crate::ui_language::unknown_error())
        .trim();
    Err(crate::ui_language::driver_incomplete(&detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_official_valve_manifest_and_rejects_tampering() {
        let sample = r#"
"win32"
{
    "bins_misc_win32"
    {
        "file" "bins_misc_win32.zip.cf75dad8eda3f4e85585749c82825240e4922156"
        "size" "16502790"
        "sha2" "2c19b6407c1ea23351421642de14e6ab92024b160d05436e6e691978d4b11a78"
    }
    "bins_win32"
    {
        "file"      "bins_win32.zip.23e34a6d4b10596a44561a5100dac5585d2517da"
        "size"      "59544006"
        "sha2"      "A1B2C3D4E5F60718293A4B5C6D7E8F90A1B2C3D4E5F60718293A4B5C6D7E8F90"
    }
}
"#;
        let (file, sha2) = parse_valve_bins_win32_manifest(sample).expect("valid Valve manifest");
        assert_eq!(
            file,
            "bins_win32.zip.23e34a6d4b10596a44561a5100dac5585d2517da"
        );
        assert_eq!(
            sha2,
            "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"
        );

        let bad_path = sample.replace(
            "bins_win32.zip.23e34a6d4b10596a44561a5100dac5585d2517da",
            "../evil.zip.23e34a6d4b10596a44561a5100dac5585d2517da",
        );
        assert!(parse_valve_bins_win32_manifest(&bad_path).is_err());

        let bad_sha = sample.replace(
            "A1B2C3D4E5F60718293A4B5C6D7E8F90A1B2C3D4E5F60718293A4B5C6D7E8F90",
            "short_hash",
        );
        assert!(parse_valve_bins_win32_manifest(&bad_sha).is_err());
    }

    #[test]
    fn locates_embedded_pkzip_header_and_enforces_explicit_user_confirmation() {
        let mut fake_pe = vec![0x4D, 0x5A, 0x90, 0x00, 0x00, 0x00];
        fake_pe.resize(128, 0);
        // Append minimal PKZip local file header for "drivers/a.inf"
        fake_pe.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
        fake_pe.extend_from_slice(&20u16.to_le_bytes()); // version needed
        fake_pe.extend_from_slice(&0u16.to_le_bytes()); // flags
        fake_pe.extend_from_slice(&8u16.to_le_bytes()); // deflate
        fake_pe.extend_from_slice(&[0u8; 16]); // time/crc/sizes
        let name = b"drivers/Windows10/x64/SteamStreamingSpeakers.inf";
        fake_pe.extend_from_slice(&(name.len() as u16).to_le_bytes());
        fake_pe.extend_from_slice(&0u16.to_le_bytes()); // extra len
        fake_pe.extend_from_slice(name);
        assert_eq!(find_embedded_pkzip_offset(&fake_pe), Some(128));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let ipc = HostIpcClient::new("/nonexistent/test.sock");
        let unconfirmed = rt.block_on(install_valve_virtual_audio_driver(false, &ipc));
        assert!(unconfirmed.is_err());
    }
}

#[tokio::test]
async fn audio_status_uses_the_host_snapshot_without_an_os_probe() {
    let audio = audio_status_from_diagnostics(&json!({
        "audio_supported_os": true,
        "audio_physical_render_count": 3,
        "audio_virtual_sink_installed": true,
        "audio_virtual_sink_name": "sample"
    }))
    .await;
    assert_eq!(audio.physical_render_count, 3);
    assert!(audio.supported_os && audio.virtual_sink_installed);
    assert_eq!(audio.virtual_sink_name, "sample");
}
