-- RoN TOC Operator Mod (v3): Multi-Floor Full-Building Orthographic Map + World Intel Scanner
-- Zero helmet-cam rendering -> zero ongoing gameplay FPS impact.
-- Auto-frames the entire playable building from level doors + squad spawns, clusters distinct
-- floor elevations (B1 / 1F / 2F / 3F...), captures clean top-down orthographic slices, and
-- streams live officers, doors, Fair TOC entities, and mission objectives.
local config = require("config")

local M = {
    mission_name = "HQ",
    officers_cache = {},   -- { addr, actor, callsign, team_id, is_local, is_ai }
    doors_cache = {},      -- { id, actor, wx, wy, wz, yaw, width_cm }
    entities_cache = {},   -- { id, addr, actor, kind } (stable IDs for smooth 16.6 Hz tracking!)
    entity_next_id = 1,
    entity_id_by_addr = {},
    doors_telemetry = {},  -- latest serialized DoorTelemetry[]
    entities_telemetry = {},
    objectives_telemetry = {},
    floors = {},           -- { floor_index, name, z_min, z_max, floor_z }
    map_bounds = nil,      -- { min_x, min_y, max_x, max_y, rotation_deg }

    -- Shared single orthographic capture rig (only fires on-demand per floor)
    probe_rt = nil,
    ortho_owner = nil,
    ortho_comp = nil,
    ortho_rt_2k = nil,
    ortho_rt_4k = nil,

    -- Queued floor capture jobs (spaced 350ms apart so DX11/DX12 3-frame readback completes)
    capture_queue = {},
    last_capture_clock = 0.0,
    floors_captured_once = false,

    -- Live 2-way settings (controlled from Desktop Console or Web App via ron_operator_cmd.txt)
    visual_mode = config.default_visual_mode ~= nil and config.default_visual_mode or 1,
    slice_height_cm = config.default_slice_height_cm or 235,
    hd_stitch = config.default_hd_stitch or false,
    exposure_ev = config.default_exposure_ev or 0.0,
}

local ORTHO_RES_FAST = config.ortho_res_fast or 2048
local ORTHO_RES_HD = config.ortho_res_hd or 4096
local CAPTURE_STEP_INTERVAL_SEC = 0.35
local MAX_FLOORS = 6

local function safe_valid(obj)
    return obj ~= nil and obj:IsValid()
end

local OFFICIAL_MISSION_NAMES = {
    { "lobby", "LSPD Headquarters" },
    { "station", "LSPD Headquarters" },
    { "hq", "LSPD Headquarters" },
    { "gas", "Thank You, Come Again" },
    { "meth", "Twisted Nerve" },
    { "streamer", "23 Megabytes a Second" },
    { "brixley", "The Spider" },
    { "ridgeline", "A Lethal Obsession" },
    { "datacenter", "Sinuous Trail" },
    { "mindjot", "Sinuous Trail" },
    { "hotel", "Ends of the Earth" },
    { "beachfront", "Ends of the Earth" },
    { "dealer", "Ides of March" },
    { "brisa", "Ides of March" },
    { "agency", "Buy Cheap, Buy Twice" },
    { "valley", "Valley of the Dolls" },
    { "campus", "Elephant" },
    { "coyote", "Rust Belt" },
    { "importer", "Rust Belt" },
    { "penthouse", "Sins of the Father" },
    { "postoffice", "Greased Palms" },
    { "postal", "Greased Palms" },
    { "club", "Neon Tomb" },
    { "farm", "Carriers of the Vine" },
    { "vine", "Carriers of the Vine" },
    { "hospital", "Relapse" },
    { "port", "Hide and Seek" },
    { "dorm", "Dormitories" },
    { "narcos", "Narcos" },
    { "lawmaker", "Lawmaker" },
    { "oilrig", "Leviathan" },
    { "yacht", "Mirage at Sea" },
    { "boat", "3 Letter Triad" },
    { "triad", "3 Letter Triad" },
    { "resort", "3 Letter Triad" },
    { "fastfood", "Fast Food" },
}

local function clean_mission_name(raw)
    if not raw or #raw == 0 then
        return "LSPD Headquarters"
    end
    local name = raw:match("([^./\\]+)$") or raw
    name = name:gsub("^RoN_", ""):gsub("_Core$", ""):gsub("_V%d+$", "")
    local low = name:lower()
    for _, entry in ipairs(OFFICIAL_MISSION_NAMES) do
        if low:find(entry[1], 1, true) then
            return entry[2]
        end
    end
    -- Clean fallback for custom modded maps
    name = name:gsub("(%l)(%u)", "%1 %2"):gsub("_", " "):gsub("%s+", " ")
    return name
end

local function clean_weapon_name(raw)
    if not raw or #raw == 0 then
        return ""
    end
    local s = raw:match("([^./\\:]+)$") or raw
    s = s:gsub("_C$", "")
    s = s:gsub("^BP_", ""):gsub("^W_", ""):gsub("^Primary_", ""):gsub("^Secondary_", ""):gsub("^Item_", ""):gsub("^Weapon_", "")
    s = s:gsub("_%d+$", "")
    s = s:gsub("_", " ")
    if #s > 28 then
        s = s:sub(1, 28)
    end
    return s
end

function M.get_world_and_pc()
    local pcs = FindAllOf("PlayerController")
    if not pcs then
        return nil, nil
    end
    for _, pc in ipairs(pcs) do
        if safe_valid(pc) then
            local ok, is_local = pcall(function() return pc:IsLocalPlayerController() end)
            if ok and is_local then
                local ok_w, world = pcall(function() return pc:GetWorld() end)
                if ok_w and safe_valid(world) then
                    return world, pc
                end
            end
        end
    end
    for _, pc in ipairs(pcs) do
        if safe_valid(pc) then
            local ok_w, world = pcall(function() return pc:GetWorld() end)
            if ok_w and safe_valid(world) then
                return world, pc
            end
        end
    end
    return nil, nil
