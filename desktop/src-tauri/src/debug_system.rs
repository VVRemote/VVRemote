//! Bounded end-of-capture Windows diagnostics. Only structured counters and
//! fixed component names leave the collector. Never export raw event text.

use serde_json::{Value, json};

#[cfg(not(windows))]
pub(crate) fn collect(_: u64, _: u64) -> Value {
    json!({"status": "unsupported"})
}

#[cfg(windows)]
pub(crate) fn collect(started_ms: u64, ended_ms: u64) -> Value {
    if started_ms > ended_ms {
        return json!({"status":"invalid_window"});
    }
    match windows::read(started_ms, ended_ms) {
        Ok(bytes) => sanitize(&bytes, started_ms, ended_ms),
        Err(reason) => json!({"status":reason}),
    }
}

#[cfg(windows)]
mod windows {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    // Resolve the OS component directly, independent of PATH or the working directory.
    fn shell() -> Option<PathBuf> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        }
        let mut buffer = [0u16; 512];
        // SAFETY: buffer holds the indicated number of writable UTF-16 code units.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if len == 0 || len >= buffer.len() {
            return None;
        }
        let system = PathBuf::from(String::from_utf16(&buffer[..len]).ok()?);
        Some(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
    }

    pub(super) fn read(start: u64, end: u64) -> Result<Vec<u8>, &'static str> {
        let shell = shell().ok_or("unavailable")?;
        let directory = shell.parent().ok_or("unavailable")?;
        let mut child = Command::new(&shell)
            .current_dir(directory)
            .env("PSModulePath", directory.join("Modules"))
            .env("VV_CAPTURE_START", start.to_string())
            .env("VV_CAPTURE_END", end.to_string())
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                SCRIPT,
            ])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| "unavailable")?;
        let (send, recv) = mpsc::sync_channel(1);
        let stdout = child.stdout.take().expect("piped diagnostic output");
        let reader = std::thread::Builder::new().spawn(move || {
            let mut bytes = Vec::new();
            let result = stdout
                .take(super::MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes);
            let _ = send.send(result);
        });
        let result = if reader.is_err() {
            Err("unavailable")
        } else {
            match recv.recv_timeout(Duration::from_secs(8)) {
                Ok(Ok(bytes)) => Ok(bytes),
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => Err("read_error"),
                Err(mpsc::RecvTimeoutError::Timeout) => Err("timeout"),
            }
        };
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
        }
        let _ = child.wait();
        result
    }

    // Only numeric times are passed as data. Limit each event provider before
    // processing its properties. WER may reference private paths even in the
    // same event as a useful exception code, so select fields inside the child.
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$start = [DateTimeOffset]::FromUnixTimeMilliseconds([long]$env:VV_CAPTURE_START).LocalDateTime
$end = [DateTimeOffset]::FromUnixTimeMilliseconds([long]$env:VV_CAPTURE_END).LocalDateTime
$result = @{ drivers_ok=$false; engines_ok=$false; drivers=@(); engines=@(); events=@(); sources=@{} }
try {
    $os = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $result.build = [int]$os.CurrentBuildNumber
    $result.revision = [int]$os.UBR
} catch {}
try {
    $cards = Get-CimInstance -ClassName Win32_VideoController -Property Name,DriverVersion,ConfigManagerErrorCode,PNPDeviceID -OperationTimeoutSec 2
    foreach ($card in ($cards | Select-Object -First 32)) {
        $kind = 'display'
        $vendor = $null
        $device = $null
        if ($card.PNPDeviceID -match '^PCI\\VEN_([0-9a-f]{4})&DEV_([0-9a-f]{4})') {
            $vendor = [Convert]::ToUInt16($Matches[1],16)
            $device = [Convert]::ToUInt16($Matches[2],16)
            $kind = 'gpu'
        } elseif ($card.Name -match 'SudoMaker|SudoVDA') { $kind = 'sudovda' }
        elseif ($card.Name -match 'Sunshine') { $kind = 'sunshine' }
        $result.drivers += @{ kind=$kind; vendor_id=$vendor; device_id=$device; version=$card.DriverVersion; problem=$card.ConfigManagerErrorCode }
    }
    $result.drivers_ok = $true
} catch {}
function Read-Events($key,$log,$provider,$ids) {
    $result.sources[$key] = 'unavailable'
    try {
        $filter = @{ LogName=$log; ProviderName=$provider; Id=$ids; StartTime=$start; EndTime=$end }
        $events = @(Get-WinEvent -FilterHashtable $filter -MaxEvents 65)
        $result.sources[$key] = if ($events.Count -gt 64) { 'truncated' } else { 'ok' }
    } catch {
        if ($_.FullyQualifiedErrorId -like 'NoMatchingEventsFound*') { $result.sources[$key]='ok' }
        return
    }
    foreach ($event in ($events | Select-Object -First 64)) {
        try {
            $xml = [xml]$event.ToXml()
            $fields = @{}
            foreach ($field in $xml.Event.EventData.Data) {
                if ($field.Name) { $fields[$field.Name] = [string]$field.InnerText }
            }
            $values = @($event.Properties | ForEach-Object { [string]$_.Value })
            $component = $null
            $type = $null
            $code = $null
            if ($key -eq 'display') { $component='display' }
            elseif ($key -eq 'pnp' -or $key -eq 'umdf') {
                if ($values -match 'SudoVDA|SudoMaker|SMKD1CE') { $component='sudovda' }
                elseif ($values -match '^ROOT\\DISPLAY\\') { $component='display' }
            } else {
                $component = $values -match '^(vv-host-daemon\.exe|vv-stage-worker\.exe|vv-desktop\.exe|dwm\.exe|sudovda\.dll|wudfhost\.exe)$' | Select-Object -First 1
                if ($values -contains 'sudovda.dll') { $component='sudovda' }
                if ($fields.EventName -in @('APPCRASH','BEX64','WUDFUnhandledException','RADAR_PRE_LEAK_64','WUDFHostProblem')) {
                    $type = $fields.EventName
                }
                $code = $fields.ExceptionCode
                if ($key -eq 'wer') {
                    if ($component -eq 'sudovda') { $code=$fields.P3 }
                    elseif ($type -eq 'APPCRASH') { $code=$fields.P7 }
                    elseif ($type -eq 'BEX64') { $code=$fields.P8 }
                }
            }
            if (!$component) { continue }
            $number = $null
            if ($code -match '^(?:0x)?([0-9a-f]{8})$') { $number=[Convert]::ToUInt32($Matches[1],16) }
            $result.events += @{ source=$key; id=$event.Id; component=$component.ToLowerInvariant(); type=$type; code=$number; time_ms=([DateTimeOffset]$event.TimeCreated).ToUnixTimeMilliseconds() }
        } catch { $result.sources[$key]='partial' }
    }
}
Read-Events 'umdf' 'System' 'Microsoft-Windows-DriverFrameworks-UserMode' @(10111,10120)
Read-Events 'wer' 'Application' 'Windows Error Reporting' @(1001)
Read-Events 'app' 'Application' 'Application Error' @(1000)
Read-Events 'display' 'System' 'Display' @(4101)
Read-Events 'pnp' 'Microsoft-Windows-Kernel-PnP/Configuration' 'Microsoft-Windows-Kernel-PnP' @(400,410,411,420,442)
try {
    $owners = @{}
    foreach ($proc in (Get-Process -Name dwm,vv-host-daemon,vv-stage-worker -ErrorAction SilentlyContinue)) {
        $owners[[string]$proc.Id] = $proc.ProcessName.ToLowerInvariant()
    }
    $peak = @{}
    $counters = Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -Property Name,UtilizationPercentage -OperationTimeoutSec 2
    foreach ($counter in $counters) {
        if ($counter.Name -notmatch '^pid_(\d+)_.*_engtype_(3d|videoencode|videodecode|videoprocessing|copy)$') { continue }
        $owner = $owners[$Matches[1]]
        if (!$owner) { continue }
        $engine = $Matches[2].ToLowerInvariant()
        $key = $owner + ':' + $engine
        $pct = [int]$counter.UtilizationPercentage
        if (!$peak.ContainsKey($key) -or $peak[$key].pct -lt $pct) {
            $peak[$key] = @{owner=$owner; engine=$engine; pct=$pct}
        }
    }
    $result.engines = @($peak.Values)
    $result.engines_ok = $true
} catch {}
[Console]::WriteLine(($result | ConvertTo-Json -Depth 5 -Compress))
"#;
}

