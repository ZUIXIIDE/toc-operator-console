====================================================================
  TOC OPERATOR CONSOLE v1.0.0  —  Ready or Not Tactical Map Mod
  Author : ZUIXIIDE
  License: All Rights Reserved — Personal, Non-Commercial Use Only
           (No selling, paywalls, or unauthorized re-uploads. See LICENSE.txt)
====================================================================

Live Multi-Floor Tactical Map & TOC Command Console for Ready or Not
(DX12 & DX11), with synced Browser Operator sharing on port 8765.

- 100% CLIENT-SIDE: Zero .pak modifications. Vanilla friends can join
  your lobby, and you can join vanilla lobbies, without installing
  anything on their end.
- ZERO ONGOING FPS IMPACT: Captures each floor only on demand.
- NO IN-GAME HOTKEYS: Does not bind or conflict with any in-game keys.

--------------------------------------------------------------------
1. REQUIREMENTS
--------------------------------------------------------------------
- Ready or Not (Steam, Unreal Engine 5.3, DX12 or DX11)
- UE4SS v3 (RE-UE4SS for UE 5.3) installed in:
    <Steam>\steamapps\common\Ready Or Not\ReadyOrNot\Binaries\Win64\
  Download UE4SS from: https://github.com/UE4SS-RE/RE-UE4SS/releases
- TOCOperatorMod-v1.0.0-UE4SS.zip installed into Ready or Not

--------------------------------------------------------------------
2. INSTALLATION
--------------------------------------------------------------------
A) Game Mod (TOCOperatorMod-v1.0.0-UE4SS.zip):
   - Vortex Mod Manager: Click "Mod Manager Download" / drop the zip
     into Vortex and Enable & Deploy.
   - Manual Install: Extract TOCOperatorMod-v1.0.0-UE4SS.zip directly
     into your Ready or Not root folder:
       <Steam>\steamapps\common\Ready Or Not\
     Verify this file exists after extracting:
       ReadyOrNot\Binaries\Win64\ue4ss\Mods\RoNOperator\Scripts\main.lua

B) Desktop Console (this archive):
   - Extract TOCOperatorConsole.exe anywhere on your PC (e.g. Desktop
     or a dedicated folder). No installation required.

--------------------------------------------------------------------
3. HOW TO USE
--------------------------------------------------------------------
1. Launch Ready or Not via Steam (DX12 or DX11).
2. Run TOCOperatorConsole.exe (it stays in STANDBY until a level loads).
   Tip: You can also preview offline anytime by launching:
     TOCOperatorConsole.exe --demo
3. Discord Screen Share:
   - In Discord, click Share Screen -> Applications -> TOC Operator Console.
4. Browser Operator Mode (for a friend to control their own view):
   - Click "Share Web" in the top-right of TOC Operator Console to copy
     your http://<your-ip>:8765 link (over LAN, Tailscale, Hamachi, etc.).
   - Click "PIN: OFF" to enable an optional 4-digit PIN before browser
     guests can draw, place pins, or trigger map refreshes.
   - Desktop and Web viewers independently select 2K/4K, Realistic/
     Blueprint, filters, layers, floor, zoom, and pan while staying
     synced on tactical drawings and pins.

--------------------------------------------------------------------
4. CONSOLE & WEB SHORTCUTS
--------------------------------------------------------------------
  Mouse Wheel       : Zoom in / out at cursor
  Left-Drag (Pan)   : Pan map (Middle/Right-drag always pans)
  Right-Click Pin   : Remove that pin immediately
  Right-Click Note  : Clear the Custom Note text box
  Ctrl + Z          : Undo last drawing or pin on current floor
  F                 : Toggle Follow Squad (same floor)
  R  or  0          : Reset zoom & Fit full building
  Esc               : Return to Pan tool

--------------------------------------------------------------------
5. SMARTSCREEN / ANTIVIRUS NOTE
--------------------------------------------------------------------
Because TOCOperatorConsole.exe and ron_operator_bridge.dll are
independent community-made binaries without a paid Authenticode
certificate, Windows SmartScreen or some antivirus tools may show an
"Unknown publisher" warning on first launch. Click "More info" ->
"Run anyway" if prompted.
