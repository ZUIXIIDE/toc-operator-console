-- RoN TOC Operator Mod (v3 Map-Only Command Console) configuration
-- 100% client-side, zero .pak modifications, full vanilla multiplayer compatibility.
return {
    -- Orthographic per-floor capture resolutions: 2K = 2048x2048 (1x1), 4K = 4096x4096 (1x1)
    ortho_res_fast = 2048,
    ortho_res_hd = 4096,

    -- Default map visual mode: 1 = Realistic (in-game lighting), 0 = Blueprint (unlit)
    default_visual_mode = 1,

    -- Default ceiling-slice height above each floor in Unreal units (cm). Range: 140..420
    default_slice_height_cm = 235,

    -- Default 4K (4096x4096 1x1) mode (false = 2K 2048x2048 1x1, toggleable live in Console/Web)
    default_hd_stitch = false,

    -- Default map capture camera manual exposure bias in EV (-5.0 to +5.0; 0.0 = calibrated in-game baseline)
    default_exposure_ev = 0.0,

    -- Squad & entity telemetry push interval in ms (60ms = ~16.6 Hz)
    world_sync_interval_ms = 60,

    -- Periodic discovery intervals in ms (entity positions themselves update every 60ms!)
    roster_scan_interval_ms = 2000,
    door_scan_interval_ms = 450,
    entity_scan_interval_ms = 1500,
    objective_scan_interval_ms = 1200,
    command_poll_interval_ms = 200,

    -- Minimum vertical separation (cm) to split doors/officers into distinct floors
    floor_cluster_gap_cm = 260.0,

    -- Include local player and/or AI SWAT officers (supports up to 16 officers for modded lobbies)
    include_local_player = true,
    include_ai_swat = true,
    max_officers = 16,

    debug_log = false,
}
