@echo off
chcp 65001 >nul
set "STATION_IP=192.168.0.4"
if not "%~1"=="" set "STATION_IP=%~1"
echo Katya Cast -^> %STATION_IP%:17788 (48kHz stereo, ~25ms)
echo Press Ctrl+C to stop.
echo.
"%~dp01_PC_Audio_Cast\katya_cast.exe" -ip %STATION_IP%
pause
