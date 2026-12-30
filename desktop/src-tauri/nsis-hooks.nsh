; Tauri includes this file before declaring its installer variables. Register
; the MUI callbacks here and emit their bodies at the first hook after the
; welcome page, once the variables and installation scope are available.
!define MUI_CUSTOMFUNCTION_GUIINIT VVDetectUpdate
!define MUI_PAGE_CUSTOMFUNCTION_SHOW VVShowUpdate
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE VVContinueUpdate
!define VVSourceDirectory "${__FILEDIR__}"
Var VVUpdatePid
Var VVInPlace
Var VVInteractiveUpdate
Var VVUpdateRestored
Var VVPreviousUserDir
Var VVDriverNotice

!macro VV_UPDATE_FINISH_PAGE
  ; Tauri normally waits on both the completed progress page and the
  ; finish page. Only a confirmed in-place update can skip both.
  !undef MUI_PAGE_CUSTOMFUNCTION_PRE
  !define MUI_PAGE_CUSTOMFUNCTION_PRE VVFinishUpdate

  Function VVFinishUpdate
    ; Keep Tauri's unattended /P and /R behavior. This is a page PRE
    ; callback, where Abort skips the page without aborting installation.
    Call SkipIfPassive
    ${If} $VVInteractiveUpdate == 1
      ${If} $VVUpdateRestored == 1
        ; Use Tauri's normal user launcher, never the elevated installer token.
        Call RunMainBinary
      ${EndIf}
      Abort
    ${EndIf}
  FunctionEnd
!macroend

