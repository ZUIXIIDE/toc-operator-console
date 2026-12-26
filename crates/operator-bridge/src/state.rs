use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use operator_ipc::protocol::{
    DoorTelemetry, EntityTelemetry, FloorMeta, MapBounds, ObjectiveTelemetry, OfficerTelemetry,
};
use operator_ipc::shm::{
    write_fixed_str, ShmHandle, GRAPHICS_API_UNKNOWN, MAX_DOORS, MAX_ENTITIES, MAX_FLOORS,
    MAX_MAP_HEIGHT, MAX_MAP_WIDTH, MAX_OBJECTIVES, MAX_OFFICERS,
};
use operator_ipc::SHM_NAME;

use crate::logger::{log_err, log_info};

#[derive(Debug, Clone)]
pub struct ProbeRequest {
    pub rt_addr: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone)]
pub struct PendingFloorCapture {
    pub floor_index: usize,
    pub floor_name: String,
    pub z_min: f32,
    pub z_max: f32,
    pub floor_z: f32,
    pub rt_addr: u64,
    pub rt_width: u32,
    pub rt_height: u32,
    pub visual_mode: u8,
    pub quadrant: Option<u8>,
    pub map_bounds: Option<MapBounds>,
    /// Number of Present frames to wait before reading back so UE5's RenderThread finishes CaptureScene().
    pub wait_frames: u8,
}

#[derive(Default)]
pub struct CaptureQueueState {
    pub probe_request: Option<ProbeRequest>,
    pub rt_chain: Option<Vec<usize>>,
    pub pending_floors: VecDeque<PendingFloorCapture>,
}

pub struct BridgeState {
    pub shm: Mutex<Option<ShmHandle>>,
    pub queue: Mutex<CaptureQueueState>,
    pub clearing: AtomicBool,
    pub in_present: AtomicBool,
    pub graphics_api: AtomicU32,
    pub dll_dir: OnceLock<PathBuf>,
}

static STATE: OnceLock<BridgeState> = OnceLock::new();

pub fn state() -> &'static BridgeState {
    STATE.get_or_init(|| {
        let shm = match ShmHandle::create_or_open(SHM_NAME) {
            Ok(w) => {
                log_info(&format!("Shared memory initialized: {SHM_NAME}"));
                Some(w)
            }
            Err(e) => {
                log_err(&format!("Failed to initialize shared memory: {e}"));
                None
            }
        };
        BridgeState {
            shm: Mutex::new(shm),
            queue: Mutex::new(CaptureQueueState::default()),
            clearing: AtomicBool::new(false),
            in_present: AtomicBool::new(false),
            graphics_api: AtomicU32::new(GRAPHICS_API_UNKNOWN),
            dll_dir: OnceLock::new(),
        }
    })
}

impl BridgeState {
    pub fn set_probe(&self, req: ProbeRequest) {
        if let Ok(mut q) = self.queue.lock() {
            q.probe_request = Some(req);
        }
    }

    pub fn enqueue_floor_capture(&self, mission_name: &str, job: PendingFloorCapture) {
        if let Ok(mut shm_guard) = self.shm.lock() {
            if let Some(shm) = shm_guard.as_mut() {
                if !mission_name.is_empty() {
                    write_fixed_str(&mut shm.layout_mut().header.mission_name, mission_name);
                }
            }
        }
        if let Ok(mut q) = self.queue.lock() {
            if q.pending_floors.len() >= 32 {
                q.pending_floors.pop_front();
            }
            q.pending_floors.push_back(job);
        }
    }

