@echo off
setlocal EnableExtensions
chcp 65001 >nul

set "SCRIPT_DIR=%~dp0"
set "NO_PAUSE=0"
if /I "%~1"=="--no-pause" set "NO_PAUSE=1"

set "BUILD_EXE=%LOCALAPPDATA%\ScreenWordBuild\release-out\release\screenword.exe"
set "INSTALL_DIR=%LOCALAPPDATA%\Programs\ScreenWord"
set "INSTALL_EXE=%INSTALL_DIR%\screenword.exe"
set "BACKUP_EXE=%INSTALL_DIR%\screenword.exe.bak"
set "EXIT_CODE=0"

echo ========================================
echo  ScreenWord 一键编译并发布安装版
echo ========================================
echo.

call "%SCRIPT_DIR%build.cmd" --no-pause
if errorlevel 1 (
    set "EXIT_CODE=1"
    goto :finish
)

if not exist "%INSTALL_DIR%" mkdir "%INSTALL_DIR%"

echo.
echo [安装 1/3] 检查并正常退出旧版 ScreenWord...
tasklist /FI "IMAGENAME eq screenword.exe" /NH 2>nul | findstr /I "screenword.exe" >nul
if errorlevel 1 goto :exited_ok

if exist "%INSTALL_EXE%" "%INSTALL_EXE%" --quit >nul 2>&1
set "WAITED=0"

:wait_exit
tasklist /FI "IMAGENAME eq screenword.exe" /NH 2>nul | findstr /I "screenword.exe" >nul
if errorlevel 1 goto :exited_ok
if %WAITED% GEQ 10 goto :still_running
set /a WAITED+=1
ping -n 2 127.0.0.1 >nul
goto :wait_exit

:still_running
echo [失败] 旧版 ScreenWord 仍在运行，请先从托盘退出后重试。
set "EXIT_CODE=1"
goto :finish

:exited_ok
echo [安装 2/3] 替换安装目录可执行文件并同步桌面快捷方式...
if exist "%INSTALL_EXE%" copy /Y "%INSTALL_EXE%" "%BACKUP_EXE%" >nul
copy /Y "%BUILD_EXE%" "%INSTALL_EXE%" >nul
if errorlevel 1 goto :copy_failed
goto :sync_shortcut

:copy_failed
echo [失败] 替换 %INSTALL_EXE% 失败，正在恢复旧版...
if exist "%BACKUP_EXE%" copy /Y "%BACKUP_EXE%" "%INSTALL_EXE%" >nul
set "EXIT_CODE=1"
goto :finish

:sync_shortcut
set "VBS_TMP=%TEMP%\screenword-sync-lnk-%RANDOM%.vbs"
> "%VBS_TMP%" echo Set sh = CreateObject("WScript.Shell")
>> "%VBS_TMP%" echo Set sc = sh.CreateShortcut(sh.SpecialFolders("Desktop") ^& "\ScreenWord.lnk")
>> "%VBS_TMP%" echo sc.TargetPath = "%INSTALL_EXE%"
>> "%VBS_TMP%" echo sc.WorkingDirectory = "%INSTALL_DIR%"
>> "%VBS_TMP%" echo sc.IconLocation = "%INSTALL_EXE%,0"
>> "%VBS_TMP%" echo sc.Save
cscript //nologo "%VBS_TMP%" >nul 2>&1
del /F /Q "%VBS_TMP%" >nul 2>&1

echo [安装 3/3] 后台启动新版 ScreenWord 并核对状态...
start "" /D "%INSTALL_DIR%" "%INSTALL_EXE%" --background
ping -n 2 127.0.0.1 >nul
tasklist /FI "IMAGENAME eq screenword.exe" /NH 2>nul | findstr /I "screenword.exe" >nul
if errorlevel 1 goto :launch_failed
if exist "%BACKUP_EXE%" del /F /Q "%BACKUP_EXE%" >nul 2>&1

for %%F in ("%INSTALL_EXE%") do set "EXE_SIZE=%%~zF"
echo.
echo [完成] 已更新安装版、同步桌面快捷方式并后台启动！
echo 安装位置: %INSTALL_EXE%
echo 文件大小: %EXE_SIZE% 字节
set "EXIT_CODE=0"
goto :finish

:launch_failed
echo [失败] 新版启动后立即退出，正在恢复旧版...
if exist "%BACKUP_EXE%" copy /Y "%BACKUP_EXE%" "%INSTALL_EXE%" >nul
if exist "%BACKUP_EXE%" del /F /Q "%BACKUP_EXE%" >nul 2>&1
start "" /D "%INSTALL_DIR%" "%INSTALL_EXE%" --background
set "EXIT_CODE=1"

:finish
echo.
if "%NO_PAUSE%"=="0" pause
endlocal & exit /b %EXIT_CODE%
