; Notify the existing host before the service stop. Never start an outgoing
; user installation as an elevated process to deliver an update message.
!macro VIBE_NOTIFY_UPGRADE
  Push $0
  Push $1
  System::Call 'kernel32::WTSGetActiveConsoleSessionId() i.r0'
  System::Call 'kernel32::OpenEventW(i 2, i 0, w "Global\VVRemoteHostUpdate_s$0") p.r1'
  ${If} $1 <> 0
    System::Call 'kernel32::SetEvent(p r1)'
    System::Call 'kernel32::CloseHandle(p r1)'
    Sleep 450
  ${EndIf}
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro VIBE_NOTIFY_UPGRADE
  Push $0
  nsExec::ExecToLog 'sc.exe stop VVRemoteHostService'
  Pop $0
  nsExec::ExecToLog 'taskkill /F /IM vv-host-daemon.exe /T'
  Pop $0
  nsExec::ExecToLog 'taskkill /F /IM vv-stage-worker.exe /T'
  Pop $0
  nsExec::ExecToLog 'taskkill /F /IM vv-remote.exe /T'
  Pop $0
  nsExec::ExecToLog 'taskkill /F /IM VVRemote.exe /T'
  Pop $0
  Sleep 300
  Pop $0
!macroend

!macro VV_REFRESH_SHORTCUT LinkFile
  ; Preserve the shortcut target, app ID and arguments across an update.
  Push $0
  Push $1
  Push $2
  Push $3
  !insertmacro IsShortcutTarget "${LinkFile}" "$INSTDIR\${MAINBINARYNAME}.exe"
  Pop $3
  ${If} $3 = 1
    !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
    ${If} $0 P<> 0
      ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
      ${If} $1 P<> 0
        Push "${LinkFile}"
        ${IPersistFile::Load} $1 '(s, ${STGM_READWRITE}).r2'
        ${If} $2 = 0
          Push "$INSTDIR\VVRemote.ico"
          ${IShellLink::SetIconLocation} $0 '(s,0).r2'
          ${If} $2 = 0
            Push "${LinkFile}"
            ${IPersistFile::Save} $1 '(s,1)'
            System::Call 'shell32::SHChangeNotify(i 0x2000, i 0x2005, w "${LinkFile}", p 0)'
          ${EndIf}
        ${EndIf}
        ${IUnknown::Release} $1 ""
      ${EndIf}
      ${IUnknown::Release} $0 ""
    ${EndIf}
  ${EndIf}
  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro VV_REFRESH_SHORTCUT "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  !insertmacro VV_REFRESH_SHORTCUT "$DESKTOP\${PRODUCTNAME}.lnk"
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\VVRemote.ico"
  Push $0
  Push $1
  Push $2
  StrCpy $2 "0"
  IfFileExists "$INSTDIR\vv-remote.exe" _vd_post_has_cli 0
  StrCpy $1 '"$INSTDIR\VVRemote.exe" --autostart'
  Goto _vd_post_write_run
_vd_post_has_cli:
  StrCpy $1 '"$INSTDIR\vv-remote.exe" --autostart'
_vd_post_write_run:
  ClearErrors
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "VVRemote" "$1"
  IfErrors 0 _vd_post_hklm_ok
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "VVRemote" "$1"
  Goto _vd_post_reg_done
_vd_post_hklm_ok:
  StrCpy $2 "1"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "VVRemote"
_vd_post_reg_done:
  ; Install MIT-licensed SudoVDA virtual display adapter when elevated (64-bit PowerShell required for DISM/PnP).
  StrCmp $2 "1" 0 _vd_skip_sudovda
  IfFileExists "$INSTDIR\drivers\sudovda\install.ps1" 0 _vd_skip_sudovda
  StrCpy $1 "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"
  IfFileExists "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" 0 +2
  StrCpy $1 "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
  nsExec::ExecToLog '"$1" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\drivers\sudovda\install.ps1" -InstallerBestEffort'
  Pop $0
_vd_skip_sudovda:
  ; Only register the LocalSystem Session-0 service when installed outside a private per-user AppData folder.
  nsExec::ExecToStack 'cmd.exe /C echo "$INSTDIR" | findstr /I "\\AppData\\" >nul && exit 1 || exit 0'
  Pop $0
  Pop $1
  StrCmp $0 "0" 0 _vd_skip_svc
  nsExec::ExecToLog 'sc.exe create VVRemoteHostService binPath= "\"$INSTDIR\vv-host-daemon.exe\" --service" start= auto DisplayName= "VV远程 被控服务"'
  Pop $0
  nsExec::ExecToLog 'sc.exe config VVRemoteHostService binPath= "\"$INSTDIR\vv-host-daemon.exe\" --service" start= auto DisplayName= "VV远程 被控服务"'
  Pop $0
  nsExec::ExecToLog 'sc.exe failure VVRemoteHostService reset= 60 actions= restart/3000/restart/5000/restart/10000'
  Pop $0
  nsExec::ExecToLog 'sc.exe start VVRemoteHostService'
  Pop $0
_vd_skip_svc:
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode == 1
    !insertmacro VIBE_NOTIFY_UPGRADE
  ${EndIf}
  Push $0
  nsExec::ExecToLog 'sc.exe stop VVRemoteHostService'
  Pop $0
  nsExec::ExecToLog 'sc.exe delete VVRemoteHostService'
  Pop $0
  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "VVRemote"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "VVRemote"
  DeleteRegKey HKCU "Software\VVRemote"
  nsExec::ExecToLog 'taskkill /F /IM vv-host-daemon.exe /T'
  Pop $0
  nsExec::ExecToLog 'taskkill /F /IM vv-stage-worker.exe /T'
  Pop $0
  nsExec::ExecToLog 'taskkill /F /IM vv-remote.exe /T'
  Pop $0
  nsExec::ExecToLog 'taskkill /F /IM VVRemote.exe /T'
  Pop $0
  Sleep 300
  Pop $0
!macroend