!macro VV_UPDATE_AUTO_CLOSE
  ; Do not require a visible Next button after a monitor or DPI change.
  ${If} $VVInteractiveUpdate == 1
    SetAutoClose true
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREFINISHPAGE
  !insertmacro VV_UPDATE_FINISH_PAGE
  LangString VVUpdateTitle 2052 "更新 VV远程"
  LangString VVUpdateTitle 1033 "Update VV Remote"
  LangString VVUpdateBody 2052 "更新会保留已配对的设备和设置。$\r$\n$\r$\n更新时会关闭应用并中断当前串流。更新成功后，VV远程 会自动重新打开。$\r$\n$\r$\n安装位置：$INSTDIR"
  LangString VVUpdateBody 1033 "Your paired devices and settings will be kept.$\r$\n$\r$\nUpdating will close VV Remote and end active streams. The app will reopen when the update succeeds.$\r$\n$\r$\nLocation: $INSTDIR"
  LangString VVUpdateButton 2052 "更新(&U)"
  LangString VVUpdateButton 1033 "&Update"
  LangString VVInstallFolder 2052 "安装位置：$INSTDIR"
  LangString VVInstallFolder 1033 "Installation folder: $INSTDIR"
  LangString VVGuardRetry 2052 "无法在更新期间保持黑屏。是否临时关闭隐私保护并重试？$\r$\n$\r$\n选择“是”后，电脑旁的人可能看到桌面。选择“否”将取消更新并保持当前保护。"
  LangString VVGuardRetry 1033 "The screen cannot stay hidden during this update. Temporarily disable privacy protection and retry?$\r$\n$\r$\nAnyone near this computer may see your desktop. Choose No to cancel the update and keep the current protection."
  LangString VVGuardFailed 2052 "无法准备安全更新。已取消安装，现有程序将继续运行。"
  LangString VVGuardFailed 1033 "The update could not be prepared safely. Setup was canceled and the current version is still running."
  LangString VVHostFailed 2052 "无法确认被控服务已恢复。请在电脑上检查 VV远程 和隐私设置，再重新连接。"
  LangString VVHostFailed 1033 "Setup could not confirm that the host is ready. Check VV Remote and its privacy settings on the computer before reconnecting."
  LangString VVDriverInstalling 2052 "正在检查虚拟显示驱动 SudoVDA…"
  LangString VVDriverInstalling 1033 "Checking the SudoVDA virtual display driver…"
  LangString VVDriverReady 2052 "虚拟显示驱动 SudoVDA 已就绪。"
  LangString VVDriverReady 1033 "The SudoVDA virtual display driver is ready."
  LangString VVDriverAdmin 2052 "本次安装未更改虚拟显示驱动。需要安装驱动时，请以管理员身份运行安装程序。"
  LangString VVDriverAdmin 1033 "Setup left the virtual display driver unchanged. To install the driver, run setup as an administrator."
  LangString VVDriverRestart 2052 "请重启 Windows 以完成虚拟显示驱动 SudoVDA 的安装。"
  LangString VVDriverRestart 1033 "Restart Windows to finish installing the SudoVDA virtual display driver."
  LangString VVDriverInactive 2052 "虚拟显示驱动未就绪。请在设备管理器的显示适配器中检查 SudoMaker Virtual Display Adapter。"
  LangString VVDriverInactive 1033 "The virtual display driver is unavailable. In Device Manager, check SudoMaker Virtual Display Adapter under Display adapters."
  LangString VVDriverFailed 2052 "未能完成虚拟显示驱动 SudoVDA 的安装或验证（$0）。请重启 Windows 后以管理员身份重试。"
  LangString VVDriverFailed 1033 "Setup could not install or verify the SudoVDA virtual display driver ($0). Restart Windows and run setup again as an administrator."

  LangString VVClosing 2052 "正在关闭 VV远程…"
  LangString VVClosing 1033 "Closing VV Remote…"
  LangString VVFirewall 2052 "正在更新 Windows 防火墙规则…"
  LangString VVFirewall 1033 "Updating Windows Firewall rules…"
  LangString VVService 2052 "正在配置并启动 VV远程被控服务…"
  LangString VVService 1033 "Configuring and starting the VV Remote host service…"
  LangString VVRemoving 2052 "正在移除 VV远程被控服务和防火墙规则…"
  LangString VVRemoving 1033 "Removing the VV Remote host service and firewall rules…"
  LangString VVStopFailed 2052 "未能停止服务"
  LangString VVStopFailed 1033 "Could not stop service"
  LangString VVCloseFailed 2052 "未能关闭进程"
  LangString VVCloseFailed 1033 "Could not close process"
  LangString VVFirewallRemoveFailed 2052 "未能删除防火墙规则"
  LangString VVFirewallRemoveFailed 1033 "Could not remove firewall rule for"
  LangString VVFirewallAddFailed 2052 "未能添加防火墙规则"
  LangString VVFirewallAddFailed 1033 "Could not add firewall rule for"
  LangString VVCreateFailed 2052 "未能创建服务"
  LangString VVCreateFailed 1033 "Could not create service"
  LangString VVConfigureFailed 2052 "未能更新服务配置"
  LangString VVConfigureFailed 1033 "Could not update settings for service"
  LangString VVRecoveryFailed 2052 "未能设置服务恢复操作"
  LangString VVRecoveryFailed 1033 "Could not set recovery options for service"
  LangString VVStartFailed 2052 "未能启动服务"
  LangString VVStartFailed 1033 "Could not start service"
  LangString VVDeleteFailed 2052 "未能删除服务"
  LangString VVDeleteFailed 1033 "Could not remove service"

  Function VVDetectUpdate
    Push $0
    ReadRegStr $0 SHCTX "${UNINSTKEY}" "Publisher"
    ${If} $0 == "${MANUFACTURER}"
      ReadRegStr $0 SHCTX "${UNINSTKEY}" "UninstallString"
      ${If} $0 == '"$INSTDIR\uninstall.exe"'
        ReadRegStr $0 SHCTX "${UNINSTKEY}" "DisplayVersion"
        nsis_tauri_utils::SemverCompare "${VERSION}" $0
        Pop $0
        ${If} $0 == 0
        ${OrIf} $0 == 1
          StrCpy $VVInPlace 1
          StrCpy $UpdateMode 1
        ${EndIf}
      ${EndIf}
    ${EndIf}
    Pop $0
  FunctionEnd

  Function VVShowUpdate
    ${If} $VVInPlace == 1
      ${NSD_SetText} $mui.WelcomePage.Title "$(VVUpdateTitle)"
      ${NSD_SetText} $mui.WelcomePage.Text "$(VVUpdateBody)"
      ${NSD_SetText} $mui.Button.Next "$(VVUpdateButton)"
    ${EndIf}
  FunctionEnd

  Function VVContinueUpdate
    ${If} $VVInPlace == 1
      ; Skip scope, maintenance and directory selection after confirmation.
      ; UpdateMode also suppresses the previous uninstaller on passive runs.
      StrCpy $VVInteractiveUpdate 1
      StrCpy $PassiveMode 1
    ${EndIf}
  FunctionEnd

!macroend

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

