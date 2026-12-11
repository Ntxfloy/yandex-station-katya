<#
  Katya Cast & Control - one-command build:
    1) cargo test (host)            -> rust_core unit tests on the PC, no emulator
    2) cargo ndk                    -> libkatya_core.so for arm64-v8a + armeabi-v7a (minSdk 26)
    3) Gradle (wrapper bootstrap)   -> APK in 6_Android_App\dist\

  Usage (PowerShell 5.1+ or 7):
    .\build_android.ps1                      # tests + .so + debug APK
    .\build_android.ps1 -Release             # release APK (R8-minified, signed with the debug key)
    .\build_android.ps1 -SkipTests -Install  # skip cargo test, then 'adb install -r'
    .\build_android.ps1 -RustOnly            # only tests + .so

  If script execution is blocked:  powershell -ExecutionPolicy Bypass -File .\build_android.ps1
#>
param(
    [switch]$Release,
    [switch]$SkipTests,
    [switch]$RustOnly,
    [switch]$Install,
    [string]$GradleVersion = "8.11.1"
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

# ---------------------------------------------------------------- Rust toolchain
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Fail "cargo not found. Install Rust from https://rustup.rs and re-run." }

# ---------------------------------------------------------------- Android SDK / NDK
$sdk = @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, (Join-Path $env:LOCALAPPDATA "Android\Sdk")) |
    Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $sdk) { Fail "Android SDK not found. Install Android Studio or set ANDROID_HOME." }
$env:ANDROID_HOME = $sdk
$env:ANDROID_SDK_ROOT = $sdk

if (-not $env:ANDROID_NDK_HOME -or -not (Test-Path $env:ANDROID_NDK_HOME)) {
    $ndkRoot = Join-Path $sdk "ndk"
    $ndk = $null
    if (Test-Path $ndkRoot) {
        $ndk = Get-ChildItem $ndkRoot -Directory |
            Where-Object { $_.Name -match '^\d+(\.\d+)*$' } |
            Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    }
    if (-not $ndk) { Fail "Android NDK not found. Android Studio > SDK Manager > SDK Tools > 'NDK (Side by side)'." }
    $env:ANDROID_NDK_HOME = $ndk.FullName
}
Write-Host "SDK: $sdk"
Write-Host "NDK: $env:ANDROID_NDK_HOME"

Step "Rust targets for Android"
rustup target add aarch64-linux-android armv7-linux-androideabi
Check "rustup target add"

if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) {
    Step "Installing cargo-ndk"
    cargo install cargo-ndk --locked
    Check "cargo install cargo-ndk"
}

Push-Location $Core
try {
    if (-not $SkipTests) {
        Step "cargo test (rust_core on the host PC)"
        cargo test
        Check "cargo test"
    }
    Step "cargo ndk -> libkatya_core.so (arm64-v8a, armeabi-v7a)"
    cargo ndk -t arm64-v8a -t armeabi-v7a --platform 26 -o $JniLibs build --release
    Check "cargo ndk build"
} finally {
    Pop-Location
}

Get-ChildItem $JniLibs -Recurse -Filter *.so | ForEach-Object {
    Write-Host ("  {0,-48} {1,10:N0} bytes" -f $_.FullName.Substring($Root.Length + 1), $_.Length)
}

# 16 KB page alignment check (Android 15+ / Google Play requirement for arm64)
$readelf = Get-ChildItem (Join-Path $env:ANDROID_NDK_HOME "toolchains\llvm\prebuilt") -Recurse -Filter "llvm-readelf.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
$so64 = Join-Path $JniLibs "arm64-v8a\libkatya_core.so"
if ($readelf -and (Test-Path $so64)) {
    $load = & $readelf.FullName -lW $so64 | Select-String "^\s+LOAD" | Select-Object -First 1
    if ($load) {
        $align = ($load.ToString().Trim() -split '\s+')[-1]
        Write-Host "  arm64 LOAD segment alignment: $align (0x4000 = 16 KB ready)"
    }
}

if ($RustOnly) { Write-Host "`nRust core ready." -ForegroundColor Green; exit 0 }

