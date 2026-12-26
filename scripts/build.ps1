# Builds the Rust capture bridge DLL and standalone TOC Operator Console EXE,
# stages the local bundle in ./dist/, and packages Nexus Mods + Vortex release zips in ./dist/nexus/
$ErrorActionPreference = "Stop"

$Version = "1.0.0"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root
try {
    Write-Host "==> Building Rust workspace (release v$Version)..." -ForegroundColor Cyan
    cargo build --release --workspace
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $DistDir  = Join-Path $Root "dist"
    $ModOut   = Join-Path $DistDir "RoNOperator"
    $NexusDir = Join-Path $DistDir "nexus"

    if (Test-Path $ModOut) {
        Remove-Item -Recurse -Force $ModOut
    }
    New-Item -ItemType Directory -Path $ModOut -Force | Out-Null

    # Stage clean UE4SS Lua mod scripts + enabled.txt (whitelist only production files)
    $ModSrc = Join-Path $Root "ue4ss-mod\RoNOperator"
    Copy-Item -Force (Join-Path $ModSrc "enabled.txt") (Join-Path $ModOut "enabled.txt")
    $ScriptsOut = Join-Path $ModOut "Scripts"
    New-Item -ItemType Directory -Path $ScriptsOut -Force | Out-Null
    foreach ($lua in @("main.lua", "config.lua", "map_extractor.lua", "json.lua")) {
        $srcFile = Join-Path $ModSrc "Scripts\$lua"
        if (-not (Test-Path $srcFile)) {
            throw "Missing required Lua script: $srcFile"
        }
        Copy-Item -Force $srcFile (Join-Path $ScriptsOut $lua)
    }

    # Stage native DX11/DX12 capture bridge DLL alongside the mod folder
    $BridgeDll = Join-Path $Root "target\release\ron_operator_bridge.dll"
    if (-not (Test-Path $BridgeDll)) {
        throw "Missing compiled bridge DLL at $BridgeDll"
    }
    Copy-Item -Force $BridgeDll (Join-Path $ModOut "ron_operator_bridge.dll")

    # Stage standalone TOC Operator Console desktop app (remove old exe name if present)
    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $DistDir "RoNOperatorConsole.exe")
    $ConsoleExe = Join-Path $Root "target\release\TOCOperatorConsole.exe"
    if (-not (Test-Path $ConsoleExe)) {
        throw "Missing compiled TOC Operator Console EXE at $ConsoleExe"
    }
    $DistExe = Join-Path $DistDir "TOCOperatorConsole.exe"
    try {
        Copy-Item -Force $ConsoleExe $DistExe
    } catch {
        Write-Host "  (Note: TOCOperatorConsole.exe is currently open; close it before copying if console code changed.)" -ForegroundColor Yellow
    }

    # ------------------------------------------------------------------
    # Package Nexus Mods & Vortex release archives in ./dist/nexus/
    # (Zero .bat / .ps1 scripts inside archives)
    # ------------------------------------------------------------------
    Write-Host "==> Packaging Nexus Mods / Vortex release archives..." -ForegroundColor Cyan
    if (Test-Path $NexusDir) {
        Remove-Item -Recurse -Force $NexusDir
    }
    New-Item -ItemType Directory -Path $NexusDir -Force | Out-Null

    Add-Type -AssemblyName System.IO.Compression.FileSystem

    # 1. Vortex & Manual Game Mod Archive: TOCOperatorMod-v1.0.0-UE4SS.zip
    $StageModRoot = Join-Path $NexusDir "_stage_mod"
    $StageModDest = Join-Path $StageModRoot "ReadyOrNot\Binaries\Win64\ue4ss\Mods\RoNOperator"
    New-Item -ItemType Directory -Path $StageModDest -Force | Out-Null
    Copy-Item -Recurse -Force (Join-Path $ModOut "*") $StageModDest
    Copy-Item -Force (Join-Path $Root "LICENSE") (Join-Path $StageModDest "LICENSE.txt")

    $ModZip = Join-Path $NexusDir "TOCOperatorMod-v$Version-UE4SS.zip"
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $StageModRoot,
        $ModZip,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $false
    )
    Remove-Item -Recurse -Force $StageModRoot

    # 2. Standalone Desktop Console Archive: TOCOperatorConsole-v1.0.0-App.zip
    $StageAppRoot = Join-Path $NexusDir "_stage_app"
    New-Item -ItemType Directory -Path $StageAppRoot -Force | Out-Null
    Copy-Item -Force $ConsoleExe (Join-Path $StageAppRoot "TOCOperatorConsole.exe")
    Copy-Item -Force (Join-Path $Root "docs\README_RELEASE.txt") (Join-Path $StageAppRoot "README.txt")
    Copy-Item -Force (Join-Path $Root "LICENSE") (Join-Path $StageAppRoot "LICENSE.txt")

    $AppZip = Join-Path $NexusDir "TOCOperatorConsole-v$Version-App.zip"
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $StageAppRoot,
        $AppZip,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $false
    )
    Remove-Item -Recurse -Force $StageAppRoot

    # 3. Copy Nexus Mods BBCode description if present
    $BbcodeSrc = Join-Path $Root "docs\NEXUS_DESCRIPTION.bbcode"
    $BbcodeOut = Join-Path $NexusDir "NEXUS_DESCRIPTION.bbcode"
    if (Test-Path $BbcodeSrc) {
        Copy-Item -Force $BbcodeSrc $BbcodeOut
    }

    Write-Host ""
    Write-Host "Build & Nexus packaging complete (v$Version)!" -ForegroundColor Green
    Write-Host "  Local UE4SS Mod  : $ModOut"
    Write-Host "  Local Console    : $DistExe"
    Write-Host "  Nexus Mod Zip    : $ModZip"
    Write-Host "  Nexus App Zip    : $AppZip"
    if (Test-Path $BbcodeOut) {
        Write-Host "  Nexus BBCode     : $BbcodeOut"
    }
} finally {
    Pop-Location
}