end

function M.get_current_mission_name()
    local world, _ = M.get_world_and_pc()
    if safe_valid(world) then
        local ok_n, n = pcall(function() return world:GetFName():ToString() end)
        if ok_n and n and #n > 0 then
            M.mission_name = clean_mission_name(n)
            return M.mission_name, n
        end
    end
    return M.mission_name, M.mission_name
end

function M.create_render_target(world, width, height)
    local krl = StaticFindObject("/Script/Engine.Default__KismetRenderingLibrary")
    if not safe_valid(krl) then
        return nil
    end
    -- UE 5.3 signature (7 params): WorldContextObject, Width, Height, Format, ClearColor, bAutoGenerateMipMaps, bSupportUAVs
    -- ETextureRenderTargetFormat: 3 = RTF_RGBA8_SRGB, 2 = RTF_RGBA8
    local clear = { R = 0.03, G = 0.04, B = 0.06, A = 1.0 }
    for _, fmt in ipairs({ 3, 2 }) do
        local ok, rt = pcall(function()
            return krl:CreateRenderTarget2D(world, width, height, fmt, clear, false, false)
        end)
        if ok and safe_valid(rt) then
            return rt
        end
        local ok6, rt6 = pcall(function()
            return krl:CreateRenderTarget2D(world, width, height, fmt, clear, false)
        end)
        if ok6 and safe_valid(rt6) then
            return rt6
        end
    end
    return nil
end

function M.ensure_probe_rt()
    local world, _ = M.get_world_and_pc()
    if not safe_valid(world) then
        return nil, 0, 0
    end
    if not safe_valid(M.probe_rt) then
        M.probe_rt = M.create_render_target(world, 257, 131)
        if safe_valid(M.probe_rt) then
            local krl = StaticFindObject("/Script/Engine.Default__KismetRenderingLibrary")
            if safe_valid(krl) then
                pcall(function()
                    krl:ClearRenderTarget2D(world, M.probe_rt, { R = 0.2, G = 0.5, B = 0.8, A = 1.0 })
                end)
            end
        end
    end
    if safe_valid(M.probe_rt) then
        return M.probe_rt, 257, 131
    end
    return nil, 0, 0
end

local function apply_capture_visual_mode(comp)
    if not safe_valid(comp) then return end
    -- ESceneCaptureSource: 7 = SCS_BaseColor (unlit blueprint), 2 = SCS_FinalColorLDR (realistic in-game lit)
    local src = (M.visual_mode == 1) and 2 or 7
    pcall(function() comp.CaptureSource = src end)

    -- Lock exposure & kill Bloom/LensFlares/Vignette on the map capture camera ONLY
    -- (prevents giant white/pink glare clouds on night maps AND eliminates 2x2 HD tile exposure seams)
    pcall(function() comp.PostProcessBlendWeight = 1.0 end)
    pcall(function()
        local pp = comp.PostProcessSettings
        if pp ~= nil then
            pcall(function() pp.bOverride_BloomIntensity = true; pp.BloomIntensity = 0.0 end)
            pcall(function() pp.bOverride_LensFlareIntensity = true; pp.LensFlareIntensity = 0.0 end)
            pcall(function() pp.bOverride_VignetteIntensity = true; pp.VignetteIntensity = 0.0 end)
            pcall(function() pp.bOverride_MotionBlurAmount = true; pp.MotionBlurAmount = 0.0 end)
            -- Lock AutoExposureMinBrightness == AutoExposureMaxBrightness at EV100 = 3.0 (calibrated ~3 stops darker than 0.0
            -- to match real in-game lighting on maps with bright lamps/canopies without 2x2 seams)
            pcall(function() pp.bOverride_AutoExposureMethod = true; pp.AutoExposureMethod = 0 end)
            pcall(function() pp.bOverride_AutoExposureMinBrightness = true; pp.AutoExposureMinBrightness = 3.0 end)
            pcall(function() pp.bOverride_AutoExposureMaxBrightness = true; pp.AutoExposureMaxBrightness = 3.0 end)
            pcall(function() pp.bOverride_AutoExposureSpeedUp = true; pp.AutoExposureSpeedUp = 20.0 end)
            pcall(function() pp.bOverride_AutoExposureSpeedDown = true; pp.AutoExposureSpeedDown = 20.0 end)
            pcall(function() pp.bOverride_AutoExposureBias = true; pp.AutoExposureBias = M.exposure_ev or 0.0 end)
        end
    end)
end

--- Hides ALL 3D players, AI SWAT, suspects, civilians (and their attached weapons/gear)
--- PLUS volumetric/height fog actors from the orthographic map capture camera ONLY.
local function hide_characters_and_fog_for_capture(comp)
    if not safe_valid(comp) then return end
    pcall(function() comp:ClearHiddenComponents() end)

    local function hide_actor_tree(actor)
        if not safe_valid(actor) then return end
        local ok = pcall(function() comp:HideActorComponents(actor, true) end)
        if not ok then
            pcall(function() comp:HideActorComponents(actor) end)
        end
        pcall(function()
            local attached = {}
            actor:GetAttachedActors(attached, true, true)
            if attached then
                for i = 1, #attached do
                    local child = attached[i]
                    if safe_valid(child) then
                        pcall(function() comp:HideActorComponents(child, true) end)
                    end
                end
            end
        end)
    end

    -- 1. Hide every Character (players, AI SWAT, suspects, civilians) so no 3D models bake into the map
    local chars = FindAllOf("Character")
    if chars then
        for _, c in ipairs(chars) do
            hide_actor_tree(c)
        end
    end

    -- 2. Hide ExponentialHeightFog / VolumetricCloud / SkyAtmosphere on the map camera to kill white/pink fog orbs
    for _, fog_cls in ipairs({ "ExponentialHeightFog", "AtmosphericFog", "VolumetricCloud", "SkyAtmosphere" }) do
        local fogs = FindAllOf(fog_cls)
        if fogs then
            for _, f in ipairs(fogs) do
                hide_actor_tree(f)
            end
        end
    end
