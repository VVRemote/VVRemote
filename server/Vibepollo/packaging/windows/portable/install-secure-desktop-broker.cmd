@echo off
chcp 65001 >nul
echo [Vibepollo] 正在请求一次性管理员授权以注册安全桌面(UAC/登录界面/防UIPI)后台代理并开启普通用户免提权启动权限...
powershell -NoProfile -ExecutionPolicy Bypass -Command "$p = Start-Process -FilePath '%~dp0tools\sunshinesvc.exe' -ArgumentList '--install-broker' -Verb RunAs -PassThru -Wait; if (-not $p) { exit 1 }; exit $p.ExitCode"
if %ERRORLEVEL% NEQ 0 (
  echo [Vibepollo] 注册未完成或管理员授权已取消（退出码: %ERRORLEVEL%）。便携模式仍可正常运行，但安全桌面与高权限窗口将受系统 UIPI 限制。
  exit /b %ERRORLEVEL%
)
echo [Vibepollo] 注册完成！此后日常启动与运行 Vibepollo 完全无需管理员权限。
