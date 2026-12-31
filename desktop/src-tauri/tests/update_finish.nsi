; Exercise the real MUI completed/finish page transition without installing
; files, requesting elevation, starting a service, or touching a desktop app.
Unicode true
RequestExecutionLevel user
Name "VV Remote update finish regression"
OutFile "${VV_TEST_OUT}"
!include MUI2.nsh
!include FileFunc.nsh
!include "..\nsis-hooks.nsh"
; No welcome page or installation detection in this fixture.
!undef MUI_CUSTOMFUNCTION_GUIINIT
!undef MUI_PAGE_CUSTOMFUNCTION_SHOW
!undef MUI_PAGE_CUSTOMFUNCTION_LEAVE
Var PassiveMode
Var Scenario
Var LaunchCount

!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_NOAUTOCLOSE
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro VV_UPDATE_FINISH_PAGE
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${GetParameters} $Scenario
  StrCpy $LaunchCount 0
  SetErrorLevel 90
FunctionEnd

Function SkipIfPassive
  StrCmp $PassiveMode 1 0 +2
  Abort
FunctionEnd

Function RunMainBinary
  IntOp $LaunchCount $LaunchCount + 1
FunctionEnd

Section
  StrCmp $Scenario "passive" passive
  StrCpy $VVInteractiveUpdate 1
  StrCmp $Scenario "failed" done
  StrCpy $VVUpdateRestored 1
  Goto done
passive:
  StrCpy $PassiveMode 1
  ; Tauri sets this for /P after the post-install hook.
  SetAutoClose true
done:
  !insertmacro VV_UPDATE_AUTO_CLOSE
SectionEnd

Function .onInstSuccess
  StrCmp $Scenario "success" 0 no_launch
  StrCmp $LaunchCount 1 ok invalid
no_launch:
  StrCmp $LaunchCount 0 ok invalid
invalid:
  SetErrorLevel 91
  Return
ok:
  SetErrorLevel 0
FunctionEnd