; Native tools emit localized console bytes in different code pages. Keep
; the return value in $0 and let Unicode NSIS render the details. The last
; two arguments are idempotent outcomes (e.g. absent or stopped service).
!macro VV_NATIVE Command Failure Target IgnoreA IgnoreB
  nsExec::Exec '${Command}'
  Pop $0
  ${If} $0 != "0"
  ${AndIf} $0 != "${IgnoreA}"
  ${AndIf} $0 != "${IgnoreB}"
    DetailPrint "$(${Failure}) ${Target} ($0)"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ${If} ${Silent}
    Call VVDetectUpdate
  ${ElseIf} $VVInteractiveUpdate == 1
    ; Restore interactive error reporting and preserve existing shortcuts.
    StrCpy $PassiveMode 0
  ${EndIf}
  ; Do not notify or stop the host until a separate process has taken over.
  StrCpy $VVUpdatePid ""
  IfFileExists "$INSTDIR\vv-host-daemon.exe" 0 vv_prepared
  IfFileExists "$INSTDIR\vv-remote.exe" 0 vv_prepared
  InitPluginsDir
  File "/oname=$PLUGINSDIR\vv-update-guard.exe" "${VVSourceDirectory}\binaries\vv-update-guard.exe"
  Push $0
  System::Call 'kernel32::GetCurrentProcessId() i.r0'
  StrCpy $VVUpdatePid $0
  ClearErrors
  ExecWait '"$PLUGINSDIR\vv-update-guard.exe" begin $VVUpdatePid' $0
  IfErrors vv_prepare_failed
  StrCmp $0 0 vv_prepare_ok
  StrCmp $0 2 0 vv_prepare_failed
  MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "$(VVGuardRetry)" /SD IDNO IDYES vv_retry_open
  SetErrorLevel 1
  Quit
vv_retry_open:
  ClearErrors
  ExecWait '"$PLUGINSDIR\vv-update-guard.exe" begin-open $VVUpdatePid' $0
  IfErrors vv_prepare_failed
  StrCmp $0 0 vv_prepare_ok
vv_prepare_failed:
  MessageBox MB_OK|MB_ICONSTOP "$(VVGuardFailed)" /SD IDOK
  SetErrorLevel 1
  Quit
vv_prepare_ok:
  Pop $0
vv_prepared:
  !insertmacro VIBE_NOTIFY_UPGRADE
  Push $0
  Push $1
  Push $2
  DetailPrint "$(VVClosing)"
  !insertmacro VV_NATIVE 'sc.exe stop VVRemoteHostService' VVStopFailed VVRemoteHostService 1060 1062
  System::Call 'kernel32::WTSGetActiveConsoleSessionId() i.r0'
  System::Call 'kernel32::OpenEventW(i 2, i 0, w "Global\VVRemoteHostStop_s$0") p.r1'
  ${If} $1 <> 0
    System::Call 'kernel32::SetEvent(p r1)'
    System::Call 'kernel32::CloseHandle(p r1)'
  ${EndIf}
  ; Allow vv-host-daemon up to ~2 s to run destructors (restoring monitor DPI and virtual display).
  StrCpy $2 0
  _vv_wait_host_exit:
    nsExec::ExecToStack 'cmd.exe /C tasklist /FI "IMAGENAME eq vv-host-daemon.exe" /NH | findstr /I "vv-host-daemon.exe" >nul && exit 0 || exit 1'
    Pop $0
    Pop $1
    ${If} $0 <> 0
      Goto _vv_host_exited
    ${EndIf}
    IntOp $2 $2 + 1
    ${If} $2 < 8
      Sleep 250
      Goto _vv_wait_host_exit
    ${EndIf}
  _vv_host_exited:
  Pop $2
  Pop $1
  !insertmacro VV_NATIVE 'taskkill /F /IM vv-host-daemon.exe /T' VVCloseFailed vv-host-daemon.exe 128 0
  !insertmacro VV_NATIVE 'taskkill /F /IM vv-stage-worker.exe /T' VVCloseFailed vv-stage-worker.exe 128 0
  !insertmacro VV_NATIVE 'taskkill /F /IM vv-remote.exe' VVCloseFailed vv-remote.exe 128 0
  !insertmacro VV_NATIVE 'taskkill /F /IM VVRemote.exe' VVCloseFailed VVRemote.exe 128 0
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

; Tauri's shortcut helpers overwrite $0 through $3. Keep the original
; installation path in a named variable and only retarget matching links.
!macro VV_REPOINT_USER_LINK LinkFile
  !insertmacro IsShortcutTarget "${LinkFile}" "$VVPreviousUserDir\${MAINBINARYNAME}.exe"
  Pop $0
  ${If} $0 = 1
    !insertmacro SetShortcutTarget "${LinkFile}" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro VV_REFRESH_SHORTCUT "${LinkFile}"
  ${EndIf}
