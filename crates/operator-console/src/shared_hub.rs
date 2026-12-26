use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use operator_ipc::protocol::{DoorTelemetry, EntityTelemetry, MapBounds, ObjectiveTelemetry};
use serde::{Deserialize, Serialize};

use crate::annotations::{AnnotationStore, PinKind};
use crate::event_log::MissionEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapVariantKey {
    pub floor_index: usize,
    /// 0 = Unlit Blueprint, 1 = Realistic Lit
    pub visual_mode: u8,
    /// false = Standard 2K (2048x2048), true = HD 4K (4096x4096)
    pub hd: bool,
}

impl MapVariantKey {
    pub fn variant_str(visual_mode: u8, hd: bool) -> String {
        format!("{}_{}", visual_mode, u8::from(hd))
    }
}

#[derive(Debug, Clone)]
pub struct CachedFloorWebp {
    pub version_seq: u64,
    pub webp_bytes: Vec<u8>,
}

/// Encodes an RGBA8 floor buffer into a compact lossless VP8L WebP image.
pub fn encode_lossless_webp(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return Err("Invalid RGBA dimensions for WebP encoding".into());
    }
    let mut buf = Vec::with_capacity(((width * height) as usize) / 4);
    let encoder = image_webp::WebPEncoder::new(&mut buf);
    encoder
        .encode(rgba, width, height, image_webp::ColorType::Rgba8)
        .map_err(|e| format!("WebP lossless encode failed: {e:?}"))?;
    Ok(buf)
}

