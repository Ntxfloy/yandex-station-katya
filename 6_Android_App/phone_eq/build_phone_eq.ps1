<#
  Katya EQ - one-command build:
    1) cargo test (host)   -> Rust core unit tests on the PC
    2) cargo ndk           -> libkatya_eq.so for arm64-v8a + armeabi-v7a (minSdk 28)
    3) Gradle              -> APK in phone_eq\dist\

  Usage:
    .\build_phone_eq.ps1                      # tests + .so + debug APK
    .\build_phone_eq.ps1 -Release             # release APK (R8, signed with debug key)
    .\build_phone_eq.ps1 -SkipTests -Install  # skip cargo test, then 'adb install -r'
  If blocked:  powershell -ExecutionPolicy Bypass -File .\build_phone_eq.ps1
#>
param(
    [switch]$Release,
    [switch]$SkipTests,
    [switch]$Install
)

$ErrorActionPreference = "Continue"
$ProgressPreference = "SilentlyContinue"

$Root    = Split-Path -Parent $MyInvocation.MyCommand.Path
$Core    = Join-Path $Root "rust_core"
$Android = Join-Path $Root "android"
$JniLibs = Join-Path $Android "app\src\main\jniLibs"
$Dist    = Join-Path $Root "dist"

function Step([string]$m) { Write-Host "`n==> $m" -ForegroundColor Cyan }
function Fail([string]$m) { Write-Host "ERROR: $m" -ForegroundColor Red; exit 1 }
function Check([string]$what) { if ($LASTEXITCODE -ne 0) { Fail "$what failed (exit code $LASTEXITCODE)" } }

$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Fail "cargo not found. Install Rust from https://rustup.rs" }

$sdk = @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, (Join-Path $env:LOCALAPPDATA "Android\Sdk")) |
    Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $sdk) { Fail "Android SDK not found. Install Android Studio or set ANDROID_HOME." }
$env:ANDROID_HOME = $sdk
$env:ANDROID_SDK_ROOT = $sdk
if (-not $env:ANDROID_NDK_HOME -or -not (Test-Path $env:ANDROID_NDK_HOME)) {
    $ndkRoot = Join-Path $sdk "ndk"
    $ndk = $null
    if (Test-Path $ndkRoot) {
        $ndk = Get-ChildItem $ndkRoot -Directory | Where-Object { $_.Name -match '^\d+(\.\d+)*$' } |
            Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    }
    if (-not $ndk) { Fail "Android NDK not found (SDK Manager > SDK Tools > NDK)." }
    $env:ANDROID_NDK_HOME = $ndk.FullName
}
Write-Host "SDK: $sdk"
Write-Host "NDK: $env:ANDROID_NDK_HOME"

rustup target add aarch64-linux-android armv7-linux-androideabi | Out-Null
if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) {
    Step "Installing cargo-ndk"
    cargo install cargo-ndk --locked
    Check "cargo install cargo-ndk"
}

Push-Location $Core
try {
    if (-not $SkipTests) {
        Step "cargo test (Rust core)"
        cargo test
        Check "cargo test"
    }
    Step "cargo ndk -> libkatya_eq.so"
    cargo ndk -t arm64-v8a -t armeabi-v7a --platform 28 -o $JniLibs build --release
    Check "cargo ndk build"
} finally {
    Pop-Location
}
Get-ChildItem $JniLibs -Recurse -Filter *.so | ForEach-Object { Write-Host ("  {0,-40} {1,10:N0} bytes" -f $_.Directory.Name, $_.Length) }

$jdk = @($env:JAVA_HOME, "C:\Program Files\Android\Android Studio\jbr", (Join-Path $env:LOCALAPPDATA "Programs\Android Studio\jbr")) |
    Where-Object { $_ -and (Test-Path (Join-Path $_ "bin\java.exe")) } | Select-Object -First 1
if (-not $jdk) { Fail "JDK 17+ not found (Android Studio bundled JBR or JAVA_HOME)." }
$env:JAVA_HOME = $jdk
$env:PATH = "$jdk\bin;$env:PATH"
Write-Host "JDK: $jdk"

$sdkEsc = $sdk.Replace('\', '\\').Replace(':', '\:')
Set-Content -Path (Join-Path $Android "local.properties") -Value "sdk.dir=$sdkEsc" -Encoding ASCII

$task = if ($Release) { "assembleRelease" } else { "assembleDebug" }
$variant = if ($Release) { "release" } else { "debug" }
Step "Gradle $task"
Push-Location $Android
& (Join-Path $Android "gradlew.bat") $task --console=plain
$code = $LASTEXITCODE
Pop-Location
if ($code -ne 0) { Fail "Gradle $task" }

$apk = Get-ChildItem (Join-Path $Android "app\build\outputs\apk\$variant") -Filter *.apk -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $apk) { Fail "APK not found" }
New-Item -ItemType Directory -Force -Path $Dist | Out-Null
$outApk = Join-Path $Dist "KatyaEQ-$variant.apk"
Copy-Item $apk.FullName $outApk -Force
Write-Host ("`nAPK ready: {0} ({1:N2} MB)" -f $outApk, ($apk.Length / 1MB)) -ForegroundColor Green

if ($Install) {
    $adb = Join-Path $sdk "platform-tools\adb.exe"
    if (-not (Test-Path $adb)) { Fail "adb not found" }
    & $adb install -r $outApk
    Check "adb install"
}