!macroend

!macro VV_MIGRATE_USER_SHORTCUTS
  Push $0
  Push $1
  Push $2
  Push $3
  ReadRegStr $0 HKCU "${UNINSTKEY}" "Publisher"
  ${If} $0 == "${MANUFACTURER}"
    ReadRegStr $VVPreviousUserDir HKCU "${UNINSTKEY}" "InstallLocation"
    StrCpy $0 $VVPreviousUserDir 1
    ${If} $0 == '"'
      StrCpy $VVPreviousUserDir $VVPreviousUserDir -1 1
    ${EndIf}
    ReadRegStr $0 HKCU "${UNINSTKEY}" "UninstallString"
    ${If} $VVPreviousUserDir != ""
    ${AndIf} $VVPreviousUserDir != "$INSTDIR"
    ${AndIf} $0 == '"$VVPreviousUserDir\uninstall.exe"'
      SetShellVarContext current
      !insertmacro VV_REPOINT_USER_LINK "$DESKTOP\${PRODUCTNAME}.lnk"
      !insertmacro VV_REPOINT_USER_LINK "$SMPROGRAMS\${PRODUCTNAME}.lnk"
      SetShellVarContext all
    ${EndIf}
  ${EndIf}
  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "$(VVInstallFolder)"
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
  !insertmacro VV_MIGRATE_USER_SHORTCUTS
_vd_post_reg_done:
  ; Install MIT-licensed SudoVDA virtual display adapter when elevated (64-bit PowerShell required for DISM/PnP).
  StrCpy $VVDriverNotice ""
  ${If} $2 != "1"
    DetailPrint "$(VVDriverAdmin)"
    Goto _vd_skip_sudovda
  ${EndIf}
  DetailPrint "$(VVDriverInstalling)"
  StrCpy $0 "2"
  IfFileExists "$INSTDIR\drivers\sudovda\install.ps1" 0 _vd_missing_sudovda
  StrCpy $1 "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"
  IfFileExists "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" 0 +2
  StrCpy $1 "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
  ; Render localized Unicode text here. Do not mix PowerShell and native utilities'
  ; differently encoded output in the installer log.
  nsExec::Exec '"$1" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\drivers\sudovda\install.ps1" -InstallerBestEffort -ReportInstallerStatus'
  Pop $0
  ${If} $0 == "0"
    DetailPrint "$(VVDriverReady)"
    Goto _vd_skip_sudovda
  ${ElseIf} $0 == "3010"
    StrCpy $VVDriverNotice "$(VVDriverRestart)"
  ${ElseIf} $0 == "2"
    StrCpy $VVDriverNotice "$(VVDriverInactive)"
  ${Else}
_vd_missing_sudovda:
    StrCpy $VVDriverNotice "$(VVDriverFailed)"
  ${EndIf}
  DetailPrint "$VVDriverNotice"
_vd_skip_sudovda:
  ; Register Windows Firewall allow rules across Private/Public/Domain profiles (including Windows Mobile Hotspot) when elevated.
  StrCmp $2 "1" 0 _vd_skip_fw
  DetailPrint "$(VVFirewall)"
  ; A fresh install has no previous rules. netsh returns 1 when none match.
  !insertmacro VV_NATIVE 'netsh advfirewall firewall delete rule name="VVRemote Host Daemon"' VVFirewallRemoveFailed vv-host-daemon.exe 1 0
  !insertmacro VV_NATIVE 'netsh advfirewall firewall delete rule name="VVRemote Desktop"' VVFirewallRemoveFailed vv-remote.exe 1 0
  !insertmacro VV_NATIVE 'netsh advfirewall firewall delete rule name="VVRemote Stage Worker"' VVFirewallRemoveFailed vv-stage-worker.exe 1 0
  !insertmacro VV_NATIVE 'netsh advfirewall firewall add rule name="VVRemote Host Daemon" dir=in action=allow program="$INSTDIR\vv-host-daemon.exe" enable=yes profile=any' VVFirewallAddFailed vv-host-daemon.exe 0 0
  !insertmacro VV_NATIVE 'netsh advfirewall firewall add rule name="VVRemote Desktop" dir=in action=allow program="$INSTDIR\vv-remote.exe" enable=yes profile=any' VVFirewallAddFailed vv-remote.exe 0 0
  !insertmacro VV_NATIVE 'netsh advfirewall firewall add rule name="VVRemote Stage Worker" dir=in action=allow program="$INSTDIR\vv-stage-worker.exe" enable=yes profile=any' VVFirewallAddFailed vv-stage-worker.exe 0 0