/// Decodes a cached lossless WebP image back into RGBA8 pixels for instant Desktop switching.
pub fn decode_webp_to_rgba(webp_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(webp_bytes))
        .map_err(|e| format!("WebP decode header failed: {e:?}"))?;
    let (w, h) = decoder.dimensions();
    let has_alpha = decoder.has_alpha();
    let out_len = decoder
        .output_buffer_size()
        .ok_or_else(|| "WebP output buffer size overflow".to_string())?;
    let mut raw = vec![0u8; out_len];
    decoder
        .read_image(&mut raw)
        .map_err(|e| format!("WebP decode pixels failed: {e:?}"))?;

    if has_alpha {
        Ok((w, h, raw))
    } else {
        let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
        for chunk in raw.as_chunks::<3>().0 {
            rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
        }
        Ok((w, h, rgba))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebFloorMeta {
    pub floor_index: usize,
    pub active: bool,
    pub name: String,
    pub z_min: f32,
    pub z_max: f32,
    pub floor_z: f32,
    pub width: u32,
    pub height: u32,
    pub version_seq: u64,
    pub bounds: Option<MapBounds>,
    /// Available cached lossless WebP variants on this floor: `"<mode>_<0|1>" -> version_seq`
    pub variants: HashMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebOfficer {
    pub slot: usize,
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
    pub trail: Vec<[f32; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandState {
    pub slice_height_cm: u32,
    pub exposure_ev: f32,
}

impl Default for CommandState {
    fn default() -> Self {
        Self {
            slice_height_cm: 235,
            exposure_ev: 0.0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebStateSnapshot {
    pub connected: bool,
    pub demo_mode: bool,
    pub api_label: String,
    pub probe_calibrated: bool,
    pub mission_name: String,
    pub mission_elapsed_sec: f32,
    pub cache_generation: u64,
    pub floors: Vec<WebFloorMeta>,
    pub officers: Vec<WebOfficer>,
    pub doors: Vec<DoorTelemetry>,
    pub entities: Vec<EntityTelemetry>,
    pub objectives: Vec<ObjectiveTelemetry>,
    pub events: Vec<MissionEvent>,
    pub annotations: AnnotationStore,
    pub command_state: CommandState,
    pub pin_required: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AnnotationAction {
    AddStroke {
        floor_index: u8,
        team_color: u8,
        points: Vec<[f32; 2]>,
    },
    AddPin {
        floor_index: u8,
        kind: PinKind,
        #[serde(default)]
        label: String,
        world_x: f32,
        world_y: f32,
    },
    RemovePin {
        id: u64,
    },
    Undo {
        floor_index: u8,
    },
    ClearFloor {
        floor_index: u8,
    },
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct EnsureVariantRequest {
    pub visual_mode: u8,
    pub hd: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RemoteCommandRequest {
    /// Web requests a specific `(visual_mode, hd)` variant to be captured into the shared WebP
    /// cache ONLY if it isn't cached yet — never switches Desktop's own selected view!
    pub ensure_variant: Option<EnsureVariantRequest>,
    pub slice_height_cm: Option<u32>,
    pub exposure_ev: Option<f32>,
    #[serde(default)]
    pub recapture: bool,
    #[serde(default)]
    pub rescan: bool,
}

pub struct SharedHub {
    pub snapshot: WebStateSnapshot,
    pub snapshot_json: Arc<String>,
    pub snapshot_seq: u64,
    pub annotations: AnnotationStore,
    /// Lossless WebP cache keyed by `(floor_index, visual_mode, hd)`. Cleared on map unload!
    pub floor_cache: HashMap<MapVariantKey, CachedFloorWebp>,
    pub cache_generation: u64,
    next_cache_ver: u64,
    pub pending_commands: Vec<RemoteCommandRequest>,
    pub pin_enabled: bool,
    pub operator_pin: String,
    pub bound_port: u16,
    pub lan_ip: String,
}

impl SharedHub {
    pub fn new(demo_mode: bool) -> Arc<Mutex<Self>> {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(4217);
        let pin = format!("{:04}", (seed % 9000) + 1000);
        let initial = WebStateSnapshot {
            demo_mode,
            cache_generation: 1,
            ..Default::default()
        };
        let initial_json = Arc::new(serde_json::to_string(&initial).unwrap_or_else(|_| "{}".into()));

        Arc::new(Mutex::new(Self {
            snapshot: initial,
            snapshot_json: initial_json,
            snapshot_seq: 1,
            annotations: AnnotationStore::default(),
            floor_cache: HashMap::new(),
            cache_generation: 1,
            next_cache_ver: 1,
            pending_commands: Vec::new(),
            pin_enabled: false,
            operator_pin: pin,
            bound_port: 8765,
            lan_ip: detect_lan_ip(),
        }))
    }

    pub fn clear_floor_cache(&mut self) {
        if !self.floor_cache.is_empty() {
            self.floor_cache.clear();
            self.floor_cache.shrink_to_fit();
        }
        self.cache_generation = self.cache_generation.wrapping_add(1);
    }

    pub fn store_floor_webp_bytes(
        &mut self,
        key: MapVariantKey,
        webp_bytes: Vec<u8>,
    ) -> u64 {
        let ver = self.next_cache_ver;
        self.next_cache_ver = self.next_cache_ver.wrapping_add(1).max(1);
        self.floor_cache.insert(
            key,
            CachedFloorWebp {
                version_seq: ver,
                webp_bytes,
            },
        );
        ver
    }

    pub fn variants_for_floor(&self, floor_index: usize) -> HashMap<String, u64> {
        let mut map = HashMap::new();
        for (k, v) in &self.floor_cache {
            if k.floor_index == floor_index {
                map.insert(MapVariantKey::variant_str(k.visual_mode, k.hd), v.version_seq);
            }
        }
        map
    }

    pub fn get_floor_webp(
        &self,
        floor_index: usize,
        visual_mode: Option<u8>,
        hd: Option<bool>,
    ) -> Option<&CachedFloorWebp> {
        if let (Some(m), Some(h)) = (visual_mode, hd) {
            if let Some(hit) = self.floor_cache.get(&MapVariantKey {
                floor_index,
                visual_mode: m,
                hd: h,
            }) {
                return Some(hit);
            }
        }
        // Fallback: return any cached variant for this floor (preferring matching mode or 2K Lit)
        for &(m, h) in &[
            (visual_mode.unwrap_or(1), hd.unwrap_or(false)),
            (1, false),
            (1, true),
            (0, false),
            (0, true),
        ] {
            if let Some(hit) = self.floor_cache.get(&MapVariantKey {
                floor_index,
                visual_mode: m,
                hd: h,
            }) {
                return Some(hit);
            }
        }
        None
    }

    pub fn publish_snapshot(&mut self, mut snapshot: WebStateSnapshot) {
        snapshot.cache_generation = self.cache_generation;
        for fl in &mut snapshot.floors {
            fl.variants = self.variants_for_floor(fl.floor_index);
        }
        self.snapshot = snapshot;
        self.snapshot_json =
            Arc::new(serde_json::to_string(&self.snapshot).unwrap_or_else(|_| "{}".into()));
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
    }

    pub fn verify_pin(&self, provided: Option<&str>) -> bool {
        if !self.pin_enabled {
            return true;
        }
        provided
            .map(|p| p.trim() == self.operator_pin)
            .unwrap_or(false)
    }

    pub fn apply_annotation_action(&mut self, action: AnnotationAction) {
        match action {
            AnnotationAction::AddStroke {
                floor_index,
                team_color,
                points,
            } => {
                self.annotations.add_stroke(floor_index, team_color, points);
            }
            AnnotationAction::AddPin {
                floor_index,
                kind,
                label,
                world_x,
                world_y,
            } => {
                self.annotations
                    .add_pin(floor_index, kind, label, world_x, world_y);
            }
            AnnotationAction::RemovePin { id } => {
                self.annotations.remove_pin_by_id(id);
            }
            AnnotationAction::Undo { floor_index } => {
                self.annotations.undo_last(floor_index);
            }
            AnnotationAction::ClearFloor { floor_index } => {
                self.annotations.clear_floor(floor_index);
            }
        }
        self.snapshot.annotations = self.annotations.clone();
        self.snapshot_json =
            Arc::new(serde_json::to_string(&self.snapshot).unwrap_or_else(|_| "{}".into()));
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
    }
}

fn detect_lan_ip() -> String {
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_webp_roundtrip_and_unload_cache_clear() {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        for i in 0..64 {
            rgba[i * 4] = (i * 3) as u8;
            rgba[i * 4 + 1] = (i * 5) as u8;
            rgba[i * 4 + 2] = (255 - i * 2) as u8;
            rgba[i * 4 + 3] = 255;
        }
        let webp = encode_lossless_webp(&rgba, 8, 8).expect("encode lossless webp");
        assert_eq!(&webp[0..4], b"RIFF");
        assert_eq!(&webp[8..12], b"WEBP");

        let (w, h, decoded) = decode_webp_to_rgba(&webp).expect("decode webp");
        assert_eq!((w, h), (8, 8));
        assert_eq!(decoded, rgba, "lossless WebP must preserve exact RGBA pixels");

        let hub = SharedHub::new(true);
        let mut h = hub.lock().unwrap();
        let k2k = MapVariantKey { floor_index: 0, visual_mode: 1, hd: false };
        let k4k = MapVariantKey { floor_index: 0, visual_mode: 1, hd: true };
        h.store_floor_webp_bytes(k2k, webp.clone());
        h.store_floor_webp_bytes(k4k, webp);
        assert_eq!(h.variants_for_floor(0).len(), 2);

        h.clear_floor_cache();
        assert!(h.floor_cache.is_empty());
        assert!(h.variants_for_floor(0).is_empty());
    }
}
