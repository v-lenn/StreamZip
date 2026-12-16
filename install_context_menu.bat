@echo off
title StreamZip - Install Explorer Right-Click Menu
echo ====================================================================
echo    StreamZip - Windows Explorer Context Menu Installer
echo ====================================================================
echo.

set "TARGET_DIR=%~dp0"
set "TARGET_DIR=%TARGET_DIR:~0,-1%"

if not exist "%TARGET_DIR%\strzip.exe" (
    if exist "%TARGET_DIR%\target\release\strzip.exe" (
        copy /y "%TARGET_DIR%\target\release\strzip.exe" "%TARGET_DIR%\strzip.exe" >nul
    )
)

set "EXE_PATH=%TARGET_DIR%\strzip.exe"
if not exist "%EXE_PATH%" (
    echo ERROR: Could not find strzip.exe in "%TARGET_DIR%"
    echo Build with "cargo build --release" first, or place this script next to strzip.exe.
    echo.
    pause
    exit /b 1
)

echo Registering per-user Explorer context menu (no admin required) for:
echo "%EXE_PATH%"
echo.

for %%E in (.rar .zip .7z .gz .tgz .001) do (
    reg add "HKCU\Software\Classes\SystemFileAssociations\%%E\shell\StreamZip" /ve /d "Extract with StreamZip" /f >nul
    reg add "HKCU\Software\Classes\SystemFileAssociations\%%E\shell\StreamZip" /v "Icon" /d "\"%EXE_PATH%\",0" /f >nul
    reg add "HKCU\Software\Classes\SystemFileAssociations\%%E\shell\StreamZip\command" /ve /d "\"%EXE_PATH%\" \"%%1\"" /f >nul
)

reg add "HKCU\Software\Classes\SystemFileAssociations\.txt\shell\StreamZip" /ve /d "Download & Extract with StreamZip" /f >nul
reg add "HKCU\Software\Classes\SystemFileAssociations\.txt\shell\StreamZip" /v "Icon" /d "\"%EXE_PATH%\",0" /f >nul
reg add "HKCU\Software\Classes\SystemFileAssociations\.txt\shell\StreamZip\command" /ve /d "\"%EXE_PATH%\" \"%%1\"" /f >nul

echo ====================================================================
echo   SUCCESS! Right-click options added to Windows Explorer:
echo   - .rar / .zip / .7z / .gz / .tgz / .001 : Extract with StreamZip
echo   - .txt                                   : Download ^& Extract with StreamZip
echo ====================================================================
echo.
echo Note: On Windows 11, click "Show more options" (or Shift+Right-Click)
echo to view classic Explorer shell extensions.
echo.
pause