_vd_skip_fw:
  ; Only register the LocalSystem Session-0 service when installed outside a private per-user AppData folder.
  ; Keep directory names in UTF-16, including characters outside the OEM code page.
  StrCpy $1 "$INSTDIR"
  System::Call 'shlwapi::StrStrIW(w r1, w "\AppData\") p.r0'
  StrCmp $0 "0" 0 _vd_skip_svc
  DetailPrint "$(VVService)"
  !insertmacro VV_NATIVE 'sc.exe create VVRemoteHostService binPath= "\"$INSTDIR\vv-host-daemon.exe\" --service" start= auto DisplayName= "VV远程 被控服务"' VVCreateFailed VVRemoteHostService 1073 0
  !insertmacro VV_NATIVE 'sc.exe config VVRemoteHostService binPath= "\"$INSTDIR\vv-host-daemon.exe\" --service" start= auto DisplayName= "VV远程 被控服务"' VVConfigureFailed VVRemoteHostService 0 0
  !insertmacro VV_NATIVE 'sc.exe failure VVRemoteHostService reset= 60 actions= restart/3000/restart/5000/restart/10000' VVRecoveryFailed VVRemoteHostService 0 0
  !insertmacro VV_NATIVE 'sc.exe start VVRemoteHostService' VVStartFailed VVRemoteHostService 1056 0
_vd_skip_svc:
  StrCmp $VVUpdatePid "" vv_post_done
  ClearErrors
  ExecWait '"$PLUGINSDIR\vv-update-guard.exe" finish $VVUpdatePid' $0
  IfErrors vv_restore_failed
  StrCmp $0 0 0 vv_restore_failed
  StrCpy $VVUpdateRestored 1
  Goto vv_post_done
vv_restore_failed:
  MessageBox MB_OK|MB_ICONEXCLAMATION "$(VVHostFailed)" /SD IDOK
  SetErrorLevel 1
vv_post_done:
  ; Never block the guard's display handoff or unattended updates on a prompt.
  ${If} $VVDriverNotice != ""
  ${AndIf} $PassiveMode != 1
  ${AndIfNot} ${Silent}
    MessageBox MB_OK|MB_ICONEXCLAMATION "$VVDriverNotice" /SD IDOK
  ${EndIf}
  !insertmacro VV_UPDATE_AUTO_CLOSE
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode == 1
    !insertmacro VIBE_NOTIFY_UPGRADE
  ${EndIf}
  Push $0
  DetailPrint "$(VVRemoving)"
  !insertmacro VV_NATIVE 'sc.exe stop VVRemoteHostService' VVStopFailed VVRemoteHostService 1060 1062
  !insertmacro VV_NATIVE 'sc.exe delete VVRemoteHostService' VVDeleteFailed VVRemoteHostService 1060 1072
  !insertmacro VV_NATIVE 'netsh advfirewall firewall delete rule name="VVRemote Host Daemon"' VVFirewallRemoveFailed vv-host-daemon.exe 1 0
  !insertmacro VV_NATIVE 'netsh advfirewall firewall delete rule name="VVRemote Desktop"' VVFirewallRemoveFailed vv-remote.exe 1 0
  !insertmacro VV_NATIVE 'netsh advfirewall firewall delete rule name="VVRemote Stage Worker"' VVFirewallRemoveFailed vv-stage-worker.exe 1 0
  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "VVRemote"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "VVRemote"
  DeleteRegKey HKCU "Software\VVRemote"
  !insertmacro VV_NATIVE 'taskkill /F /IM vv-host-daemon.exe /T' VVCloseFailed vv-host-daemon.exe 128 0
  !insertmacro VV_NATIVE 'taskkill /F /IM vv-stage-worker.exe /T' VVCloseFailed vv-stage-worker.exe 128 0
  !insertmacro VV_NATIVE 'taskkill /F /IM vv-remote.exe /T' VVCloseFailed vv-remote.exe 128 0
  !insertmacro VV_NATIVE 'taskkill /F /IM VVRemote.exe /T' VVCloseFailed VVRemote.exe 128 0
  Sleep 300
  Pop $0
!macroend
