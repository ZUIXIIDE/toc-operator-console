-- RoN TOC Operator Mod (v3 Map-Only Command Console) — UE4SS Lua Entry Point
-- 100% client-side: no .pak modifications, full vanilla multiplayer compatibility.
-- Driven purely by native derived-class GameThread hooks (zero LoopAsync / ExecuteInGameThread)
-- to avoid UE4SS's m_engine_tick_actions / Lua::Registry concurrency crash.

local function get_script_dir()
    local src = debug.getinfo(1, "S").source
    if src:sub(1, 1) == "@" then
        src = src:sub(2)
    end
    return src:match("^(.*)[\\/][^\\/]+$") or "."
end

local SCRIPT_DIR = get_script_dir()
local MOD_DIR = SCRIPT_DIR:match("^(.*)[\\/][^\\/]+$") or SCRIPT_DIR
package.path = SCRIPT_DIR .. "\\?.lua;" .. package.path

local config = require("config")
local json = require("json")
local map_extractor = require("map_extractor")

local PIPE_PATH = "\\\\.\\pipe\\RoNOperatorControl"
local CMD_FILE_PATH = MOD_DIR .. "\\ron_operator_cmd.txt"

local pipe_handle = nil
local bridge_loaded = false
local probe_sent = false
local first_tick_logged = false
local mission_start_clock = os.clock()

-- Single-threaded native GameThread scheduler state
local in_tick = false
local pending_rescan = false
local resume_after_clock = 0.0
local last_tick_clock = 0.0
local last_roster_clock = 0.0
local last_door_clock = 0.0
local last_entity_clock = 0.0
local last_objective_clock = 0.0
local last_world_sync_clock = 0.0
local last_cmd_poll_clock = 0.0
local hooked_functions = {}

-- Last processed 2-way command mailbox sequence from Desktop Console / Web App
local last_cmd_seq = -1
local last_recapture_seq = 0
local last_rescan_seq = 0

local function log(msg)
    if config.debug_log then
        print("[RoNOperator] " .. msg .. "\n")
    end
end

local function safe_valid(obj)
    return obj ~= nil and obj:IsValid()
end

local function load_bridge_dll()
    if bridge_loaded then return true end
    local dll_path = MOD_DIR .. "\\ron_operator_bridge.dll"
    local fn, err = package.loadlib(dll_path, "ron_operator_bridge_noop")
    if fn then
        pcall(fn)
        bridge_loaded = true
        log("Loaded native DirectX map bridge: " .. dll_path)
        return true
    else
        print("[RoNOperator][ERROR] Failed to load " .. dll_path .. ": " .. tostring(err) .. "\n")
        return false
    end
end

local function send_msg(tbl)
    if not bridge_loaded then return false end
    if not pipe_handle then
        pipe_handle = io.open(PIPE_PATH, "wb")
    end
    if not pipe_handle then
        return false
    end
    local ok = pcall(function()
        pipe_handle:write(json.encode(tbl) .. "\n")
        pipe_handle:flush()
    end)
    if not ok then
        pcall(function() pipe_handle:close() end)
        pipe_handle = nil
        return false
    end
    return true
end

local function ensure_probe_sent()
    if probe_sent then return true end
    local probe_rt, pw, ph = map_extractor.ensure_probe_rt()
    if probe_rt then
        if send_msg({
            type = "probe",
            rt_addr = probe_rt:GetAddress(),
            width = pw,
            height = ph,
        }) then
            probe_sent = true
            log(string.format("Sent UE5.3 probe (RT 0x%X, %dx%d)", probe_rt:GetAddress(), pw, ph))
            return true
        end
    end
    return false
end

