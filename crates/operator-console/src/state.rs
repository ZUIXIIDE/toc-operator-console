use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use operator_ipc::protocol::{DoorTelemetry, EntityTelemetry, MapBounds, ObjectiveTelemetry};
use operator_ipc::shm::{
    now_ms, read_fixed_str, ShmHandle, GRAPHICS_API_DX11, GRAPHICS_API_DX12, MAX_DOORS,
    MAX_ENTITIES, MAX_FLOORS, MAX_OBJECTIVES, MAX_OFFICERS, VISUAL_MODE_LIT_FINAL,
};
use operator_ipc::SHM_NAME;

use crate::annotations::PinKind;
use crate::event_log::{EventLogTracker, OfficerBrief};
use crate::shared_hub::{
    decode_webp_to_rgba, encode_lossless_webp, CommandState, MapVariantKey, RemoteCommandRequest,
    SharedHub, WebFloorMeta, WebOfficer, WebStateSnapshot,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MapTool {
    Pan,
    Draw(u8), // 0 = Gold, 1 = Red, 2 = Blue
    Pin(PinKind),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FollowTarget {
    None,
    SquadOnFloor,
    Officer(usize),
}

#[derive(Clone, Copy, PartialEq)]
struct FilterKey {
    version_seq: u64,
    blueprint_tint: bool,
    shadow_lift_q: i32,
    brightness_q: i32,
    contrast_q: i32,
}

pub struct OfficerViewState {
    pub slot: usize,
    pub active: bool,
    pub callsign: String,
    pub weapon_name: String,
    pub team_id: u8,
    pub is_local: bool,
    pub is_ai: bool,
    pub status: u8,
    pub hp_percent: f32,
    pub world_x: f32,
    pub world_y: f32,
    pub world_z: f32,
    pub yaw_deg: f32,
    pub floor_index: u8,
    pub wedges_count: u8,
    pub has_nvg_on: bool,
    pub trail: VecDeque<(f32, f32, u8)>,
    last_trail_sample: Instant,
}

impl OfficerViewState {
    fn new(slot: usize) -> Self {
        Self {
            slot,
            active: false,
            callsign: format!("SWAT-{:02}", slot + 1),
            weapon_name: String::new(),
            team_id: 0,
            is_local: false,
            is_ai: false,
            status: 0,
            hp_percent: 100.0,
            world_x: 0.0,
            world_y: 0.0,
            world_z: 0.0,
            yaw_deg: 0.0,
            floor_index: 0,
            wedges_count: 0,
            has_nvg_on: false,
            trail: VecDeque::with_capacity(64),
            last_trail_sample: Instant::now(),
        }
    }

    pub fn push_trail_sample(&mut self) {
        if self.last_trail_sample.elapsed().as_millis() >= 400 {
            self.last_trail_sample = Instant::now();
            let should_push = self
                .trail
                .back()
                .map(|&(lx, ly, lf)| {
                    lf != self.floor_index
                        || (lx - self.world_x).hypot(ly - self.world_y) > 35.0
                })
                .unwrap_or(true);
            if should_push {
                if self.trail.len() >= 60 {
                    self.trail.pop_front();
                }
                self.trail
                    .push_back((self.world_x, self.world_y, self.floor_index));
            }
        }
    }
}

pub struct FloorViewState {
    pub floor_index: usize,
    pub active: bool,
    pub name: String,
    pub z_min: f32,
    pub z_max: f32,
    pub floor_z: f32,
    pub width: u32,
    pub height: u32,
    pub version_seq: u64,
    pub last_shm_version_seq: u64,
    pub loaded_variant: Option<(u8, bool)>,
    pub bounds: Option<MapBounds>,
    pub raw_rgba: Vec<u8>,
    pub texture: Option<TextureHandle>,
    uploaded_filter: Option<FilterKey>,
}

impl FloorViewState {
    fn new(floor_index: usize) -> Self {
        Self {
            floor_index,
            active: false,
            name: format!("{}F", floor_index + 1),
            z_min: -500.0,
            z_max: 500.0,
            floor_z: 0.0,
            width: 0,
            height: 0,
            version_seq: 0,
            last_shm_version_seq: 0,
            loaded_variant: None,
            bounds: None,
            raw_rgba: Vec::new(),
            texture: None,
            uploaded_filter: None,
        }
    }

    fn clear_image_memory(&mut self) {
        self.width = 0;
        self.height = 0;
        self.version_seq = 0;
        self.loaded_variant = None;
        self.raw_rgba.clear();
        self.raw_rgba.shrink_to_fit();
        self.texture = None;
        self.uploaded_filter = None;
    }

    fn upload_filtered_texture(
        &mut self,
        ctx: &Context,
        blueprint_tint: bool,
        shadow_lift: f32,
        brightness: f32,
        contrast: f32,
    ) {
        if self.width == 0 || self.height == 0 || self.raw_rgba.is_empty() {
            return;
        }
        let key = FilterKey {
            version_seq: self.version_seq,
            blueprint_tint,
            shadow_lift_q: (shadow_lift * 100.0).round() as i32,
            brightness_q: (brightness * 100.0).round() as i32,
            contrast_q: (contrast * 100.0).round() as i32,
        };
        if self.uploaded_filter == Some(key) && self.texture.is_some() {
            return;
        }

        let pixels = apply_visual_filter(
            &self.raw_rgba,
            blueprint_tint,
            shadow_lift,
            brightness,
            contrast,
        );
        let img =
            ColorImage::from_rgba_unmultiplied([self.width as usize, self.height as usize], &pixels);
        match &mut self.texture {
            Some(tex) => tex.set(img, TextureOptions::LINEAR),
            None => {
                self.texture = Some(ctx.load_texture(
                    format!("toc_floor_{}", self.floor_index),
                    img,
                    TextureOptions::LINEAR,
                ));
            }
        }
        self.uploaded_filter = Some(key);
    }
}

pub struct ConsoleState {
    pub demo_mode: bool,
    pub shm: Option<ShmHandle>,
    pub hub: Arc<Mutex<SharedHub>>,
    last_reconnect_try: Instant,
    last_hub_sync: Instant,

    pub connected: bool,
    pub graphics_api: u32,
    pub probe_calibrated: bool,
    pub mission_name: String,
    pub mission_elapsed_sec: f32,
    had_active_floors: bool,

    pub officers: Vec<OfficerViewState>,
    pub floors: Vec<FloorViewState>,
    pub doors: Vec<DoorTelemetry>,
    pub entities: Vec<EntityTelemetry>,
    pub smooth_entities: HashMap<u32, (f32, f32)>,
    pub objectives: Vec<ObjectiveTelemetry>,
    pub event_log: EventLogTracker,

    // Map camera & navigation
    pub selected_floor: usize,
    pub initial_floor_synced: bool,
    pub map_zoom: f32,
    pub map_pan: egui::Vec2,
    pub follow_target: FollowTarget,

    // Local display filters (Desktop independent)
    pub blueprint_tint: bool,
    pub shadow_lift: f32,
    pub brightness: f32,
    pub contrast: f32,

    // Tactical layers (Desktop independent)
    pub show_doors: bool,
    pub show_fair_entities: bool,
    pub show_trails: bool,
    pub show_fov_cones: bool,
    pub extra_intel_traps: bool,
    pub extra_intel_suspects: bool,
    pub extra_intel_civilians: bool,
    pub extra_intel_evidence: bool,

    // Desktop's OWN selected map variant (independent from Web browsers!)
    pub visual_mode: u32,
    pub hd_stitch: bool,

    // Global capture settings (shared with Ready or Not)
    pub slice_height_cm: u32,
    pub exposure_ev: f32,
    recapture_seq: u32,
    rescan_seq: u32,

    // Interactive drawing & pin tools
    pub active_tool: MapTool,
    pub pin_label_draft: String,
    pub in_progress_stroke: Vec<[f32; 2]>,

    demo_start: Instant,
    demo_floors_built: bool,
}

impl ConsoleState {
    pub fn new(demo_mode: bool, hub: Arc<Mutex<SharedHub>>) -> Self {
        Self {
            demo_mode,
            shm: None,
            hub,
            last_reconnect_try: Instant::now() - std::time::Duration::from_secs(5),
            last_hub_sync: Instant::now() - std::time::Duration::from_secs(1),
            connected: demo_mode,
            graphics_api: 0,
            probe_calibrated: demo_mode,
            mission_name: if demo_mode {
                "Twisted Nerve (Demo)".into()
            } else {
                String::new()
            },
            mission_elapsed_sec: 0.0,
            had_active_floors: false,
            officers: (0..MAX_OFFICERS).map(OfficerViewState::new).collect(),
            floors: (0..MAX_FLOORS).map(FloorViewState::new).collect(),
            doors: Vec::new(),
            entities: Vec::new(),
            smooth_entities: HashMap::new(),
            objectives: Vec::new(),
            event_log: EventLogTracker::default(),
            selected_floor: 0,
            initial_floor_synced: false,
            map_zoom: 1.0,
            map_pan: egui::Vec2::ZERO,
            follow_target: FollowTarget::None,
            blueprint_tint: false,
            shadow_lift: 0.15,
            brightness: 1.00,
            contrast: 1.00,
            show_doors: true,
            show_fair_entities: true,
            show_trails: true,
            show_fov_cones: true,
            extra_intel_traps: false,
            extra_intel_suspects: false,
            extra_intel_civilians: false,
            extra_intel_evidence: false,
            visual_mode: VISUAL_MODE_LIT_FINAL,
            hd_stitch: false,
            slice_height_cm: 235,
            exposure_ev: 0.0,
            recapture_seq: 0,
            rescan_seq: 0,
            active_tool: MapTool::Pan,
            pin_label_draft: String::new(),
            in_progress_stroke: Vec::new(),
            demo_start: Instant::now(),
            demo_floors_built: false,
        }
    }

    pub fn api_label(&self) -> &'static str {
        if self.demo_mode {
            return "DEMO";
        }
        match self.graphics_api {
            GRAPHICS_API_DX11 => "DX11",
            GRAPHICS_API_DX12 => "DX12",
            _ => "INIT",
        }
    }

    pub fn current_floor_bounds(&self) -> Option<MapBounds> {
        self.floors
            .get(self.selected_floor)
            .and_then(|f| f.bounds)
            .or_else(|| self.floors.iter().find_map(|f| f.bounds))
    }

    /// Sends a capture command to Ready or Not for a specific `(mode, hd)` variant
    /// without altering Desktop's own selected `visual_mode` / `hd_stitch`.
    fn send_capture_command(&mut self, mode: u32, hd: bool, force_recapture: bool) {
        if force_recapture {
            self.recapture_seq = self.recapture_seq.wrapping_add(1);
        }
        if let Some(shm) = self.shm.as_ref() {
            let c = &shm.layout().commands;
            c.visual_mode.store(mode, Ordering::Relaxed);
            c.slice_height_cm
                .store(self.slice_height_cm.clamp(140, 420), Ordering::Relaxed);
            c.hd_stitch.store(u32::from(hd), Ordering::Relaxed);
            let ev_x10 = (self.exposure_ev.clamp(-5.0, 5.0) * 10.0).round() as i32;
            c.exposure_ev_x10.store(ev_x10, Ordering::Relaxed);
            c.recapture_seq.store(self.recapture_seq, Ordering::Relaxed);
            c.rescan_seq.store(self.rescan_seq, Ordering::Relaxed);
            c.cmd_seq.fetch_add(1, Ordering::Release);
        }
    }

    /// Clears all cached lossless WebP floor images and Desktop GPU textures (called on map unload,
    /// mission change, or global Exposure/Ceiling Cut/Refresh/Rescan changes).
    pub fn clear_all_floor_caches(&mut self) {
        clear_floor_caches_parts(&self.hub, &mut self.floors);
    }

    /// Switches Desktop's own `(visual_mode, hd)` independently of Web browsers.
    /// Uses the in-RAM lossless WebP cache immediately if already captured; otherwise captures once.
    pub fn select_desktop_variant(&mut self, mode: u32, hd: bool) {
        let mode_changed = mode != self.visual_mode;
        self.visual_mode = mode;
        self.hd_stitch = hd;
        if mode_changed {
            self.blueprint_tint = mode == 0;
        }

        let mut all_cached = true;
        let mut any_active = false;
        let active_indices: Vec<usize> = self
            .floors
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.active.then_some(i))
            .collect();

        for fidx in active_indices {
            any_active = true;
            if !self.try_load_desktop_floor_from_cache(fidx, mode as u8, hd) {
                all_cached = false;
            }
        }

        if any_active && !all_cached {
            if self.demo_mode {
                self.generate_and_cache_demo_variant(mode as u8, hd);
                for fidx in 0..self.floors.len() {
                    if self.floors[fidx].active {
                        self.try_load_desktop_floor_from_cache(fidx, mode as u8, hd);
                    }
                }
            } else {
                self.send_capture_command(mode, hd, true);
            }
        }
    }

    fn try_load_desktop_floor_from_cache(
        &mut self,
        floor_index: usize,
        visual_mode: u8,
        hd: bool,
    ) -> bool {
        let key = MapVariantKey {
            floor_index,
            visual_mode,
            hd,
        };
        let cached = if let Ok(hub) = self.hub.lock() {
            hub.floor_cache
                .get(&key)
                .map(|c| (c.version_seq, c.webp_bytes.clone()))
        } else {
            None
        };

        let Some((ver, webp_bytes)) = cached else {
            return false;
        };
        if let Ok((w, h, rgba)) = decode_webp_to_rgba(&webp_bytes) {
            if let Some(fl) = self.floors.get_mut(floor_index) {
                fl.width = w;
                fl.height = h;
                fl.raw_rgba = rgba;
                fl.version_seq = ver;
                fl.loaded_variant = Some((visual_mode, hd));
                fl.uploaded_filter = None;
                return true;
            }
        }
        false
    }

    /// Global capture parameter changed (Exposure or Ceiling Cut) -> invalidate cache & re-capture.
    pub fn apply_global_capture_settings(&mut self) {
        self.clear_all_floor_caches();
        if self.demo_mode {
            self.generate_and_cache_demo_variant(self.visual_mode as u8, self.hd_stitch);
            for f in 0..self.floors.len() {
                if self.floors[f].active {
                    self.try_load_desktop_floor_from_cache(f, self.visual_mode as u8, self.hd_stitch);
                }
            }
        } else {
            self.send_capture_command(self.visual_mode, self.hd_stitch, true);
        }
    }

    pub fn trigger_recapture(&mut self) {
        self.apply_global_capture_settings();
    }

    pub fn trigger_rescan(&mut self) {
        self.clear_all_floor_caches();
        self.rescan_seq = self.rescan_seq.wrapping_add(1);
        self.send_capture_command(self.visual_mode, self.hd_stitch, false);
    }

    pub fn focus_officer(&mut self, slot: usize) {
        if let Some(o) = self.officers.get(slot) {
            if o.active {
                let fidx = o.floor_index as usize;
                if fidx < self.floors.len() && self.floors[fidx].active {
                    self.selected_floor = fidx;
                }
                self.follow_target = FollowTarget::Officer(slot);
                if self.map_zoom < 1.8 {
                    self.map_zoom = 1.8;
                }
            }
        }
    }

    pub fn poll(&mut self, ctx: &Context) {
        // 1. Drain commands posted from Web App
        let remote_cmds: Vec<RemoteCommandRequest> = if let Ok(mut hub) = self.hub.lock() {
            std::mem::take(&mut hub.pending_commands)
        } else {
            Vec::new()
        };
        for cmd in remote_cmds {
            let mut global_changed = false;
            if let Some(s) = cmd.slice_height_cm {
                let ns = s.clamp(140, 420);
                if ns != self.slice_height_cm {
                    self.slice_height_cm = ns;
                    global_changed = true;
                }
            }
            if let Some(ev) = cmd.exposure_ev {
                let nev = ev.clamp(-5.0, 5.0);
                if (nev - self.exposure_ev).abs() > 0.01 {
                    self.exposure_ev = nev;
                    global_changed = true;
                }
            }

            if cmd.rescan {
                self.trigger_rescan();
            } else if cmd.recapture || global_changed {
                self.apply_global_capture_settings();
            } else if let Some(req) = cmd.ensure_variant {
                // Independent Web request: capture into shared WebP cache ONLY if missing
                // without changing Desktop's own visual_mode / hd_stitch!
                let active_floors: Vec<usize> = self
                    .floors
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| f.active.then_some(i))
                    .collect();
                let missing = if let Ok(hub) = self.hub.lock() {
                    active_floors.iter().any(|&fidx| {
                        !hub.floor_cache.contains_key(&MapVariantKey {
                            floor_index: fidx,
                            visual_mode: req.visual_mode,
                            hd: req.hd,
                        })
                    })
                } else {
                    false
                };
                if missing {
                    if self.demo_mode {
                        self.generate_and_cache_demo_variant(req.visual_mode, req.hd);
                    } else {
                        self.send_capture_command(req.visual_mode as u32, req.hd, true);
                    }
                }
            }
        }

        // 2. Poll SHM or Demo world state
        if self.demo_mode {
            self.poll_demo(ctx);
        } else {
            self.poll_shm(ctx);
        }

        // 2b. Smooth 30 FPS entity position interpolation
        for e in &self.entities {
            let entry = self
                .smooth_entities
                .entry(e.id)
                .or_insert((e.world_x, e.world_y));
            if (e.world_x - entry.0).hypot(e.world_y - entry.1) > 500.0 {
                *entry = (e.world_x, e.world_y);
            } else {
                entry.0 += (e.world_x - entry.0) * 0.45;
                entry.1 += (e.world_y - entry.1) * 0.45;
            }
        }
        self.smooth_entities
            .retain(|id, _| self.entities.iter().any(|e| e.id == *id));

        // 3. Upload filtered texture for active Desktop floor
        for fl in &mut self.floors {
            if fl.active {
                fl.upload_filtered_texture(
                    ctx,
                    self.blueprint_tint,
                    self.shadow_lift,
                    self.brightness,
                    self.contrast,
                );
            }
        }

        // 4. Update diff-based tactical Mission Feed
        let briefs: Vec<OfficerBrief> = self
            .officers
            .iter()
            .filter(|o| o.active)
            .map(|o| OfficerBrief {
                slot: o.slot,
                callsign: o.callsign.clone(),
                status: o.status,
                hp_percent: o.hp_percent,
            })
            .collect();
        self.event_log.update(
            &self.mission_name,
            self.mission_elapsed_sec,
            &briefs,
            &self.doors,
            &self.entities,
            &self.objectives,
        );

        // 5. Sync snapshot into SharedHub (~30 Hz)
        if self.last_hub_sync.elapsed().as_millis() >= 25 {
            self.last_hub_sync = Instant::now();
            self.sync_to_hub();
        }
    }

    fn poll_shm(&mut self, _ctx: &Context) {
        if self.shm.is_none() && self.last_reconnect_try.elapsed().as_millis() >= 750 {
            self.last_reconnect_try = Instant::now();
            if let Ok(h) = ShmHandle::open_existing(SHM_NAME) {
                self.shm = Some(h);
            }
        }

        let Some(shm) = self.shm.as_ref() else {
            self.connected = false;
            self.mission_name.clear();
            self.mission_elapsed_sec = 0.0;
            return;
        };

        let layout = shm.layout();
        let hb = layout.header.heartbeat_ms.load(Ordering::Acquire);
        let age_ms = now_ms().saturating_sub(hb);
        self.connected = hb > 0 && age_ms < 4000;
        self.graphics_api = layout.header.graphics_api.load(Ordering::Relaxed);
        self.probe_calibrated = layout.header.probe_calibrated.load(Ordering::Relaxed) != 0;

        if !self.connected {
            self.mission_name.clear();
            self.mission_elapsed_sec = 0.0;
            if self.had_active_floors {
                self.had_active_floors = false;
                self.initial_floor_synced = false;
                clear_floor_caches_parts(&self.hub, &mut self.floors);
            }
            for fl in &mut self.floors {
                fl.active = false;
            }
            for o in &mut self.officers {
                o.active = false;
            }
            self.doors.clear();
            self.entities.clear();
            self.objectives.clear();
            return;
        }

        self.mission_elapsed_sec = layout.header.mission_elapsed_sec;

        let new_mission = read_fixed_str(&layout.header.mission_name);
        if !new_mission.is_empty() && new_mission != self.mission_name {
            self.mission_name = new_mission;
            self.initial_floor_synced = false;
            clear_floor_caches_parts(&self.hub, &mut self.floors);
            for o in &mut self.officers {
                o.trail.clear();
            }
            if let Ok(mut hub) = self.hub.lock() {
                hub.annotations.clear_all();
            }
        }

        // Detect map unload (ClearWorld set all floors inactive) -> free cached WebP & GPU textures immediately!
        let any_floor_active_in_shm = (0..MAX_FLOORS)
            .any(|f| layout.floors[f].active.load(Ordering::Acquire) != 0);
        if self.had_active_floors && !any_floor_active_in_shm {
            self.had_active_floors = false;
            self.initial_floor_synced = false;
            clear_floor_caches_parts(&self.hub, &mut self.floors);
        } else if any_floor_active_in_shm {
            self.had_active_floors = true;
        }

        // Officers
        let o_count = (layout.header.officer_count.load(Ordering::Acquire) as usize).min(MAX_OFFICERS);
        for i in 0..MAX_OFFICERS {
            let o = &mut self.officers[i];
            if i >= o_count || layout.officers[i].active == 0 {
                o.active = false;
                continue;
            }
            let src = &layout.officers[i];
            o.active = true;
            let cs = read_fixed_str(&src.callsign);
            if !cs.is_empty() {
                o.callsign = cs;
            }
            o.weapon_name = read_fixed_str(&src.weapon_name);
            o.team_id = src.team_id;
            o.is_local = src.is_local != 0;
            o.is_ai = src.is_ai != 0;
            o.status = src.status;
            o.hp_percent = src.hp_percent;
            o.world_x = src.world_x;
            o.world_y = src.world_y;
            o.world_z = src.world_z;
            o.yaw_deg = src.yaw_deg;
            o.floor_index = src.floor_index;
            o.wedges_count = src.wedges_count;
            o.has_nvg_on = src.has_nvg_on != 0;
            o.push_trail_sample();
        }

        // Doors
        let d_count = (layout.header.door_count.load(Ordering::Acquire) as usize).min(MAX_DOORS);
        self.doors.clear();
        for d in layout.doors.iter().take(d_count) {
            self.doors.push(DoorTelemetry {
                id: d.id,
                world_x: d.world_x,
                world_y: d.world_y,
                world_z: d.world_z,
                yaw_deg: d.yaw_deg,
                width_cm: d.width_cm,
                open_angle_deg: d.open_angle_deg,
                floor_index: d.floor_index,
                state: d.state,
                has_trap: d.has_trap != 0,
                trap_disarmed: d.trap_disarmed != 0,
            });
        }

        // Entities
        let e_count = (layout.header.entity_count.load(Ordering::Acquire) as usize).min(MAX_ENTITIES);
        self.entities.clear();
        for e in layout.entities.iter().take(e_count) {
            self.entities.push(EntityTelemetry {
                id: e.id,
                kind: e.kind,
                state: e.state,
                world_x: e.world_x,
                world_y: e.world_y,
                world_z: e.world_z,
                floor_index: e.floor_index,
            });
        }

        // Objectives
        let obj_count =
            (layout.header.objective_count.load(Ordering::Acquire) as usize).min(MAX_OBJECTIVES);
        self.objectives.clear();
        for obj in layout.objectives.iter().take(obj_count) {
            self.objectives.push(ObjectiveTelemetry {
                name: read_fixed_str(&obj.name),
                status: obj.status,
                progress: obj.progress,
                total: obj.total,
                is_soft: obj.is_soft != 0,
            });
        }

        // Multi-floor captures -> store in lossless WebP cache (async so Desktop UI never hitches!)
        let current_gen = self
            .hub
            .lock()
            .map(|h| h.cache_generation)
            .unwrap_or(0);

        for f in 0..MAX_FLOORS {
            let src = &layout.floors[f];
            let fl = &mut self.floors[f];
            fl.active = src.active.load(Ordering::Acquire) != 0;
            if !fl.active {
                continue;
            }
            let name = read_fixed_str(&src.name);
            if !name.is_empty() {
                fl.name = name;
            }
            fl.z_min = src.z_min;
            fl.z_max = src.z_max;
            fl.floor_z = src.floor_z;
            fl.bounds = shm.floor_bounds(f);

            let shm_ver = src.version_seq.load(Ordering::Acquire);
            if shm_ver != 0 && shm_ver != fl.last_shm_version_seq {
                let w = src.width.load(Ordering::Acquire);
                let h = src.height.load(Ordering::Acquire);
                let cap_mode = (src.visual_mode.load(Ordering::Acquire) & 1) as u8;
                let cap_hd = w >= 4096 || h >= 4096;
                let needed = (w as usize) * (h as usize) * 4;
                if needed > 0 && needed <= src.pixels.len() {
                    fl.last_shm_version_seq = shm_ver;
                    let captured_rgba = src.pixels[..needed].to_vec();

                    // Spawn lossless WebP encoding into SharedHub cache (zero UI frame stall!)
                    let hub_arc = Arc::clone(&self.hub);
                    let key = MapVariantKey {
                        floor_index: f,
                        visual_mode: cap_mode,
                        hd: cap_hd,
                    };
                    let rgba_for_webp = captured_rgba.clone();
                    std::thread::spawn(move || {
                        if let Ok(webp_bytes) = encode_lossless_webp(&rgba_for_webp, w, h) {
                            if let Ok(mut hub) = hub_arc.lock() {
                                // Drop stale encode if map unloaded / cache invalidated while encoding
                                if hub.cache_generation == current_gen {
                                    hub.store_floor_webp_bytes(key, webp_bytes);
                                }
                            }
                        }
                    });

                    // Update Desktop's displayed floor ONLY if this variant matches Desktop's own choice
                    // (or Desktop has no image loaded for this floor yet)
                    let wants_this = (cap_mode == self.visual_mode as u8 && cap_hd == self.hd_stitch)
                        || fl.raw_rgba.is_empty();
                    if wants_this {
                        fl.raw_rgba = captured_rgba;
                        fl.width = w;
                        fl.height = h;
                        fl.version_seq = fl.version_seq.wrapping_add(1).max(1);
                        fl.loaded_variant = Some((cap_mode, cap_hd));
                        fl.uploaded_filter = None;
                    }
                }
            }
        }

        // Smart initial floor detection (never stuck on B1 basement when spawning on 1F)
        if !self.initial_floor_synced {
            if let Some(target_floor) = self
                .officers
                .iter()
                .find(|o| o.active && o.is_local)
                .or_else(|| self.officers.iter().find(|o| o.active))
                .map(|o| o.floor_index as usize)
            {
                if target_floor < self.floors.len() && self.floors[target_floor].active {
                    self.selected_floor = target_floor;
                    self.initial_floor_synced = true;
                }
            }
        }
        if !self.floors[self.selected_floor].active {
            if let Some(first_active) = self.floors.iter().position(|f| f.active) {
                self.selected_floor = first_active;
            }
        }
    }

    fn generate_and_cache_demo_variant(&mut self, visual_mode: u8, hd: bool) {
        let dim = if hd { 1024u32 } else { 512u32 }; // crisp fast demo generation while testing distinct 2K/4K variants
        for f in 0..2 {
            let rgba = generate_demo_floorplan_rgba(dim as usize, dim as usize, f, visual_mode);
            if let Ok(webp) = encode_lossless_webp(&rgba, dim, dim) {
                if let Ok(mut hub) = self.hub.lock() {
                    hub.store_floor_webp_bytes(
                        MapVariantKey {
                            floor_index: f,
                            visual_mode,
                            hd,
                        },
                        webp,
                    );
                }
            }
        }
    }

    fn poll_demo(&mut self, _ctx: &Context) {
        let t = self.demo_start.elapsed().as_secs_f32();
        self.mission_elapsed_sec = t;
        self.connected = true;
        self.probe_calibrated = true;

        let bounds = MapBounds {
            min_x: -1600.0,
            min_y: -1600.0,
            max_x: 1600.0,
            max_y: 1600.0,
            rotation_deg: 0.0,
        };

        if !self.demo_floors_built {
            self.demo_floors_built = true;
            for (f, fl) in self.floors.iter_mut().enumerate().take(2) {
                fl.active = true;
                fl.name = if f == 0 { "1F".into() } else { "2F".into() };
                fl.z_min = (f as f32) * 340.0 - 150.0;
                fl.z_max = (f as f32) * 340.0 + 190.0;
                fl.floor_z = (f as f32) * 340.0;
                fl.bounds = Some(bounds);
            }
            self.generate_and_cache_demo_variant(self.visual_mode as u8, self.hd_stitch);
            for f in 0..2 {
                self.try_load_desktop_floor_from_cache(f, self.visual_mode as u8, self.hd_stitch);
            }
        }

        let roster = [
            ("JUDGE", "MK18", 0u8, true, false, 0u8, 2u8, false, 0.0f32),
            ("RED-1 (SWAN)", "MP5A2", 1, false, true, 0, 2, false, 1.1),
            ("RED-2 (KING)", "M1014", 1, false, true, 0, 1, false, 2.2),
            ("BLUE-1 (ELI)", "G36C", 2, false, true, 1, 2, true, 3.4),
            ("BLUE-2 (PRESCOTT)", "SR-16", 2, false, true, 1, 1, true, 4.6),
        ];

        for (i, &(name, weapon, team, is_local, is_ai, floor, wedges, nvg, phase)) in
            roster.iter().enumerate()
        {
            let o = &mut self.officers[i];
            o.active = true;
            o.callsign = name.into();
            o.weapon_name = weapon.into();
            o.team_id = team;
            o.is_local = is_local;
            o.is_ai = is_ai;
            o.floor_index = floor;
            o.wedges_count = wedges;
            o.has_nvg_on = nvg;
            o.status = if i == 2 && ((t as u32 / 15) % 2 == 1) {
                1
            } else {
                0
            };
            o.hp_percent = if o.status == 1 { 62.0 } else { 100.0 };

            let a = t * 0.28 + phase;
            let r = 380.0 + (i as f32) * 110.0;
            o.world_x = a.cos() * r;
            o.world_y = (a * 1.25).sin() * (r * 0.72);
            o.world_z = (floor as f32) * 340.0 + 90.0;
            o.yaw_deg = (a.to_degrees() + 90.0) % 360.0;
            o.push_trail_sample();
        }
        for o in self.officers.iter_mut().take(MAX_OFFICERS).skip(roster.len()) {
            o.active = false;
        }

        let breached_now = ((t as u32) / 10) % 2 == 1;
        self.doors = vec![
            DoorTelemetry { id: 1, world_x: -980.0, world_y: 0.0, world_z: 0.0, yaw_deg: 0.0, width_cm: 120.0, open_angle_deg: 82.0, floor_index: 0, state: 1, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 2, world_x: -360.0, world_y: -380.0, world_z: 0.0, yaw_deg: 0.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 0, state: 3, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 3, world_x: -360.0, world_y: 420.0, world_z: 0.0, yaw_deg: 0.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 0, state: 2, has_trap: true, trap_disarmed: false },
            DoorTelemetry { id: 4, world_x: 340.0, world_y: -380.0, world_z: 0.0, yaw_deg: 0.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 0, state: if breached_now { 4 } else { 2 }, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 5, world_x: 340.0, world_y: 380.0, world_z: 0.0, yaw_deg: 0.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 0, state: 0, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 6, world_x: -660.0, world_y: 0.0, world_z: 0.0, yaw_deg: 90.0, width_cm: 110.0, open_angle_deg: -75.0, floor_index: 0, state: 1, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 7, world_x: 0.0, world_y: 0.0, world_z: 0.0, yaw_deg: 90.0, width_cm: 120.0, open_angle_deg: 0.0, floor_index: 0, state: 0, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 8, world_x: 680.0, world_y: 0.0, world_z: 0.0, yaw_deg: 90.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 0, state: 3, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 9, world_x: -360.0, world_y: -280.0, world_z: 340.0, yaw_deg: 0.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 1, state: 2, has_trap: true, trap_disarmed: false },
            DoorTelemetry { id: 10, world_x: -360.0, world_y: 360.0, world_z: 340.0, yaw_deg: 0.0, width_cm: 110.0, open_angle_deg: 85.0, floor_index: 1, state: 1, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 11, world_x: 340.0, world_y: -280.0, world_z: 340.0, yaw_deg: 0.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 1, state: 4, has_trap: false, trap_disarmed: false },
            DoorTelemetry { id: 12, world_x: 0.0, world_y: -520.0, world_z: 340.0, yaw_deg: 90.0, width_cm: 110.0, open_angle_deg: 0.0, floor_index: 1, state: 0, has_trap: false, trap_disarmed: false },
        ];

        let sus_secured = ((t as u32) / 14) % 2 == 1;
        self.entities = vec![
            EntityTelemetry { id: 1, kind: 0, state: 2, world_x: -640.0, world_y: -480.0, world_z: 0.0, floor_index: 0 },
            EntityTelemetry { id: 2, kind: 1, state: 4, world_x: -580.0, world_y: 520.0, world_z: 0.0, floor_index: 0 },
            EntityTelemetry { id: 3, kind: 2, state: 2, world_x: -120.0, world_y: -310.0, world_z: 0.0, floor_index: 0 },
            EntityTelemetry { id: 4, kind: 0, state: if sus_secured { 4 } else { 3 }, world_x: 560.0, world_y: -420.0, world_z: 340.0, floor_index: 1 },
            EntityTelemetry { id: 5, kind: 1, state: 2, world_x: -600.0, world_y: 340.0, world_z: 340.0, floor_index: 1 },
            EntityTelemetry { id: 6, kind: 0, state: 0, world_x: 720.0 + (t * 0.6).cos() * 140.0, world_y: 440.0 + (t * 0.6).sin() * 90.0, world_z: 0.0, floor_index: 0 },
            EntityTelemetry { id: 7, kind: 0, state: 0, world_x: 680.0 + (t * 0.5).sin() * 120.0, world_y: 520.0, world_z: 340.0, floor_index: 1 },
            EntityTelemetry { id: 8, kind: 1, state: 0, world_x: 120.0, world_y: 620.0 + (t * 0.4).cos() * 80.0, world_z: 340.0, floor_index: 1 },
        ];

        self.objectives = vec![
            ObjectiveTelemetry { name: "Bring Order to Chaos".into(), status: 0, progress: 5, total: 8, is_soft: false },
            ObjectiveTelemetry { name: "Rescue All of the Civilians".into(), status: 0, progress: 2, total: 3, is_soft: false },
            ObjectiveTelemetry { name: "Locate Meth Lab".into(), status: 1, progress: 1, total: 1, is_soft: false },
            ObjectiveTelemetry { name: "Report Illegal Stash".into(), status: if sus_secured { 1 } else { 0 }, progress: u16::from(sus_secured), total: 1, is_soft: true },
        ];
    }

    fn sync_to_hub(&self) {
        let Ok(mut hub) = self.hub.lock() else {
            return;
        };

        let mut floors_meta = Vec::new();
        for (i, fl) in self.floors.iter().enumerate() {
            if fl.active {
                floors_meta.push(WebFloorMeta {
                    floor_index: i,
                    active: true,
                    name: fl.name.clone(),
                    z_min: fl.z_min,
                    z_max: fl.z_max,
                    floor_z: fl.floor_z,
                    width: fl.width,
                    height: fl.height,
                    version_seq: fl.version_seq,
                    bounds: fl.bounds,
                    variants: HashMap::new(), // populated inside publish_snapshot from floor_cache
                });
            }
        }

        let officers: Vec<WebOfficer> = self
            .officers
            .iter()
            .filter(|o| o.active)
            .map(|o| WebOfficer {
                slot: o.slot,
                callsign: o.callsign.clone(),
                weapon_name: o.weapon_name.clone(),
                team_id: o.team_id,
                is_local: o.is_local,
                is_ai: o.is_ai,
                status: o.status,
                hp_percent: o.hp_percent,
                world_x: o.world_x,
                world_y: o.world_y,
                world_z: o.world_z,
                yaw_deg: o.yaw_deg,
                floor_index: o.floor_index,
                wedges_count: o.wedges_count,
                has_nvg_on: o.has_nvg_on,
                trail: o.trail.iter().map(|&(x, y, f)| [x, y, f as f32]).collect(),
            })
            .collect();

        let annotations = hub.annotations.clone();
        let pin_required = hub.pin_enabled;
        hub.publish_snapshot(WebStateSnapshot {
            connected: self.connected,
            demo_mode: self.demo_mode,
            api_label: self.api_label().to_string(),
            probe_calibrated: self.probe_calibrated,
            mission_name: self.mission_name.clone(),
            mission_elapsed_sec: self.mission_elapsed_sec,
            cache_generation: 0, // populated inside publish_snapshot
            floors: floors_meta,
            officers,
            doors: self.doors.clone(),
            entities: self.entities.clone(),
            objectives: self.objectives.clone(),
            events: self.event_log.events.iter().cloned().collect(),
            annotations,
            command_state: CommandState {
                slice_height_cm: self.slice_height_cm,
                exposure_ev: self.exposure_ev,
            },
            pin_required,
        });
    }
}