end

local function get_active_ortho_rt(world)
    if M.hd_stitch then
        if not safe_valid(M.ortho_rt_4k) then
            M.ortho_rt_4k = M.create_render_target(world, ORTHO_RES_HD, ORTHO_RES_HD)
        end
        if safe_valid(M.ortho_rt_4k) then
            return M.ortho_rt_4k, ORTHO_RES_HD
        end
    end
    if not safe_valid(M.ortho_rt_2k) then
        M.ortho_rt_2k = M.create_render_target(world, ORTHO_RES_FAST, ORTHO_RES_FAST)
    end
    if safe_valid(M.ortho_rt_2k) then
        return M.ortho_rt_2k, ORTHO_RES_FAST
    end
    return nil, 0
end

local function ensure_ortho_camera()
    local world, pc = M.get_world_and_pc()
    if not safe_valid(world) or not safe_valid(pc) then
        return false, nil, 0
    end

    local rt, res = get_active_ortho_rt(world)
    if not safe_valid(rt) then
        return false, nil, 0
    end

    if safe_valid(M.ortho_comp) then
        pcall(function() M.ortho_comp.TextureTarget = rt end)
        apply_capture_visual_mode(M.ortho_comp)
        return true, rt, res
    end

    local sc_class = StaticFindObject("/Script/Engine.SceneCaptureComponent2D")
    if not safe_valid(sc_class) then
        return false, nil, 0
    end

    local zero_xf = {
        Rotation = { X = 0.0, Y = 0.0, Z = 0.0, W = 1.0 },
        Translation = { X = 0.0, Y = 0.0, Z = 0.0 },
        Scale3D = { X = 1.0, Y = 1.0, Z = 1.0 },
    }
    -- Use deferred component registration (bDeferredFinish = true) so ShowFlagSettings are populated
    -- BEFORE OnRegister -> UpdateShowFlags() runs in UE 5.3!
    local deferred = true
    local ok, comp = pcall(function()
        return pc:AddComponentByClass(sc_class, true, zero_xf, true)
    end)
    if not ok or not safe_valid(comp) then
        deferred = false
        ok, comp = pcall(function()
            return pc:AddComponentByClass(sc_class, true, zero_xf, false)
        end)
    end
    if not ok or not safe_valid(comp) then
        return false
    end

    pcall(function() comp.TextureTarget = rt end)
    pcall(function() comp.bCaptureEveryFrame = false end)
    pcall(function() comp.bCaptureOnMovement = false end)
    pcall(function() comp.bAlwaysPersistRenderingState = true end)
    -- ECameraProjectionMode::Orthographic = 1
    pcall(function() comp.ProjectionType = 1 end)
    pcall(function() comp.OrthoWidth = 5000.0 end)
    pcall(function() comp.MaxViewDistanceOverride = 4500.0 end)
    pcall(function() comp:SetComponentTickEnabled(false) end)

    -- Disable Fog / VolumetricFog / Bloom / LensFlares / Atmosphere / Vignette / SkeletalMeshes on map camera only
    local ok_sf, err_sf = pcall(function()
        comp.ShowFlagSettings = {
            { ShowFlagName = "Fog", Enabled = false },
            { ShowFlagName = "VolumetricFog", Enabled = false },
            { ShowFlagName = "Atmosphere", Enabled = false },
            { ShowFlagName = "Bloom", Enabled = false },
            { ShowFlagName = "LensFlares", Enabled = false },
            { ShowFlagName = "Vignette", Enabled = false },
            { ShowFlagName = "MotionBlur", Enabled = false },
            { ShowFlagName = "SkeletalMeshes", Enabled = false },
        }
    end)

    apply_capture_visual_mode(comp)

    if deferred then
        local ok_fin = pcall(function()
            pc:FinishAddComponent(comp, true, zero_xf)
        end)
        if not ok_fin then
            pcall(function() comp:RegisterComponent() end)
        end
    end

    if config.debug_log then
        print(string.format(
            "[RoNOperator] Ortho map camera ready (deferred=%s, ShowFlagSettings=%s%s)\n",
            tostring(deferred),
            tostring(ok_sf),
            ok_sf and "" or (" err=" .. tostring(err_sf))
        ))
    end

    M.ortho_owner = pc
    M.ortho_comp = comp
    return true, rt, res
end

--------------------------------------------------------------------------------
-- 1. Squad Officer Discovery & High-Frequency Telemetry (up to 16 officers)
--------------------------------------------------------------------------------

local function extract_callsign(actor, is_ai, ai_idx, fallback_idx)
    if not is_ai then
        local ok_ps, ps = pcall(function() return actor.PlayerState end)
        if ok_ps and safe_valid(ps) then
            local ok_n, name = pcall(function() return ps:GetPlayerName():ToString() end)
            if ok_n and name and #name > 0 then
                return name
            end
        end
    end

    if is_ai then
        local elem = (ai_idx <= 2) and "RED" or "BLUE"
        local num = ((ai_idx - 1) % 2) + 1
        local speech = ""
        pcall(function() speech = actor.SpeechCharacterName:ToString() end)
        if speech and #speech > 0 then
            local clean = speech:gsub("^SWAT", ""):gsub("_", "")
            if #clean > 0 and #clean <= 10 then
                return string.format("%s-%d (%s)", elem, num, clean)
            end
        end
        return string.format("%s-%d", elem, num)
    end

    return string.format("SWAT-%02d", fallback_idx)
end

local function extract_team_id(actor, is_local, is_ai, ai_idx)
    if is_local then
        return 0 -- GOLD / Element Lead
    end
    local ok_t, dt = pcall(function() return actor.DefaultTeam end)
    if ok_t and type(dt) == "number" then
        if dt == 1 then return 1 end -- RED
        if dt == 2 then return 2 end -- BLUE
    end
    if is_ai then
        return (ai_idx <= 2) and 1 or 2
    end
    return 0