    pub fn update_world(
        &self,
        mission_name: &str,
        mission_elapsed_sec: f32,
        floors_meta: Vec<FloorMeta>,
        officers: Vec<OfficerTelemetry>,
        doors: Vec<DoorTelemetry>,
        entities: Vec<EntityTelemetry>,
        objectives: Vec<ObjectiveTelemetry>,
    ) {
        if let Ok(mut shm_guard) = self.shm.lock() {
            if let Some(shm) = shm_guard.as_mut() {
                let layout = shm.layout_mut();
                if !mission_name.is_empty() {
                    write_fixed_str(&mut layout.header.mission_name, mission_name);
                }
                layout.header.mission_elapsed_sec = mission_elapsed_sec;

                if !floors_meta.is_empty() {
                    let fc = floors_meta.len().min(MAX_FLOORS);
                    for fm in floors_meta.iter().take(fc) {
                        let idx = fm.floor_index as usize;
                        if idx < MAX_FLOORS {
                            let fl = &mut layout.floors[idx];
                            write_fixed_str(&mut fl.name, &fm.name);
                            fl.z_min = fm.z_min;
                            fl.z_max = fm.z_max;
                            fl.floor_z = fm.floor_z;
                            fl.active.store(1, Ordering::Relaxed);
                        }
                    }
                    layout.header.floor_count.store(fc as u32, Ordering::Release);
                }

                // Officers (up to 16)
                let oc = officers.len().min(MAX_OFFICERS);
                for (i, o) in officers.iter().take(oc).enumerate() {
                    let dst = &mut layout.officers[i];
                    dst.active = 1;
                    dst.slot = o.slot;
                    dst.team_id = o.team_id;
                    dst.is_local = u8::from(o.is_local);
                    dst.is_ai = u8::from(o.is_ai);
                    dst.status = o.status;
                    dst.floor_index = o.floor_index;
                    dst.wedges_count = o.wedges_count;
                    dst.has_nvg_on = u8::from(o.has_nvg_on);
                    dst.hp_percent = o.hp_percent;
                    dst.world_x = o.world_x;
                    dst.world_y = o.world_y;
                    dst.world_z = o.world_z;
                    dst.yaw_deg = o.yaw_deg;
                    write_fixed_str(&mut dst.callsign, &o.callsign);
                    write_fixed_str(&mut dst.weapon_name, &o.weapon_name);
                }
                for dst in layout.officers.iter_mut().skip(oc) {
                    dst.active = 0;
                }
                layout.header.officer_count.store(oc as u32, Ordering::Release);

                // Doors (up to 256)
                let dc = doors.len().min(MAX_DOORS);
                for (i, d) in doors.iter().take(dc).enumerate() {
                    let dst = &mut layout.doors[i];
                    dst.id = d.id;
                    dst.world_x = d.world_x;
                    dst.world_y = d.world_y;
                    dst.world_z = d.world_z;
                    dst.yaw_deg = d.yaw_deg;
                    dst.width_cm = d.width_cm;
                    dst.open_angle_deg = d.open_angle_deg;
                    dst.floor_index = d.floor_index;
                    dst.state = d.state;
                    dst.has_trap = u8::from(d.has_trap);
                    dst.trap_disarmed = u8::from(d.trap_disarmed);
                }
                layout.header.door_count.store(dc as u32, Ordering::Release);

                // Entities (up to 96)
                let ec = entities.len().min(MAX_ENTITIES);
                for (i, e) in entities.iter().take(ec).enumerate() {
                    let dst = &mut layout.entities[i];
                    dst.id = e.id;
                    dst.kind = e.kind;
                    dst.state = e.state;
                    dst.floor_index = e.floor_index;
                    dst.world_x = e.world_x;
                    dst.world_y = e.world_y;
                    dst.world_z = e.world_z;
                }
                layout.header.entity_count.store(ec as u32, Ordering::Release);

                // Objectives (up to 24)
                let objc = objectives.len().min(MAX_OBJECTIVES);
                for (i, ob) in objectives.iter().take(objc).enumerate() {
                    let dst = &mut layout.objectives[i];
                    dst.status = ob.status;
                    dst.is_soft = u8::from(ob.is_soft);
                    dst.progress = ob.progress;
                    dst.total = ob.total;
                    write_fixed_str(&mut dst.name, &ob.name);
                }
                layout
                    .header
                    .objective_count
                    .store(objc as u32, Ordering::Release);

                layout.header.world_seq.fetch_add(1, Ordering::Release);
            }
        }
    }

    pub fn clear_world_and_drain(&self) {
        self.clearing.store(true, Ordering::SeqCst);
        let mut spins = 0;
        while self.in_present.load(Ordering::SeqCst) && spins < 500 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            spins += 1;
        }
        if let Ok(mut q) = self.queue.lock() {
            q.pending_floors.clear();
            q.probe_request = None;
        }
        if let Ok(mut shm_guard) = self.shm.lock() {
            if let Some(shm) = shm_guard.as_mut() {
                shm.clear_world();
            }
        }
        self.clearing.store(false, Ordering::SeqCst);
        log_info("Cleared active world and pending floor captures cleanly.");
    }

    pub fn clamp_rt_dim(v: u32) -> u32 {
        v.clamp(64, MAX_MAP_WIDTH.min(MAX_MAP_HEIGHT) as u32)
    }
}
