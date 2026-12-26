use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};

use crate::protocol::MapBounds;

pub const SHM_MAGIC: [u8; 8] = *b"RONMAP07";
pub const SHM_VERSION: u32 = 7;

pub const MAX_OFFICERS: usize = 16;
pub const MAX_DOORS: usize = 256;
pub const MAX_ENTITIES: usize = 96;
pub const MAX_OBJECTIVES: usize = 24;

pub const MAX_FLOORS: usize = 6;
pub const MAX_MAP_WIDTH: usize = 4096;
pub const MAX_MAP_HEIGHT: usize = 4096;
pub const MAX_MAP_BYTES: usize = MAX_MAP_WIDTH * MAX_MAP_HEIGHT * 4;

pub const GRAPHICS_API_UNKNOWN: u32 = 0;
pub const GRAPHICS_API_DX11: u32 = 1;
pub const GRAPHICS_API_DX12: u32 = 2;

pub const VISUAL_MODE_UNLIT_BASECOLOR: u32 = 0;
pub const VISUAL_MODE_LIT_FINAL: u32 = 1;

/// 2-way Command Mailbox written by `RoNOperatorConsole.exe` (Desktop or Web App)
/// and forwarded by `ron_operator_bridge.dll` to UE4SS Lua.
#[repr(C)]
pub struct SharedCommandMailbox {
    pub cmd_seq: AtomicU64,
    /// 0 = Unlit BaseColor (clean readable blueprint), 1 = Lit FinalColorLDR
    pub visual_mode: AtomicU32,
    /// Ceiling-slice height offset above floor in cm (default 235, range 140..420)
    pub slice_height_cm: AtomicU32,
    /// 0 = Fast 2048x2048 (1x1) per floor, 1 = HD 2x2 stitched 4096x4096 per floor
    pub hd_stitch: AtomicU32,
    /// Map camera exposure bias in tenths of EV (e.g. -5 = -0.5 EV, range -40..=40)
    pub exposure_ev_x10: AtomicI32,
    /// Incremented to request an immediate floor re-capture
    pub recapture_seq: AtomicU32,
    /// Incremented to request a full world/door/squad rescan
    pub rescan_seq: AtomicU32,
}