# ---------------------------------------------------------------- JDK 17+
function Get-JavaMajor([string]$javaExe) {
    try {
        $line = (& $javaExe -version 2>&1 | Select-Object -First 1).ToString()
        if ($line -match '"(\d+)(\.(\d+))?') {
            $maj = [int]$Matches[1]
            if ($maj -eq 1) { return [int]$Matches[3] }
            return $maj
        }
    } catch { }
    return 0
}
$jdkCandidates = @(
    $env:JAVA_HOME,
    "C:\Program Files\Android\Android Studio\jbr",
    (Join-Path $env:LOCALAPPDATA "Programs\Android Studio\jbr"),
    "C:\Program Files\Android\Android Studio\jre"
)
$jdk = $jdkCandidates | Where-Object {
    $_ -and (Test-Path (Join-Path $_ "bin\java.exe")) -and ((Get-JavaMajor (Join-Path $_ "bin\java.exe")) -ge 17)
} | Select-Object -First 1
if (-not $jdk) { Fail "JDK 17+ not found. Install Android Studio (bundled JBR) or set JAVA_HOME to a JDK 17/21." }
$env:JAVA_HOME = $jdk
$env:PATH = "$jdk\bin;$env:PATH"
Write-Host "JDK: $jdk"

# ---------------------------------------------------------------- local.properties
$sdkEsc = $sdk.Replace('\', '\\').Replace(':', '\:')
Set-Content -Path (Join-Path $Android "local.properties") -Value "sdk.dir=$sdkEsc" -Encoding ASCII

# ---------------------------------------------------------------- Gradle wrapper bootstrap
$gradlew = Join-Path $Android "gradlew.bat"
$wrapperJar = Join-Path $Android "gradle\wrapper\gradle-wrapper.jar"
if (-not (Test-Path $gradlew) -or -not (Test-Path $wrapperJar)) {
    Step "Bootstrapping Gradle $GradleVersion wrapper"
    $boot = Join-Path $env:USERPROFILE ".gradle\katya-bootstrap"
    $gHome = Join-Path $boot "gradle-$GradleVersion"
    $gBat = Join-Path $gHome "bin\gradle.bat"
    if (-not (Test-Path $gBat)) {
        New-Item -ItemType Directory -Force -Path $boot | Out-Null
        $zip = Join-Path $boot "gradle-$GradleVersion-bin.zip"
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Write-Host "Downloading gradle-$GradleVersion-bin.zip ..."
        Invoke-WebRequest -UseBasicParsing -Uri "https://services.gradle.org/distributions/gradle-$GradleVersion-bin.zip" -OutFile $zip
        Expand-Archive -Path $zip -DestinationPath $boot -Force
    }
    $gen = Join-Path $boot "wrapper-gen"
    Remove-Item -Recurse -Force $gen -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $gen | Out-Null
    Set-Content -Path (Join-Path $gen "settings.gradle") -Value "rootProject.name = 'wrapper-gen'" -Encoding ASCII
    Push-Location $gen
    & $gBat wrapper --gradle-version $GradleVersion --distribution-type bin --no-daemon -q
    $code = $LASTEXITCODE
    Pop-Location
    if ($code -ne 0) { Fail "gradle wrapper generation failed" }
    Copy-Item (Join-Path $gen "gradlew"), (Join-Path $gen "gradlew.bat") $Android -Force
    New-Item -ItemType Directory -Force -Path (Join-Path $Android "gradle\wrapper") | Out-Null
    Copy-Item (Join-Path $gen "gradle\wrapper\gradle-wrapper.jar") $wrapperJar -Force
}

# ---------------------------------------------------------------- APK
$task = if ($Release) { "assembleRelease" } else { "assembleDebug" }
$variant = if ($Release) { "release" } else { "debug" }
Step "Gradle $task"
Push-Location $Android
& $gradlew $task --console=plain
$code = $LASTEXITCODE
Pop-Location
if ($code -ne 0) { Fail "Gradle $task" }

$apk = Get-ChildItem (Join-Path $Android "app\build\outputs\apk\$variant") -Filter *.apk -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $apk) { Fail "APK not found in app\build\outputs\apk\$variant" }
New-Item -ItemType Directory -Force -Path $Dist | Out-Null
$outApk = Join-Path $Dist "KatyaCast-$variant.apk"
Copy-Item $apk.FullName $outApk -Force
Write-Host ("`nAPK ready: {0} ({1:N2} MB)" -f $outApk, ($apk.Length / 1MB)) -ForegroundColor Green

if ($Install) {
    $adb = Join-Path $sdk "platform-tools\adb.exe"
    if (-not (Test-Path $adb)) { Fail "adb not found in $sdk\platform-tools" }
    Step "adb install -r"
    & $adb install -r $outApk
    Check "adb install"
}
