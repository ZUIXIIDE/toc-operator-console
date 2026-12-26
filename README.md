# TOC Operator Console (Ready or Not)

**Version 1.0.0** · Created by **ZUIXIIDE** · **All Rights Reserved (Personal, Non-Commercial Use Only)**

A 100% client-side Ready or Not companion mod that turns a second monitor, Discord Screen Share, or a friend's web browser into a live **Multi-Floor TOC Tactical Map & Command Console** — with zero `.pak` modifications, full vanilla multiplayer compatibility, and zero in-game hotkeys.

> **License Notice:** This repository is **source-available** for transparency and build verification. All Rights Reserved — free for personal, non-commercial use only. You may **not** sell, resell, include in paid mod packs/paywalls, or redistribute/re-upload without prior permission from ZUIXIIDE. See [LICENSE](LICENSE).

## Repository Structure

- `crates/operator-ipc/` — Shared memory layout (`Local\RoNOperatorMapShm_v7`) and JSON telemetry protocol shared between the capture bridge and desktop console.
- `crates/operator-bridge/` — Native Rust DLL (`ron_operator_bridge.dll`) loaded by UE4SS inside Ready or Not (DX11/DX12) to copy orthographic scene-capture textures into local shared memory.
- `crates/operator-console/` — Standalone Rust (`eframe`/`egui`) desktop app (`TOCOperatorConsole.exe`) + embedded local web viewer (`web/index.html`, port `8765`). Makes no external/internet requests.
- `ue4ss-mod/RoNOperator/` — Client-side UE4SS Lua scripts (`main.lua`, `config.lua`, `map_extractor.lua`, `json.lua`, `enabled.txt`).
- `scripts/build.ps1` — Builds both Rust release binaries and packages the two Nexus Mods release archives in `dist/nexus/`.

## Building from Source (Windows)

### Prerequisites
- [Rust (stable MSVC toolchain)](https://rustup.rs/)
- Visual Studio 2022 C++ Build Tools + Windows 10/11 SDK (`rc.exe`)

### Build & Verify

```powershell
# 1. Run unit tests (13 tests across all 3 crates)
cargo test --workspace

# 2. Build release binaries
cargo build --release --workspace
```

Compiled outputs:
- `target\release\TOCOperatorConsole.exe`
- `target\release\ron_operator_bridge.dll`

To also package the release archives (`TOCOperatorMod-v1.0.0-UE4SS.zip` and `TOCOperatorConsole-v1.0.0-App.zip`) into `dist\nexus\`:

```powershell
.\scripts\build.ps1
```

## Testing Offline (Demo Mode)

You can preview the console without launching Ready or Not:

```powershell
.\target\release\TOCOperatorConsole.exe --demo
```
