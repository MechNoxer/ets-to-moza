@echo off
REM Copies the ets-to-moza telemetry plugin into an ETS2 / ATS installation.
REM
REM Usage:
REM   install.bat                       - look in the usual Steam locations
REM   install.bat "D:\path\to\game"     - install into a specific game folder
REM
REM The game folder is the one containing the "bin" directory. In Steam:
REM right-click the game -> Manage -> Browse local files.

setlocal enabledelayedexpansion
set "PLUGIN=%~dp0ets_to_moza_telemetry.dll"

if not exist "%PLUGIN%" (
    echo ERROR: ets_to_moza_telemetry.dll is missing from this folder.
    echo Keep install.bat next to the .dll and try again.
    goto :done
)

REM An explicit path wins over any guess.
if not "%~1"=="" (
    call :install "%~1"
    goto :done
)

set "FOUND=0"
for %%D in (
    "%ProgramFiles(x86)%\Steam\steamapps\common\Euro Truck Simulator 2"
    "%ProgramFiles%\Steam\steamapps\common\Euro Truck Simulator 2"
    "C:\Program Files (x86)\Steam\steamapps\common\Euro Truck Simulator 2"
    "D:\SteamLibrary\steamapps\common\Euro Truck Simulator 2"
    "E:\SteamLibrary\steamapps\common\Euro Truck Simulator 2"
    "%ProgramFiles(x86)%\Steam\steamapps\common\American Truck Simulator"
    "%ProgramFiles%\Steam\steamapps\common\American Truck Simulator"
    "C:\Program Files (x86)\Steam\steamapps\common\American Truck Simulator"
    "D:\SteamLibrary\steamapps\common\American Truck Simulator"
    "E:\SteamLibrary\steamapps\common\American Truck Simulator"
) do (
    if exist "%%~D\bin\win_x64" (
        call :install "%%~D"
        set "FOUND=1"
    )
)

if "%FOUND%"=="0" (
    echo Could not find the game automatically.
    echo.
    echo Find it in Steam: right-click the game, Manage, Browse local files.
    echo Then drag that folder onto install.bat, or run:
    echo.
    echo     install.bat "C:\path\to\Euro Truck Simulator 2"
    echo.
)

goto :done

:install
set "TARGET=%~1\bin\win_x64\plugins"
if not exist "%~1\bin\win_x64" (
    echo Not a game folder ^(no bin\win_x64^): %~1
    exit /b 1
)
if not exist "%TARGET%" mkdir "%TARGET%"
copy /y "%PLUGIN%" "%TARGET%\" >nul
if errorlevel 1 (
    echo FAILED to copy into %TARGET%
    echo Try running install.bat as administrator.
) else (
    echo Installed to %TARGET%
)
exit /b 0

:done
echo.
pause