#[repr(C)]
pub struct SharedHeader {
    pub magic: [u8; 8],
    pub version: u32,
    pub graphics_api: AtomicU32,
    pub heartbeat_ms: AtomicU64,
    pub world_seq: AtomicU64,
    pub probe_calibrated: AtomicU32,
    pub officer_count: AtomicU32,
    pub door_count: AtomicU32,
    pub entity_count: AtomicU32,
    pub objective_count: AtomicU32,
    pub floor_count: AtomicU32,
    pub mission_elapsed_sec: f32,
    pub mission_name: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SharedOfficer {
    pub active: u8,
    pub team_id: u8,
    pub is_local: u8,
    pub is_ai: u8,
    pub status: u8,
    pub floor_index: u8,
    pub wedges_count: u8,
    pub has_nvg_on: u8,
    pub slot: u32,
    pub hp_percent: f32,
    pub world_x: f32,
    pub world_y: f32,
    pub world_z: f32,
    pub yaw_deg: f32,
    pub callsign: [u8; 32],
    pub weapon_name: [u8; 32],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SharedDoor {
    pub id: u32,
    pub world_x: f32,
    pub world_y: f32,
    pub world_z: f32,
    pub yaw_deg: f32,
    pub width_cm: f32,
    pub open_angle_deg: f32,
    pub floor_index: u8,
    pub state: u8,
    pub has_trap: u8,
    pub trap_disarmed: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SharedEntity {
    pub id: u32,
    pub kind: u8,
    pub state: u8,
    pub floor_index: u8,
    pub _pad: u8,
    pub world_x: f32,
    pub world_y: f32,
    pub world_z: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SharedObjective {
    pub status: u8,
    pub is_soft: u8,
    pub progress: u16,
    pub total: u16,
    pub _pad: u16,
    pub name: [u8; 64],
}

#[repr(C)]
pub struct SharedMapFloor {
    pub active: AtomicU32,
    pub version_seq: AtomicU64,
    pub width: AtomicU32,
    pub height: AtomicU32,
    pub visual_mode: AtomicU32,
    pub z_min: f32,
    pub z_max: f32,
    pub floor_z: f32,
    pub has_bounds: u32,
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
    pub rotation_deg: f32,
    pub name: [u8; 32],
    pub pixels: [u8; MAX_MAP_BYTES],
}

#[repr(C)]
pub struct SharedMemoryLayout {
    pub header: SharedHeader,
    pub commands: SharedCommandMailbox,
    pub officers: [SharedOfficer; MAX_OFFICERS],
    pub doors: [SharedDoor; MAX_DOORS],
    pub entities: [SharedEntity; MAX_ENTITIES],
    pub objectives: [SharedObjective; MAX_OBJECTIVES],
    pub floors: [SharedMapFloor; MAX_FLOORS],
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn write_fixed_str<const N: usize>(dst: &mut [u8; N], src: &str) {
    dst.fill(0);
    let bytes = src.as_bytes();
    let len = bytes.len().min(N - 1);
    dst[..len].copy_from_slice(&bytes[..len]);
}

pub fn read_fixed_str<const N: usize>(src: &[u8; N]) -> String {
    let end = src.iter().position(|&b| b == 0).unwrap_or(N);
    String::from_utf8_lossy(&src[..end]).into_owned()
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// Read-write view into Windows Shared Memory (used by `operator-bridge` and `operator-console`
/// so the Console can read world/floor state AND write to the 2-way `CommandMailbox`).
pub struct ShmHandle {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

unsafe impl Send for ShmHandle {}
unsafe impl Sync for ShmHandle {}

impl ShmHandle {
    pub fn create_or_open(name: &str) -> Result<Self, String> {
        let size = std::mem::size_of::<SharedMemoryLayout>();
        let size_high = ((size as u64) >> 32) as u32;
        let size_low = (size as u64 & 0xFFFF_FFFF) as u32;
        let wide = to_wide(name);

        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                size_high,
                size_low,
                PCWSTR(wide.as_ptr()),
            )
            .map_err(|e| format!("CreateFileMappingW({name}) failed: {e}"))?;

            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return Err(format!("MapViewOfFile({name}) returned null"));
            }

            let shm = Self { handle, view };
            let layout = shm.layout_mut();
            if layout.header.magic != SHM_MAGIC || layout.header.version != SHM_VERSION {
                std::ptr::write_bytes(layout as *mut SharedMemoryLayout, 0, 1);
                layout.header.magic = SHM_MAGIC;
                layout.header.version = SHM_VERSION;
                // Sensible default 2-way command settings (Realistic Lit + Fast 2048 1x1 + 0.0 EV on 3.0 baseline)
                layout
                    .commands
                    .visual_mode
                    .store(VISUAL_MODE_LIT_FINAL, Ordering::Relaxed);
                layout.commands.slice_height_cm.store(235, Ordering::Relaxed);
                layout.commands.hd_stitch.store(0, Ordering::Relaxed);
                layout.commands.exposure_ev_x10.store(0, Ordering::Relaxed);
            }
            Ok(shm)
        }
    }

    pub fn open_existing(name: &str) -> Result<Self, String> {
        let size = std::mem::size_of::<SharedMemoryLayout>();
        let wide = to_wide(name);

        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(wide.as_ptr()))
                .map_err(|e| format!("OpenFileMappingW({name}) failed: {e}"))?;

            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return Err(format!("MapViewOfFile({name}) returned null"));
            }

            let shm = Self { handle, view };
            let header = &shm.layout().header;
            if header.magic != SHM_MAGIC || header.version != SHM_VERSION {
                return Err("Shared memory magic/version mismatch".into());
            }
            Ok(shm)
        }
    }

    pub fn layout(&self) -> &SharedMemoryLayout {
        unsafe { &*(self.view.Value as *const SharedMemoryLayout) }
    }

    pub fn layout_mut(&self) -> &mut SharedMemoryLayout {
        unsafe { &mut *(self.view.Value as *mut SharedMemoryLayout) }
    }

    pub fn touch_heartbeat(&self, graphics_api: u32, probe_calibrated: bool) {
        let h = &self.layout().header;
        h.graphics_api.store(graphics_api, Ordering::Relaxed);
        h.probe_calibrated
            .store(u32::from(probe_calibrated), Ordering::Relaxed);
        h.heartbeat_ms.store(now_ms(), Ordering::Release);
    }

    /// Writes a full floor image (`quadrant = None`) or blits one 1024x1024 quadrant
    /// (`quadrant = Some(0..3)` -> TL/TR/BL/BR) into a 2048x2048 stitched floor buffer.
    pub fn write_floor_pixels(
        &self,
        floor_idx: usize,
        name: &str,
        z_min: f32,
        z_max: f32,
        floor_z: f32,
        bounds: Option<MapBounds>,
        src_w: u32,
        src_h: u32,
        visual_mode: u8,
        quadrant: Option<u8>,
        rgba: &[u8],
    ) -> bool {
        if floor_idx >= MAX_FLOORS {
            return false;
        }
        let sw = (src_w as usize).min(MAX_MAP_WIDTH);
        let sh = (src_h as usize).min(MAX_MAP_HEIGHT);
        if sw == 0 || sh == 0 || rgba.len() < sw * sh * 4 {
            return false;
        }

        let fl = &mut self.layout_mut().floors[floor_idx];
        write_fixed_str(&mut fl.name, name);
        fl.z_min = z_min;
        fl.z_max = z_max;
        fl.floor_z = floor_z;

        if let Some(b) = bounds {
            if b.is_valid() {
                fl.has_bounds = 1;
                fl.min_x = b.min_x;
                fl.min_y = b.min_y;
                fl.max_x = b.max_x;
                fl.max_y = b.max_y;
                fl.rotation_deg = b.rotation_deg;
            }
        }

        match quadrant {
            None => {
                let needed = sw * sh * 4;
                fl.pixels[..needed].copy_from_slice(&rgba[..needed]);
                fl.width.store(sw as u32, Ordering::Relaxed);
                fl.height.store(sh as u32, Ordering::Relaxed);
            }
            Some(q) => {
                let full_w = (sw * 2).min(MAX_MAP_WIDTH);
                let full_h = (sh * 2).min(MAX_MAP_HEIGHT);
                let ox = if (q & 1) != 0 { sw } else { 0 };
                let oy = if (q & 2) != 0 { sh } else { 0 };
                for y in 0..sh {
                    if oy + y >= full_h {
                        break;
                    }
                    let dst_off = ((oy + y) * full_w + ox) * 4;
                    let src_off = y * sw * 4;
                    let copy_bytes = sw.min(full_w.saturating_sub(ox)) * 4;
                    fl.pixels[dst_off..dst_off + copy_bytes]
                        .copy_from_slice(&rgba[src_off..src_off + copy_bytes]);
                }
                fl.width.store(full_w as u32, Ordering::Relaxed);
                fl.height.store(full_h as u32, Ordering::Relaxed);
            }
        }

        fl.visual_mode
            .store(u32::from(visual_mode), Ordering::Relaxed);
        fl.active.store(1, Ordering::Relaxed);
        fl.version_seq.fetch_add(1, Ordering::Release);
        true
    }

    pub fn floor_bounds(&self, floor_idx: usize) -> Option<MapBounds> {
        if floor_idx >= MAX_FLOORS {
            return None;
        }
        let fl = &self.layout().floors[floor_idx];
        if fl.has_bounds == 0 {
            return None;
        }
        let b = MapBounds {
            min_x: fl.min_x,
            min_y: fl.min_y,
            max_x: fl.max_x,
            max_y: fl.max_y,
            rotation_deg: fl.rotation_deg,
        };
        b.is_valid().then_some(b)
    }

    pub fn clear_world(&self) {
        let layout = self.layout_mut();
        layout.header.officer_count.store(0, Ordering::Release);
        layout.header.door_count.store(0, Ordering::Release);
        layout.header.entity_count.store(0, Ordering::Release);
        layout.header.objective_count.store(0, Ordering::Release);
        layout.header.floor_count.store(0, Ordering::Release);
        for fl in &mut layout.floors {
            fl.active.store(0, Ordering::Release);
            fl.has_bounds = 0;
        }
        layout.header.world_seq.fetch_add(1, Ordering::Release);
    }
}

impl Drop for ShmHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shm_multi_floor_and_2x2_stitch_and_commands() {
        let name = format!("Local\\RoNOperatorMapTest_{}", std::process::id());
        let writer = ShmHandle::create_or_open(&name).expect("create shm");
        let reader = ShmHandle::open_existing(&name).expect("open shm");