end

local function is_swat_officer(actor, local_pawn_addr)
    if not safe_valid(actor) then
        return false, false, false
    end
    local addr = actor:GetAddress()

    local cls_lower = ""
    pcall(function() cls_lower = actor:GetClass():GetFName():ToString():lower() end)
    local obj_name = ""
    pcall(function() obj_name = actor:GetFName():ToString():lower() end)

    if obj_name:find("default__") or cls_lower:find("suspect") or cls_lower:find("civilian") then
        return false, false, false
    end

    -- Never rely on IsLocallyControlled() alone: local host AI SWAT controllers also return true.
    local is_swat_ai_class = cls_lower:find("swat") ~= nil or cls_lower:find("cybernetics") ~= nil
    local is_local = (not is_swat_ai_class) and (local_pawn_addr ~= 0 and addr == local_pawn_addr)
    if (not is_local) and (not is_swat_ai_class) then
        local ok_lv, b_lv = pcall(function() return actor.bIsLocalViewTarget end)
        if ok_lv and b_lv == true then
            is_local = true
        end
    end

    local is_ai = (not is_local) and is_swat_ai_class
    if is_local then
        return config.include_local_player, true, false
    end
    if is_ai then
        return config.include_ai_swat, false, true
    end
    return true, false, false
end

function M.refresh_roster()
    local world, local_pc = M.get_world_and_pc()
    if not safe_valid(world) then
        return false
    end

    local local_pawn_addr = 0
    if safe_valid(local_pc) then
        local ok_p, pawn = pcall(function() return local_pc:K2_GetPawn() end)
        if not (ok_p and safe_valid(pawn)) then
            ok_p, pawn = pcall(function() return local_pc.AcknowledgedPawn end)
        end
        if ok_p and safe_valid(pawn) then
            local_pawn_addr = pawn:GetAddress()
        end
    end

    local candidates = {}
    local seen = {}
    for _, cname in ipairs({ "PlayerCharacter", "SWATCharacter" }) do
        local found = FindAllOf(cname)
        if found then
            for _, actor in ipairs(found) do
                if safe_valid(actor) then
                    local addr = actor:GetAddress()
                    if not seen[addr] then
                        seen[addr] = true
                        local keep, is_local, is_ai = is_swat_officer(actor, local_pawn_addr)
                        if keep then
                            candidates[#candidates + 1] = {
                                addr = addr,
                                actor = actor,
                                is_local = is_local,
                                is_ai = is_ai,
                            }
                        end
                    end
                end
            end
        end
    end

    table.sort(candidates, function(a, b)
        if a.is_local ~= b.is_local then return a.is_local end
        if a.is_ai ~= b.is_ai then return not a.is_ai end
        return a.addr < b.addr
    end)

    local prev_count = #M.officers_cache
    local next_list = {}
    local ai_counter = 0
    local limit = math.min(#candidates, config.max_officers or 16)
    for i = 1, limit do
        local c = candidates[i]
        if c.is_ai then ai_counter = ai_counter + 1 end
        next_list[#next_list + 1] = {
            addr = c.addr,
            actor = c.actor,
            callsign = extract_callsign(c.actor, c.is_ai, ai_counter, i),
            team_id = extract_team_id(c.actor, c.is_local, c.is_ai, ai_counter),
            is_local = c.is_local,
            is_ai = c.is_ai,
        }
    end

    M.officers_cache = next_list
    return #next_list ~= prev_count
end

function M.z_to_floor_index(z)
    if #M.floors <= 1 then
        return 0
    end
    for _, fl in ipairs(M.floors) do
        if z >= fl.z_min and z <= fl.z_max then
            return fl.floor_index
        end
    end
    local best = 0
    local best_d = 1e9
    for _, fl in ipairs(M.floors) do
        local d = math.abs(z - fl.floor_z)
        if d < best_d then
            best_d = d
            best = fl.floor_index
        end
    end
    return best
end

local function extract_weapon_and_gear(actor)
    local weapon_name = ""
    local nvg_on = false
    local wedges = 0

    pcall(function()
        local item = nil
        local ok_g, r = pcall(function() return actor:GetEquippedItem() end)
        if ok_g and safe_valid(r) then item = r end
        if not item then
            local ok_e, r2 = pcall(function() return actor.EquippedItem end)
            if ok_e and safe_valid(r2) then item = r2 end
        end
        if not item then
            local ok_inv, inv = pcall(function() return actor.InventoryComp end)
            if ok_inv and safe_valid(inv) then
                local ok_ei, r3 = pcall(function() return inv.LastEquippedItem end)
                if ok_ei and safe_valid(r3) then item = r3 end
            end
        end
        if safe_valid(item) then
            local ok_cn, cn = pcall(function() return item:GetClass():GetFName():ToString() end)
            if ok_cn and type(cn) == "string" then
                weapon_name = clean_weapon_name(cn)
            end
        end
    end)

    pcall(function()
        if actor.bNVGOn == true or actor.bIsNVGOn == true or actor.bNightVisionOn == true then
            nvg_on = true
        end
    end)

    pcall(function()
        local w = actor.DoorWedges or actor.WedgesRemaining
        if type(w) == "number" and w >= 0 then
            wedges = math.floor(w)
        end
    end)

    return weapon_name, wedges, nvg_on
end

function M.collect_officers_telemetry()
    local out = {}
    for i, entry in ipairs(M.officers_cache) do
        local a = entry.actor
        if safe_valid(a) then
            local wx, wy, wz, yaw = 0.0, 0.0, 0.0, 0.0
            local hp = 100.0
            local status = 0

            pcall(function()
                local loc = a:K2_GetActorLocation()
                if loc and type(loc.X) == "number" and type(loc.Y) == "number" and type(loc.Z) == "number" then
                    wx, wy, wz = loc.X, loc.Y, loc.Z
                end
            end)
            pcall(function()
                local rot = a:GetBaseAimRotation()
                if rot and type(rot.Yaw) == "number" then
                    yaw = rot.Yaw
                end
            end)
            if yaw == 0.0 then
                pcall(function()
                    local rot = a:K2_GetActorRotation()
                    if rot and type(rot.Yaw) == "number" then
                        yaw = rot.Yaw
                    end
                end)
            end
            pcall(function()
                if a:IsDeadOrUnconscious() == true then
                    status = 2
                end
            end)
            pcall(function()
                local hcomp = a.CharacterHealth
                if safe_valid(hcomp) then
                    local cur = hcomp:GetCurrentHealth()
                    local maxh = hcomp:GetMaxHealth()
                    if type(cur) == "number" and type(maxh) == "number" and maxh > 0 then
                        hp = (cur / maxh) * 100.0
                        if hp <= 0.1 then
                            status = 3
                        elseif hp < 75.0 and status == 0 then
                            status = 1
                        end
                    end
                end
            end)

            local weapon_name, wedges, nvg_on = extract_weapon_and_gear(a)

            out[#out + 1] = {
                slot = i - 1,
                callsign = entry.callsign,
                weapon_name = weapon_name,
                team_id = entry.team_id,
                is_local = entry.is_local,
                is_ai = entry.is_ai,
                status = status,
                hp_percent = hp,
                world_x = wx,
                world_y = wy,
                world_z = wz,
                yaw_deg = yaw,
                floor_index = M.z_to_floor_index(wz),
                wedges_count = wedges,
                has_nvg_on = nvg_on,
            }
        end
    end
    return out
end

--------------------------------------------------------------------------------
-- 2. Door Scanner + Full-Building Multi-Floor Elevation Clustering
--------------------------------------------------------------------------------

local function read_door_state_and_trap(actor)
    local state = 0 -- 0=Closed, 1=Open, 2=Locked, 3=Wedged, 4=Breached
    local open_angle_deg = 0.0
    local has_trap = false
    local trap_disarmed = false

    pcall(function()
        if actor.bDestroyed == true or actor.bBroken == true or actor.bIsDestroyed == true
            or actor.bIsBroken == true or actor.bHasBeenBreached == true then
            state = 4
            return
        end
        local b_wedged = (actor.bWedged == true or actor.bIsWedged == true or actor.bHasWedge == true)
        if not b_wedged then
            local ok_w, wedge = pcall(function() return actor.AttachedWedge or actor.Wedge end)
            if ok_w and safe_valid(wedge) then
                b_wedged = true
            end
        end
        if b_wedged then
            state = 3
            return
        end
        if actor.bLocked == true or actor.bIsLocked == true then
            state = 2
            return
        end

        -- Read signed live open angle / normalized amount so open doors swing to the TRUE side & angle
        local raw_ang = actor.OpenAngle or actor.CurrentOpenAngle or actor.TargetOpenAngle
        if type(raw_ang) == "number" and math.abs(raw_ang) > 3.0 then
            open_angle_deg = math.max(-120.0, math.min(120.0, raw_ang))
            state = 1
        else
            local oa = actor.OpenCloseAmount or actor.CurrentOpenAmount or actor.OpenAmount
            if type(oa) == "number" and math.abs(oa) > 0.12 then
                if math.abs(oa) <= 1.5 then
                    open_angle_deg = math.max(-120.0, math.min(120.0, oa * 90.0))
                else
                    open_angle_deg = math.max(-120.0, math.min(120.0, oa))
                end
                state = 1
            end
        end

        if actor.bOpen == true or actor.bIsOpen == true then
            state = 1
        end

        -- Fallback: inspect door leaf mesh relative yaw if bOpen is true but angle property was absent
        if state == 1 and math.abs(open_angle_deg) < 2.0 then
            pcall(function()
                local leaf = actor.DoorStatic or actor.DoorMesh or actor.DoorLeaf or actor.Mesh
                if safe_valid(leaf) then
                    local rel = leaf:K2_GetRelativeRotation()
                    if rel and type(rel.Yaw) == "number" and math.abs(rel.Yaw) > 3.0 then
                        open_angle_deg = math.max(-120.0, math.min(120.0, rel.Yaw))
                    end
                end
            end)
            if math.abs(open_angle_deg) < 2.0 then
                open_angle_deg = 80.0
            end
        end
    end)

    pcall(function()
        local trap = nil
        local ok_t, t1 = pcall(function() return actor.AttachedTrap end)
        if ok_t and safe_valid(t1) then trap = t1 end
        if not trap then
            local ok_t2, t2 = pcall(function() return actor.DoorTrap or actor.Trap end)
            if ok_t2 and safe_valid(t2) then trap = t2 end
        end
        if safe_valid(trap) then
            has_trap = true
            pcall(function()
                if trap.bDisarmed == true or trap.bIsDisarmed == true or trap.bTriggered == true then
                    trap_disarmed = true
                end
            end)
        elseif actor.bHasTrap == true then
            has_trap = true
            if actor.bTrapDisarmed == true then
                trap_disarmed = true
            end
        end
    end)

    return state, open_angle_deg, has_trap, trap_disarmed
end

function M.discover_doors_if_needed(force)
    if (not force) and #M.doors_cache > 0 then
        return false
    end

    local found = FindAllOf("Door")
    if not found or #found == 0 then
        found = FindAllOf("ADoor")
    end

    local list = {}
    local seen = {}
    if found then
        for _, actor in ipairs(found) do
            if #list >= 256 then break end
            if safe_valid(actor) then
                local addr = actor:GetAddress()
                local obj_name = ""
                pcall(function() obj_name = actor:GetFName():ToString():lower() end)
                if not seen[addr] and not obj_name:find("default__") then
                    seen[addr] = true
                    local wx, wy, wz, yaw = nil, nil, nil, 0.0
                    local width_cm = 110.0
                    local has_frame = false
                    local cur_state = read_door_state_and_trap(actor)
                    pcall(function()
                        -- Prefer doorframe component center + rotation (never moves when door swings open!)
                        local frame = actor.DoorFrame or actor.FrameMesh or actor.Frame
                        if safe_valid(frame) then
                            local fl = frame:K2_GetComponentLocation()
                            if fl and type(fl.X) == "number" and type(fl.Y) == "number" and type(fl.Z) == "number" then
                                wx, wy, wz = fl.X, fl.Y, fl.Z
                                has_frame = true
                            end
                            local fr = frame:K2_GetComponentRotation()
                            if fr and type(fr.Yaw) == "number" then
                                yaw = fr.Yaw
                            end
                        end
                    end)
                    if not wx then
                        pcall(function()
                            local loc = actor:K2_GetActorLocation()
                            if loc and type(loc.X) == "number" and type(loc.Y) == "number" and type(loc.Z) == "number" then
                                wx, wy, wz = loc.X, loc.Y, loc.Z
                            end
                        end)
                        pcall(function()
                            local rot = actor:K2_GetActorRotation()
                            if rot and type(rot.Yaw) == "number" then
                                yaw = rot.Yaw
                            end
                        end)
                    end
                    -- ONLY use GetActorBounds when the door is CLOSED/LOCKED/WEDGED!
                    -- When a door is open or breached, its AABB shifts ~55cm out into the room off the wall.
                    if cur_state ~= 1 and cur_state ~= 4 then
                        pcall(function()
                            local origin = {}
                            local extent = {}
                            actor:GetActorBounds(false, origin, extent, false)
                            if extent and type(extent.X) == "number" and type(extent.Y) == "number" then
                                local span = math.max(extent.X, extent.Y) * 2.0
                                if span >= 75.0 and span <= 240.0 then
                                    width_cm = span
                                end
                                if (not has_frame) and origin and type(origin.X) == "number" and type(origin.Y) == "number" then
                                    local dx = math.abs(origin.X - (wx or origin.X))
                                    local dy = math.abs(origin.Y - (wy or origin.Y))
                                    if dx < 120.0 and dy < 120.0 then
                                        wx, wy = origin.X, origin.Y
                                    end
                                end
                            end
                        end)
                    end
                    if wx and wy and wz and math.abs(wx) < 200000.0 and math.abs(wy) < 200000.0 then
                        list[#list + 1] = {
                            id = #list + 1,
                            actor = actor,
                            world_x = wx,
                            world_y = wy,
                            world_z = wz,
                            yaw_deg = yaw,
                            width_cm = width_cm,
                        }
                    end
                end
            end
        end
    end

    local changed = (#list ~= #M.doors_cache)
    M.doors_cache = list
    return changed
end

function M.refresh_doors_telemetry()
    local out = {}
    for _, d in ipairs(M.doors_cache) do
        if safe_valid(d.actor) then
            local state, open_angle_deg, has_trap, trap_disarmed = read_door_state_and_trap(d.actor)
            out[#out + 1] = {
                id = d.id,
                world_x = d.world_x,
                world_y = d.world_y,
                world_z = d.world_z,
                yaw_deg = d.yaw_deg,
                width_cm = d.width_cm,
                open_angle_deg = open_angle_deg,
                floor_index = M.z_to_floor_index(d.world_z),
                state = state,
                has_trap = has_trap,
                trap_disarmed = trap_disarmed,
            }
        end
    end
    M.doors_telemetry = out
    return out
end

--- Auto-frames the entire playable building and clusters floor elevations (B1 / 1F / 2F / 3F...)
--- from all discovered doors + officer spawn positions. Returns true if floors or bounds changed.
function M.recompute_floors_and_bounds(officers)
    local z_samples = {}
    local min_x, max_x = 1e9, -1e9
    local min_y, max_y = 1e9, -1e9
    local ref_z = 0.0
    local has_ref_z = false

    -- Prefer local player Z as reference for naming "1F"
    if officers then
        for _, o in ipairs(officers) do
            if o.world_x < min_x then min_x = o.world_x end
            if o.world_x > max_x then max_x = o.world_x end
            if o.world_y < min_y then min_y = o.world_y end
            if o.world_y > max_y then max_y = o.world_y end
            z_samples[#z_samples + 1] = o.world_z
            if o.is_local or not has_ref_z then
                ref_z = o.world_z
                has_ref_z = true
            end
        end
    end

    for _, d in ipairs(M.doors_cache) do
        if d.world_x < min_x then min_x = d.world_x end
        if d.world_x > max_x then max_x = d.world_x end
        if d.world_y < min_y then min_y = d.world_y end
        if d.world_y > max_y then max_y = d.world_y end
        z_samples[#z_samples + 1] = d.world_z
    end

    if #z_samples == 0 or min_x > max_x then
        return false
    end

    -- Cluster Z elevations separated by > floor_cluster_gap_cm
    table.sort(z_samples)
    local gap = config.floor_cluster_gap_cm or 260.0
    local clusters = {}
    local cur_cluster = { z_samples[1] }
    for i = 2, #z_samples do
        if (z_samples[i] - cur_cluster[#cur_cluster]) > gap then
            clusters[#clusters + 1] = cur_cluster
            cur_cluster = { z_samples[i] }
        else
            cur_cluster[#cur_cluster + 1] = z_samples[i]
        end
    end
    clusters[#clusters + 1] = cur_cluster

    -- Trim to MAX_FLOORS by keeping the largest clusters if a map has stray decorative doors
    if #clusters > MAX_FLOORS then
        table.sort(clusters, function(a, b) return #a > #b end)
        local trimmed = {}
        for i = 1, MAX_FLOORS do
            trimmed[i] = clusters[i]
        end
        table.sort(trimmed, function(a, b) return a[1] < b[1] end)
        clusters = trimmed
    end

    local medians = {}
    local ground_idx = 1
    local best_ref_d = 1e9
    for i, c in ipairs(clusters) do
        local med = c[math.ceil(#c * 0.5)]
        medians[i] = med
        local d = math.abs(med - ref_z)
        if d < best_ref_d then
            best_ref_d = d
            ground_idx = i
        end
    end

    local new_floors = {}
    for i, med in ipairs(medians) do
        local z_min = (i == 1) and (med - 2000.0) or ((medians[i - 1] + med) * 0.5)
        local z_max = (i == #medians) and (med + 2000.0) or ((med + medians[i + 1]) * 0.5)
        local label
        if i < ground_idx then
            label = string.format("B%d", ground_idx - i)
        else
            label = string.format("%dF", (i - ground_idx) + 1)
        end
        new_floors[#new_floors + 1] = {
            floor_index = i - 1,
            name = label,
            z_min = z_min,
            z_max = z_max,
            floor_z = med,
        }
    end

    -- Compute padded square world bounds covering the entire building
    local cx = (min_x + max_x) * 0.5
    local cy = (min_y + max_y) * 0.5
    local span = math.max(max_x - min_x, max_y - min_y)
    local ortho_w = math.max(3600.0, math.min(26000.0, span + 1800.0))
    local half = ortho_w * 0.5
    local new_bounds = {
        min_x = cx - half,
        min_y = cy - half,
        max_x = cx + half,
        max_y = cy + half,
        rotation_deg = 0.0,
    }

    local changed = (#new_floors ~= #M.floors) or (M.map_bounds == nil)
    if not changed and M.map_bounds then
        local dw = math.abs((new_bounds.max_x - new_bounds.min_x) - (M.map_bounds.max_x - M.map_bounds.min_x))
        local dx = math.abs(new_bounds.min_x - M.map_bounds.min_x)
        if dw > 400.0 or dx > 400.0 then
            changed = true
        end
    end

    M.floors = new_floors
    M.map_bounds = new_bounds
    return changed
end

--------------------------------------------------------------------------------
-- 3. Fair TOC Entities (Suspects, Civilians, Evidence) & Mission Objectives
--    Cached actor roster (refreshed every 1.5s) + fast 16.6 Hz position sampling!
--------------------------------------------------------------------------------

local function get_stable_entity_id(addr)
    local existing = M.entity_id_by_addr[addr]
    if existing then
        return existing
    end
    local id = M.entity_next_id
    M.entity_next_id = id + 1
    M.entity_id_by_addr[addr] = id
    return id
end

function M.refresh_entity_roster()
    local list = {}
    local seen = {}

    local chars = FindAllOf("ReadyOrNotCharacter")
    if chars then
        for _, a in ipairs(chars) do
            if #list >= 96 then break end
            if safe_valid(a) then
                local addr = a:GetAddress()
                if not seen[addr] then
                    local cls_lower = ""
                    local obj_lower = ""
                    pcall(function() cls_lower = a:GetClass():GetFName():ToString():lower() end)
                    pcall(function() obj_lower = a:GetFName():ToString():lower() end)
                    if not obj_lower:find("default__") then
                        local kind = nil
                        if cls_lower:find("suspect") then
                            kind = 0
                        elseif cls_lower:find("civilian") then
                            kind = 1
                        end
                        if kind ~= nil then
                            seen[addr] = true
                            list[#list + 1] = {
                                id = get_stable_entity_id(addr),
                                addr = addr,
                                actor = a,
                                kind = kind,
                            }
                        end
                    end
                end
            end
        end
    end

    local evs = FindAllOf("EvidenceActor")
    if evs then
        for _, ev in ipairs(evs) do
            if #list >= 96 then break end
            if safe_valid(ev) then
                local addr = ev:GetAddress()
                if not seen[addr] then
                    seen[addr] = true
                    list[#list + 1] = {
                        id = get_stable_entity_id(addr),
                        addr = addr,
                        actor = ev,
                        kind = 2,
                    }
                end
            end
        end
    end

    M.entities_cache = list
end

function M.collect_entities_telemetry()
    local out = {}
    for _, entry in ipairs(M.entities_cache) do
        local a = entry.actor
        if safe_valid(a) then
            local wx, wy, wz = nil, nil, nil
            pcall(function()
                local loc = a:K2_GetActorLocation()
                if loc and type(loc.X) == "number" and type(loc.Y) == "number" and type(loc.Z) == "number" then
                    wx, wy, wz = loc.X, loc.Y, loc.Z
                end
            end)
            if wx and wy and wz then
                local state = 0
                if entry.kind == 2 then
                    state = 2
                    pcall(function()
                        if a.bCollected == true or a.bSecured == true or a.bIsCollected == true then
                            state = 4
                        end
                    end)
                else
                    pcall(function()
                        local dead = false
                        local ok_d, r_d = pcall(function() return a:IsDeadOrUnconscious() end)
                        if ok_d and r_d == true then dead = true end
                        if a.bIsDead == true or a.bDead == true then dead = true end

                        local arrested = false
                        local ok_a, r_a = pcall(function() return a:IsArrested() end)
                        if ok_a and r_a == true then arrested = true end
                        if a.bIsArrested == true or a.bArrested == true or a.bRestrained == true then
                            arrested = true
                        end

                        local reported = (a.bReportedToTOC == true or a.bIsReported == true or a.bReported == true)

                        local surrendered = false
                        local ok_s, r_s = pcall(function() return a:IsSurrendered() end)
                        if ok_s and r_s == true then surrendered = true end
                        if a.bSurrendered == true or a.bIsSurrendered == true then
                            surrendered = true
                        end

                        if (arrested and reported) or (dead and reported) then
                            state = 4
                        elseif dead then
                            state = 3
                        elseif arrested or reported then
                            state = 2
                        elseif surrendered then
                            state = 1
                        end
                    end)
                end

                out[#out + 1] = {
                    id = entry.id,
                    kind = entry.kind,
                    state = state,
                    world_x = wx,
                    world_y = wy,
                    world_z = wz,
                    floor_index = M.z_to_floor_index(wz),
                }
            end
        end
    end
    M.entities_telemetry = out
    return out
end

function M.refresh_objectives_telemetry()
    local out = {}
    local gs_list = FindAllOf("ReadyOrNotGameState")
    if gs_list and #gs_list > 0 and safe_valid(gs_list[1]) then
        local gs = gs_list[1]
        pcall(function()
            local arr = gs.MissionObjectives or gs.Objectives
            if arr then
                local n = 0
                pcall(function() n = #arr end)
                for i = 1, math.min(n, 24) do
                    local obj = nil
                    pcall(function() obj = arr[i] end)
                    if safe_valid(obj) then
                        local name = ""
                        local status = 0
                        local progress = 0
                        local total = 1
                        local is_soft = false

                        pcall(function()
                            local oname = obj.ObjectiveName or obj.DisplayName or obj.Title
                            if oname ~= nil then
                                if type(oname) == "string" then
                                    name = oname
                                else
                                    local ok_ts, ts = pcall(function() return oname:ToString() end)
                                    if ok_ts and type(ts) == "string" then name = ts end
                                end
                            end
                            if #name == 0 then
                                name = obj:GetClass():GetFName():ToString():gsub("_C$", ""):gsub("^Objective_", ""):gsub("_", " ")
                            end
                        end)
                        pcall(function()
                            if obj.bFailed == true or obj.ObjectiveStatus == 2 then
                                status = 2
                            elseif obj.bCompleted == true or obj.bIsComplete == true or obj.ObjectiveStatus == 1 then
                                status = 1
                            end
                            if obj.bIsSoftObjective == true or obj.bSoftObjective == true then
                                is_soft = true
                            end
                            if type(obj.CurrentProgress) == "number" then progress = math.floor(obj.CurrentProgress) end
                            if type(obj.TotalProgress) == "number" and obj.TotalProgress > 0 then total = math.floor(obj.TotalProgress) end
                        end)

                        if #name > 0 then
                            out[#out + 1] = {
                                name = name,
                                status = status,
                                progress = progress,
                                total = total,
                                is_soft = is_soft,
                            }
                        end
                    end
                end
            end
        end)
    end
    M.objectives_telemetry = out
    return out
end

--------------------------------------------------------------------------------
-- 4. Multi-Floor Orthographic Capture Scheduler (Standard 2K 1x1 & HD 4K 1x1)
--------------------------------------------------------------------------------

function M.queue_all_floor_captures()
    M.capture_queue = {}
    if #M.floors == 0 or M.map_bounds == nil then
        return
    end
    local ok_cam = ensure_ortho_camera()
    if not ok_cam then
        return
    end
    -- Single-shot 1:1 capture for BOTH Standard 2K (2048x2048) and HD 4K (4096x4096) — zero seams!
    for _, fl in ipairs(M.floors) do
        M.capture_queue[#M.capture_queue + 1] = { floor = fl }
    end
    M.floors_captured_once = true
end

--- Pops and executes at most ONE queued floor capture every 350ms so the DX11/DX12
--- bridge's 3-frame RenderThread settle readback never collides on the shared RT.
function M.step_capture_queue(now)
    if #M.capture_queue == 0 then
        return nil
    end
    if (now - M.last_capture_clock) < CAPTURE_STEP_INTERVAL_SEC then
        return nil
    end
    local ok_cam, rt, res = ensure_ortho_camera()
    if (not ok_cam) or (not safe_valid(rt)) or (not M.map_bounds) then
        return nil
    end

    M.last_capture_clock = now
    local job = table.remove(M.capture_queue, 1)
    local fl = job.floor
    local b = M.map_bounds
    local full_w = b.max_x - b.min_x
    local cx = (b.min_x + b.max_x) * 0.5
    local cy = (b.min_y + b.max_y) * 0.5

    pcall(function() M.ortho_comp.TextureTarget = rt end)
    apply_capture_visual_mode(M.ortho_comp)
    hide_characters_and_fog_for_capture(M.ortho_comp)
    pcall(function() M.ortho_comp.OrthoWidth = full_w end)

    local slice_z = fl.floor_z + (M.slice_height_cm or 235)
    local loc = { X = cx, Y = cy, Z = slice_z }
    local rot = { Pitch = -90.0, Yaw = -90.0, Roll = 0.0 }
    local ok = pcall(function()
        M.ortho_comp:K2_SetWorldLocationAndRotation(loc, rot, false, {}, true)
    end)
    if not ok then
        pcall(function() M.ortho_comp:K2_SetWorldLocation(loc, false, {}, true) end)
        pcall(function() M.ortho_comp:K2_SetWorldRotation(rot, false, {}, true) end)
    end

    pcall(function() M.ortho_comp:CaptureScene() end)

    return {
        type = "capture_floor",
        mission_name = M.mission_name,
        floor_index = fl.floor_index,
        floor_name = fl.name,
        z_min = fl.z_min,
        z_max = fl.z_max,
        floor_z = fl.floor_z,
        rt_addr = rt:GetAddress(),
        rt_width = res,
        rt_height = res,
        visual_mode = M.visual_mode,
        quadrant = nil,
        map_bounds = b,
    }
end

function M.clear()
    if safe_valid(M.ortho_comp) and safe_valid(M.ortho_owner) then
        pcall(function() M.ortho_comp:K2_DestroyComponent(M.ortho_owner) end)
    end
    M.ortho_owner = nil
    M.ortho_comp = nil
    M.ortho_rt_2k = nil
    M.ortho_rt_4k = nil
    M.probe_rt = nil
    M.officers_cache = {}
    M.doors_cache = {}
    M.entities_cache = {}
    M.entity_next_id = 1
    M.entity_id_by_addr = {}
    M.doors_telemetry = {}
    M.entities_telemetry = {}
    M.objectives_telemetry = {}
    M.floors = {}
    M.map_bounds = nil
    M.capture_queue = {}
    M.floors_captured_once = false
    M.last_capture_clock = 0.0
end

return M
