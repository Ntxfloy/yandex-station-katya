@echo off
chcp 65001 >nul
title Katya Cast - PC Audio to Station Lite
set "STATION_IP=192.168.0.4"
if not "%~1"=="" set "STATION_IP=%~1"
echo ====================================================
echo   Katya Cast: PC Audio -^> %STATION_IP%:17788
echo   Keep this window OPEN while listening!
echo   Logs also saved to: %~dp0katya_cast.log
echo ====================================================
echo.
"%~dp01_PC_Audio_Cast\katya_cast.exe" -ip %STATION_IP%
echo.
echo [EXIT] katya_cast exited with code %ERRORLEVEL%
pause