fn clear_floor_caches_parts(hub: &Arc<Mutex<SharedHub>>, floors: &mut [FloorViewState]) {
    if let Ok(mut h) = hub.lock() {
        h.clear_floor_cache();
    }
    for fl in floors {
        fl.clear_image_memory();
    }
}

/// Applies live tactical tone-mapping via a fast 256-entry LUT (handles 4096x4096 in <12ms).
pub fn apply_visual_filter(
    raw: &[u8],
    blueprint_tint: bool,
    shadow_lift: f32,
    brightness: f32,
    contrast: f32,
) -> Vec<u8> {
    let lift = shadow_lift.clamp(0.0, 1.0);
    let inv_gamma = 1.0 / (1.0 + lift * 1.45);

    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let x = i as f32 / 255.0;
        let b = (x * brightness).clamp(0.0, 1.4);
        let rolled = if b > 0.76 {
            (0.76 + (b - 0.76) * 0.42).min(0.95)
        } else {
            b
        };
        let lifted = if rolled > 0.0 {
            rolled.powf(inv_gamma)
        } else {
            0.0
        };
        let c = ((lifted - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        *slot = (c * 255.0).round() as u8;
    }

    let mut out = vec![0u8; raw.len()];
    if blueprint_tint {
        let mut bp_lut = [[0u8; 3]; 256];
        for (i, rgb) in bp_lut.iter_mut().enumerate() {
            let adj = lut[i] as f32 / 255.0;
            rgb[0] = ((0.03 + adj * 0.28).clamp(0.0, 1.0) * 255.0) as u8;
            rgb[1] = ((0.06 + adj * 0.48).clamp(0.0, 1.0) * 255.0) as u8;
            rgb[2] = ((0.10 + adj * 0.66).clamp(0.0, 1.0) * 255.0) as u8;
        }
        let mut i = 0;
        while i + 3 < raw.len() {
            let lum = ((77 * raw[i] as u32 + 150 * raw[i + 1] as u32 + 29 * raw[i + 2] as u32) >> 8)
                as usize;
            let rgb = bp_lut[lum];
            out[i] = rgb[0];
            out[i + 1] = rgb[1];
            out[i + 2] = rgb[2];
            out[i + 3] = 255;
            i += 4;
        }
    } else {
        let mut i = 0;
        while i + 3 < raw.len() {
            out[i] = lut[raw[i] as usize];
            out[i + 1] = lut[raw[i + 1] as usize];
            out[i + 2] = lut[raw[i + 2] as usize];
            out[i + 3] = 255;
            i += 4;
        }
    }
    out
}

fn generate_demo_floorplan_rgba(w: usize, h: usize, floor: usize, visual_mode: u8) -> Vec<u8> {
    let mut pixels = vec![0u8; w * h * 4];
    let pad_x = (w as f32 * 0.18) as usize;
    let pad_y = (h as f32 * 0.18) as usize;
    let x1 = (w as f32 * 0.388) as usize;
    let x2 = (w as f32 * 0.606) as usize;
    let ym = h / 2;
    let wall_thick = (w / 200).max(3);

    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 4;
            let inside = x >= pad_x && x <= w - pad_x && y >= pad_y && y <= h - pad_y;
            let grid = (x % (w / 16).max(16) == 0) || (y % (h / 16).max(16) == 0);

            let outer_wall = inside
                && (x.abs_diff(pad_x) < wall_thick
                    || x.abs_diff(w - pad_x) < wall_thick
                    || y.abs_diff(pad_y) < wall_thick
                    || y.abs_diff(h - pad_y) < wall_thick);

            let gap_v1 = y.abs_diff((h as f32 * 0.38) as usize) < w / 46
                || y.abs_diff((h as f32 * 0.63) as usize) < w / 46;
            let gap_v2 = y.abs_diff((h as f32 * 0.38) as usize) < w / 46
                || y.abs_diff((h as f32 * 0.62) as usize) < w / 46;
            let gap_h = x.abs_diff((w as f32 * 0.29) as usize) < w / 42
                || x.abs_diff(w / 2) < w / 42
                || x.abs_diff((w as f32 * 0.71) as usize) < w / 42;

            let inner_v = inside
                && ((x.abs_diff(x1) < wall_thick && !gap_v1)
                    || (x.abs_diff(x2) < wall_thick && !gap_v2));
            let inner_h = inside
                && ((y.abs_diff(ym) < wall_thick && !gap_h)
                    || (floor == 1
                        && y.abs_diff((h as f32 * 0.34) as usize) < wall_thick
                        && x > x1
                        && x < x2
                        && x.abs_diff(w / 2) > w / 50));

            let (r, g, b) = if visual_mode == 0 {
                // Unlit Blueprint demo look
                if outer_wall || inner_v || inner_h {
                    (145, 205, 240)
                } else if inside {
                    if grid { (28, 48, 68) } else { (18, 32, 48) }
                } else {
                    (10, 16, 24)
                }
            } else {
                // Realistic Lit demo look
                if outer_wall || inner_v || inner_h {
                    (172, 168, 158)
                } else if inside {
                    if grid { (46, 44, 40) } else if floor == 1 && x > x1 && x < x2 { (58, 52, 44) } else { (40, 38, 35) }
                } else if grid {
                    (18, 22, 28)
                } else {
                    (12, 15, 20)
                }
            };

            pixels[idx] = r;
            pixels[idx + 1] = g;
            pixels[idx + 2] = b;
            pixels[idx + 3] = 255;
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_lift_opens_dark_rooms_and_tames_highlights() {
        let raw = [0, 0, 0, 255, 12, 12, 12, 255, 255, 255, 255, 255];
        let out = apply_visual_filter(&raw, false, 0.35, 0.85, 1.05);
        assert_eq!(out[0], 0, "pure black void stays black");
        assert!(out[4] > 24, "dark interior should be lifted, got {}", out[4]);
        assert!(out[8] < 235, "highlight should roll off, got {}", out[8]);
    }
}
