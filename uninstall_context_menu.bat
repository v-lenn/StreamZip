@echo off
title StreamZip - Uninstall Explorer Right-Click Menu
echo ====================================================================
echo    StreamZip - Remove Windows Explorer Context Menu Entries
echo ====================================================================
echo.

for %%E in (.rar .zip .7z .gz .tgz .001 .txt) do (
    reg delete "HKCU\Software\Classes\SystemFileAssociations\%%E\shell\StreamZip" /f >nul 2>&1
)

echo Removed StreamZip Explorer context menu entries for current user.
echo.
pause