#[cfg(any(windows, test))]
const MAX_BYTES: usize = 96 * 1024;

#[cfg(any(windows, test))]
fn sanitize(bytes: &[u8], start: u64, end: u64) -> Value {
    if bytes.len() > MAX_BYTES {
        return json!({"status":"too_large"});
    }
    let Ok(Value::Object(raw)) = serde_json::from_slice::<Value>(bytes) else {
        return json!({"status":"invalid_data"});
    };
    let u32_field = |v: &Value| v.as_u64().and_then(|v| u32::try_from(v).ok());
    let rows = |key: &str| raw.get(key).and_then(Value::as_array).into_iter().flatten();
    let drivers: Vec<_> = rows("drivers")
        .take(32)
        .filter_map(|v| {
            let kind = match v["kind"].as_str()? {
                k @ ("gpu" | "display" | "sudovda" | "sunshine") => k,
                _ => return None,
            };
            let version = v["version"].as_str().filter(|s| {
                s.len() <= 23
                    && s.split('.').count() == 4
                    && s.split('.')
                        .all(|n| n.parse::<u16>().is_ok() && !n.starts_with('+'))
            });
            let word = |key: &str| v[key].as_u64().and_then(|n| u16::try_from(n).ok());
            Some(json!({
                "kind":kind, "vendor_id":word("vendor_id"), "device_id":word("device_id"),
                "driver_version":version, "problem_code":u32_field(&v["problem"])
            }))
        })
        .collect();
    let mut events: Vec<_> = rows("events")
        .take(320)
        .filter_map(|v| {
            let t = v["time_ms"].as_u64()?;
            if !(start..=end).contains(&t) {
                return None;
            }
            let source = v["source"].as_str()?;
            let id = v["id"].as_u64()?;
            if !matches!(
                (source, id),
                ("umdf", 10111 | 10120)
                    | ("app", 1000)
                    | ("wer", 1001)
                    | ("display", 4101)
                    | ("pnp", 400 | 410 | 411 | 420 | 442)
            ) {
                return None;
            }
            let component = match v["component"].as_str()? {
                k @ ("vv-host-daemon.exe" | "vv-stage-worker.exe" | "vv-desktop.exe"
                | "dwm.exe" | "wudfhost.exe" | "display" | "sudovda") => k,
                _ => return None,
            };
            let kind = v["type"].as_str().filter(|v| {
                matches!(
                    *v,
                    "APPCRASH" | "BEX64" | "WUDFUnhandledException" | "RADAR_PRE_LEAK_64" | "WUDFHostProblem"
                )
            });
            let code = u32_field(&v["code"]).map(|n| format!("0x{n:08X}"));
            Some(json!({"offset_ms":t-start, "source":source, "id":id, "component":component, "kind":kind, "exception_code":code}))
        })
        .collect();
    events.sort_by_key(|v| v["offset_ms"].as_u64());
    let engines: Vec<_> = rows("engines")
        .take(15)
        .filter_map(|v| {
            let owner = match v["owner"].as_str()? {
                k @ ("dwm" | "vv-host-daemon" | "vv-stage-worker") => k,
                _ => return None,
            };
            let engine = match v["engine"].as_str()? {
                k @ ("3d" | "videoencode" | "videodecode" | "videoprocessing" | "copy") => k,
                _ => return None,
            };
            let pct = v["pct"].as_u64().filter(|x| *x <= 100)?;
            Some(json!({"owner":owner, "engine":engine, "max_engine_pct":pct}))
        })
        .collect();
    let mut sources = json!({});
    for name in ["umdf", "app", "wer", "display", "pnp"] {
        let status = match raw.get("sources").and_then(|s| s[name].as_str()) {
            Some(k @ ("ok" | "truncated" | "partial")) => k,
            _ => "unavailable",
        };
        sources[name] = json!(status);
    }
    let drivers_ok = raw.get("drivers_ok").and_then(Value::as_bool) == Some(true);
    let engines_ok = raw.get("engines_ok").and_then(Value::as_bool) == Some(true);
    let complete = drivers_ok
        && engines_ok
        && sources
            .as_object()
            .is_some_and(|s| s.values().all(|v| v == "ok"));
    json!({
        "status": if complete { "ok" } else { "partial" },
        "os_build":raw.get("build").and_then(u32_field), "os_revision":raw.get("revision").and_then(u32_field),
        "drivers_available":drivers_ok, "drivers":drivers, "event_sources":sources, "events":events,
        "gpu_counters_available":engines_ok, "gpu_engines_at_export":engines
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_components_in_the_window_survive() {
        let raw = json!({
            "drivers":[{"kind":"gpu", "version":"32.0.123.42","hostname":"private"},
                       {"kind":"sudovda","version":"private","problem":22}],
            "events":[{"source":"umdf","id":10111,"time_ms":23,"component":"sudovda","message":"private"},
                      {"source":"wer","id":1001,"time_ms":18,"component":"sudovda","code":3221225477u32},
                      {"source":"app","id":1000,"time_ms":18,"component":"private"},
                      {"source":"app","id":1000,"time_ms":13,"component":"dwm.exe"},
                      {"source":"app","id":1000,"time_ms":24,"component":"dwm.exe"},
                      {"source":"app","id":10111,"time_ms":18,"component":"dwm.exe"}],
            "engines":[{"owner":"dwm","engine":"3d","pct":23,"id":"private"},
                       {"owner":"private","engine":"3d","pct":100}],
            "sources":{"umdf":"ok","wer":"private","private":"ok"}
        });
        let safe = sanitize(raw.to_string().as_bytes(), 18, 23);
        assert_eq!(safe["events"].as_array().unwrap().len(), 2);
        assert_eq!(safe["events"][0]["exception_code"], "0xC0000005");
        assert_eq!(safe["events"][1]["offset_ms"], 5);
        assert_eq!(safe["drivers"][0]["driver_version"], "32.0.123.42");
        assert_eq!(safe["drivers"][1]["problem_code"], 22);
        assert_eq!(safe["gpu_engines_at_export"].as_array().unwrap().len(), 1);
        assert!(!safe.to_string().contains("private"));
    }

    #[test]
    fn corrupt_or_incomplete_output_is_bounded() {
        assert_eq!(sanitize(b"private", 1, 2)["status"], "invalid_data");
        assert_eq!(
            sanitize(&vec![0; MAX_BYTES + 1], 1, 2)["status"],
            "too_large"
        );
        assert_eq!(sanitize(b"{}", 1, 2)["status"], "partial");
    }
}