        let bounds = MapBounds {
            min_x: -2000.0,
            min_y: -2000.0,
            max_x: 2000.0,
            max_y: 2000.0,
            rotation_deg: 0.0,
        };

        // Test 2x2 stitching of 4x4 tiles into 8x8 floor
        let q0 = vec![10u8; 4 * 4 * 4];
        let q3 = vec![200u8; 4 * 4 * 4];
        assert!(writer.write_floor_pixels(0, "1F", -100.0, 220.0, 0.0, Some(bounds), 4, 4, 1, Some(0), &q0));
        assert!(writer.write_floor_pixels(0, "1F", -100.0, 220.0, 0.0, Some(bounds), 4, 4, 1, Some(3), &q3));

        let fl = &reader.layout().floors[0];
        assert_eq!(fl.width.load(Ordering::Acquire), 8);
        assert_eq!(fl.height.load(Ordering::Acquire), 8);
        assert_eq!(fl.pixels[0], 10); // Top-left pixel of Q0
        assert_eq!(fl.pixels[(4 * 8 + 4) * 4], 200); // Top-left pixel of Q3 (BR)
        assert_eq!(reader.floor_bounds(0), Some(bounds));

        // Test 2-way command mailbox write from reader -> observed by writer
        reader.layout().commands.visual_mode.store(VISUAL_MODE_LIT_FINAL, Ordering::Relaxed);
        reader.layout().commands.slice_height_cm.store(280, Ordering::Relaxed);
        reader.layout().commands.cmd_seq.fetch_add(1, Ordering::Release);

        assert_eq!(writer.layout().commands.cmd_seq.load(Ordering::Acquire), 1);
        assert_eq!(writer.layout().commands.visual_mode.load(Ordering::Relaxed), 1);
        assert_eq!(writer.layout().commands.slice_height_cm.load(Ordering::Relaxed), 280);
    }
}