local function poll_console_commands()
    local f = io.open(CMD_FILE_PATH, "r")
    if not f then return end
    local kv = {}
    for line in f:lines() do
        local k, v = line:match("^([%w_]+)=(%-?%d+)$")
        if k and v then
            kv[k] = tonumber(v)
        end
    end
    f:close()

    local seq = kv.seq
    if not seq or seq == last_cmd_seq then
        return
    end
    last_cmd_seq = seq

    local need_recapture = false
    if kv.mode ~= nil and kv.mode ~= map_extractor.visual_mode then
        map_extractor.visual_mode = (kv.mode == 1) and 1 or 0
        need_recapture = true
    end
    if kv.slice ~= nil then
        local clamped = math.max(140, math.min(420, kv.slice))
        if clamped ~= map_extractor.slice_height_cm then
            map_extractor.slice_height_cm = clamped
            need_recapture = true
        end
    end
    if kv.hd ~= nil then
        local hd_bool = (kv.hd == 1)
        if hd_bool ~= map_extractor.hd_stitch then
            map_extractor.hd_stitch = hd_bool
            need_recapture = true
        end
    end
    if kv.exposure ~= nil then
        local ev = math.max(-5.0, math.min(5.0, kv.exposure / 10.0))
        if math.abs(ev - (map_extractor.exposure_ev or 0.0)) > 0.01 then
            map_extractor.exposure_ev = ev
            need_recapture = true
        end
    end
    if kv.recapture ~= nil and kv.recapture ~= last_recapture_seq then
        last_recapture_seq = kv.recapture
        need_recapture = true
    end
    if kv.rescan ~= nil and kv.rescan ~= last_rescan_seq then
        last_rescan_seq = kv.rescan
        pending_rescan = true
        return
    end

    if need_recapture then
        log(string.format(
            "Applied 2-way TOC command (mode=%d, slice=%dcm, hd=%s, ev=%.1f) -> re-capturing %d floor(s)",
            map_extractor.visual_mode,
            map_extractor.slice_height_cm,
            tostring(map_extractor.hd_stitch),
            map_extractor.exposure_ev or -0.5,
            #map_extractor.floors
        ))
        map_extractor.queue_all_floor_captures()
    end
end

local function clear_local_state()
    send_msg({ type = "clear_world" })
    map_extractor.clear()
    probe_sent = false
    mission_start_clock = os.clock()
end

local function perform_full_scan()
    map_extractor.get_current_mission_name()
    ensure_probe_sent()
    map_extractor.refresh_roster()
    map_extractor.discover_doors_if_needed(true)
    local officers = map_extractor.collect_officers_telemetry()
    map_extractor.recompute_floors_and_bounds(officers)
    map_extractor.refresh_doors_telemetry()
    map_extractor.refresh_entity_roster()
    map_extractor.collect_entities_telemetry()
    map_extractor.refresh_objectives_telemetry()
    map_extractor.queue_all_floor_captures()
    log(string.format(
        "World scan [%s]: %d officer(s), %d door(s), %d floor(s), %d objective(s)",
        map_extractor.mission_name,
        #officers,
        #map_extractor.doors_cache,
        #map_extractor.floors,
        #map_extractor.objectives_telemetry
    ))
end

