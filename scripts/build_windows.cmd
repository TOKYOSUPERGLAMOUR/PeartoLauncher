@echo off
setlocal
set "test_switch=-SkipTests"
if /i "%~1"=="-RunTests" set "test_switch="
if not "%~1"=="" if /i not "%~1"=="-RunTests" if /i not "%~1"=="-SkipTests" goto usage
if not "%~2"=="" goto usage
set "build_log=%~dp0..\target\build_windows.log"
if not exist "%~dp0..\target\" mkdir "%~dp0..\target" || exit /b 1
echo Building PeartoLauncher for Windows x64...
powershell.exe -NoProfile -File "%~dp0build_windows.ps1" %test_switch% > "%build_log%" 2>&1
set "build_status=%ERRORLEVEL%"
if "%build_status%"=="0" (
    echo Executable: "%~dp0..\dist\PeartoLauncher-Windows-x64\PeartoLauncher.exe"
) else (
    type "%build_log%"
    echo Build failed with exit code %build_status%.
    echo Full build log: "%build_log%"
    timeout /t 15 > nul
)
exit /b %build_status%

:usage
echo Usage: build_windows.cmd [-RunTests ^| -SkipTests]
exit /b 2
