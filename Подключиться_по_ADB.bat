@echo off
chcp 65001 >nul
set "ADB=C:\Users\Ayder\AppData\Local\Android\Sdk\platform-tools\adb.exe"
set "STATION_IP=192.168.0.4"
if not "%~1"=="" set "STATION_IP=%~1"
"%ADB%" connect %STATION_IP%:5555
"%ADB%" -s %STATION_IP%:5555 shell
pause
