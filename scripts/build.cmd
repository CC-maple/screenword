@echo off
setlocal EnableExtensions
chcp 65001 >nul

set "SCRIPT_DIR=%~dp0"
set "NO_PAUSE=0"
set "RUN_TEST=0"
:parse_args
if "%~1"=="" goto :args_done
if /I "%~1"=="--no-pause" set "NO_PAUSE=1"
if /I "%~1"=="--test" set "RUN_TEST=1"
shift /1
goto :parse_args
:args_done

pushd "%SCRIPT_DIR%.." >nul
set "PROJECT=%CD%"
popd >nul
set "BUILD_CACHE=%LOCALAPPDATA%\ScreenWordBuild"
set "RELEASE_TARGET=%BUILD_CACHE%\release-out"
set "TEST_TARGET=%BUILD_CACHE%\test-target"
set "OUT_EXE=%RELEASE_TARGET%\release\screenword.exe"
set "CARGO_BUILD_BUILD_DIR=%BUILD_CACHE%"

if not exist "%BUILD_CACHE%" mkdir "%BUILD_CACHE%"

rem Ensure cargo and MinGW-W64 gcc are on PATH
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" (
    set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
)
set "WINLIBS=%LOCALAPPDATA%\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin"
if exist "%WINLIBS%\gcc.exe" (
    set "PATH=%WINLIBS%;%PATH%"
)

where cargo.exe >nul 2>&1
if errorlevel 1 (
    echo [错误] 未找到 cargo.exe，请先安装 Rust 工具链。
    set "EXIT_CODE=1"
    goto :finish
)

echo ========================================
echo  ScreenWord 一键编译 (Release)
echo ========================================
echo 项目目录: %PROJECT%
echo 构建缓存: %BUILD_CACHE%
echo.

echo [1/2] 正在编译 Release 版本...
cargo build --release --locked --manifest-path "%PROJECT%\Cargo.toml" --target-dir "%RELEASE_TARGET%"
if errorlevel 1 (
    echo.
    echo [失败] Release 编译未通过。
    set "EXIT_CODE=1"
    goto :finish
)

if not exist "%OUT_EXE%" (
    echo [失败] 未找到编译产物: %OUT_EXE%
    set "EXIT_CODE=1"
    goto :finish
)

echo.
echo [2/2] 校验产物完整性标签...
icacls "%OUT_EXE%" | findstr /I "Low Mandatory Level" >nul
if not errorlevel 1 (
    echo [警告] 产物带有低完整性标签，可能无法正常注册托盘或连接 DSH。
    set "EXIT_CODE=1"
    goto :finish
)

for %%F in ("%OUT_EXE%") do set "EXE_SIZE=%%~zF"
echo.
echo [完成] Release 编译成功！
echo 产物路径: %OUT_EXE%
echo 文件大小: %EXE_SIZE% 字节

if "%RUN_TEST%"=="1" (
    echo.
    echo [测试] 运行库单测、二进制单测与 OCR 样例测试...
    cargo test --locked --lib --manifest-path "%PROJECT%\Cargo.toml" --target-dir "%TEST_TARGET%"
    if errorlevel 1 (
        set "EXIT_CODE=1"
        goto :finish
    )
    cargo test --locked --bins --manifest-path "%PROJECT%\Cargo.toml" --target-dir "%TEST_TARGET%"
    if errorlevel 1 (
        set "EXIT_CODE=1"
        goto :finish
    )
    cargo test --locked --test ocr_fixture --manifest-path "%PROJECT%\Cargo.toml" --target-dir "%TEST_TARGET%"
    if errorlevel 1 (
        set "EXIT_CODE=1"
        goto :finish
    )
    echo [完成] 全部测试通过！
)

set "EXIT_CODE=0"

:finish
echo.
if "%NO_PAUSE%"=="0" (
    pause
)
endlocal & exit /b %EXIT_CODE%