local function on_game_tick(now)
    if not first_tick_logged then
        first_tick_logged = true
        log("Native GameThread tick active (TOC Operator Mod v1.0.0)!")
    end

    if pending_rescan then
        pending_rescan = false
        clear_local_state()
        perform_full_scan()
        last_roster_clock = now
        return
    end

    if now < resume_after_clock then
        return
    end

    -- 1. Poll 2-way Console/Web commands (Unlit/Lit, Slice Height, HD 2x2, Re-Capture, Rescan)
    if (now - last_cmd_poll_clock) >= ((config.command_poll_interval_ms or 200) / 1000.0) then
        last_cmd_poll_clock = now
        poll_console_commands()
    end

    -- 2. Periodic squad & door discovery + multi-floor auto-framing
    if (now - last_roster_clock) >= ((config.roster_scan_interval_ms or 2000) / 1000.0) then
        last_roster_clock = now
        map_extractor.get_current_mission_name()
        ensure_probe_sent()
        map_extractor.refresh_roster()
        local doors_changed = map_extractor.discover_doors_if_needed(false)
        local officers = map_extractor.collect_officers_telemetry()
        local layout_changed = map_extractor.recompute_floors_and_bounds(officers)
        if doors_changed or layout_changed or (not map_extractor.floors_captured_once and #map_extractor.floors > 0) then
            map_extractor.queue_all_floor_captures()
        end
    end

    -- 3. Step queued multi-floor orthographic captures (zero FPS impact when idle!)
    local cap_msg = map_extractor.step_capture_queue(now)
    if cap_msg then
        send_msg(cap_msg)
    end

    -- 4. Refresh live door states, entity actor roster, and mission objectives
    if (now - last_door_clock) >= ((config.door_scan_interval_ms or 450) / 1000.0) then
        last_door_clock = now
        map_extractor.refresh_doors_telemetry()
    end
    if (now - last_entity_clock) >= ((config.entity_scan_interval_ms or 1500) / 1000.0) then
        last_entity_clock = now
        map_extractor.refresh_entity_roster()
    end
    if (now - last_objective_clock) >= ((config.objective_scan_interval_ms or 1200) / 1000.0) then
        last_objective_clock = now
        map_extractor.refresh_objectives_telemetry()
    end

    -- 5. High-frequency (16.6 Hz) WorldSync telemetry stream (officers + entities sampled together!)
    if (now - last_world_sync_clock) >= ((config.world_sync_interval_ms or 60) / 1000.0) then
        last_world_sync_clock = now
        local officers = map_extractor.collect_officers_telemetry()
        local entities = map_extractor.collect_entities_telemetry()
        if #officers > 0 or #map_extractor.doors_telemetry > 0 then
            send_msg({
                type = "world_sync",
                mission_name = map_extractor.mission_name,
                mission_elapsed_sec = now - mission_start_clock,
                floors_meta = map_extractor.floors,
                officers = officers,
                doors = map_extractor.doors_telemetry,
                entities = entities,
                objectives = map_extractor.objectives_telemetry,
            })
        end
    end
end

local tick_interval_sec = 0.030 -- ~33 Hz max Lua scheduler rate (lightweight, zero camera overhead)

local function on_native_frame()
    if in_tick then
        return
    end
    local now = os.clock()
    if (now - last_tick_clock) < tick_interval_sec then
        return
    end
    last_tick_clock = now
    in_tick = true
    local ok, err = pcall(on_game_tick, now)
    in_tick = false
    if not ok then
        print("[RoNOperator][WARN] GameThread tick error: " .. tostring(err) .. "\n")
    end
end

local function try_hook_object_class_fn(obj, fn_name)
    if not safe_valid(obj) then return false end
    local ok_c, cls = pcall(function() return obj:GetClass() end)
    if not ok_c or not safe_valid(cls) then return false end
    local ok_n, full = pcall(function() return cls:GetFullName() end)
    if not ok_n or type(full) ~= "string" then return false end

    local cls_path = full:match("%s+(.+)$") or full
    local fn_path = cls_path .. ":" .. fn_name
    if hooked_functions[fn_path] then
        return true
    end

    local fn_obj = StaticFindObject(fn_path)
    if not safe_valid(fn_obj) then
        return false
    end

    local ok_h = pcall(function()
        RegisterHook(fn_path, on_native_frame)
    end)
    if ok_h then
        hooked_functions[fn_path] = true
        log("Hooked derived GameThread tick: " .. fn_path)
        return true
    end
    return false
end

local function attach_derived_tick_hooks(pc, pawn)
    local hooked_any = false
    if safe_valid(pawn) then
        hooked_any = try_hook_object_class_fn(pawn, "ReceiveTick") or hooked_any
    end
    if safe_valid(pc) then
        hooked_any = try_hook_object_class_fn(pc, "ReceiveTick") or hooked_any
        local ok_h, hud = pcall(function() return pc.MyHUD end)
        if ok_h and safe_valid(hud) then
            hooked_any = try_hook_object_class_fn(hud, "ReceiveDrawHUD") or hooked_any
            hooked_any = try_hook_object_class_fn(hud, "ReceiveTick") or hooked_any
        end
    end
    local widgets = FindAllOf("UserWidget")
    if widgets then
        local added = 0
        for _, w in ipairs(widgets) do
            if added >= 3 then break end
            if safe_valid(w) and try_hook_object_class_fn(w, "Tick") then
                added = added + 1
                hooked_any = true
            end
        end
    end
    return hooked_any
end

-- Boot sequence
log("Initializing TOC Operator Mod v1.0.0...")
load_bridge_dll()

-- Level transition & Pawn spawn hook (runs natively on GameThread)
pcall(function()
    RegisterHook("/Script/Engine.PlayerController:ClientRestart", function(Context, NewPawn)
        clear_local_state()
        local pc = nil
        local pawn = nil
        pcall(function() pc = Context:get() end)
        pcall(function() pawn = NewPawn:get() end)

        attach_derived_tick_hooks(pc, pawn)

        -- Allow doors/AI/objectives 1.2s to finish spawning before auto-framing building & capturing floors
        resume_after_clock = os.clock() + 1.2
        last_roster_clock = 0.0
        pcall(function()
            ensure_probe_sent()
        end)
    end)
end)

log("TOC Operator Mod v1.0.0 ready.")
