use serde::{Deserialize, Deserializer, Serialize};

/// Messages sent as newline-delimited JSON over `\\.\pipe\RoNOperatorControl`
/// from the UE4SS Lua controller to `ron_operator_bridge.dll`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    /// Sent once per session so the bridge DLL auto-discovers UE 5.3's
    /// `UTextureRenderTarget2D -> ID3D11Texture2D / ID3D12Resource` pointer chain.
    Probe {
        rt_addr: u64,
        width: u32,
        height: u32,
    },

    /// Registers a floor's orthographic render target (either full 1024x1024 or one quadrant
    /// 0..3 of a 2x2 stitched 2048x2048 HD floor map) to be read back once into Shared Memory.
    CaptureFloor {
        mission_name: String,
        floor_index: u32,
        floor_name: String,
        #[serde(default)]
        z_min: f32,
        #[serde(default)]
        z_max: f32,
        #[serde(default)]
        floor_z: f32,
        rt_addr: u64,
        rt_width: u32,
        rt_height: u32,
        /// 0 = Unlit Blueprint, 1 = Realistic Lit
        #[serde(default = "default_visual_mode")]
        visual_mode: u8,
        /// `None` = direct full capture into floor buffer; `Some(0..3)` = 2x2 tile (0=TL, 1=TR, 2=BL, 3=BR).
        #[serde(default)]
        quadrant: Option<u8>,
        #[serde(default, deserialize_with = "deserialize_opt_map_bounds")]
        map_bounds: Option<MapBounds>,
    },

    /// High-frequency (15-20 Hz) world state: up to 16 officers, doors, entities, and objectives.
    WorldSync {
        #[serde(default)]
        mission_name: String,
        #[serde(default)]
        mission_elapsed_sec: f32,
        #[serde(default)]
        floors_meta: Vec<FloorMeta>,
        #[serde(default)]
        officers: Vec<OfficerTelemetry>,
        #[serde(default)]
        doors: Vec<DoorTelemetry>,
        #[serde(default)]
        entities: Vec<EntityTelemetry>,
        #[serde(default)]
        objectives: Vec<ObjectiveTelemetry>,
    },

    /// Sent immediately on level transition / unload so the bridge drops all UE texture pointers.
    ClearWorld,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
pub struct MapBounds {
    /// World X/Y mapped to UV (0, 0) (top-left of floor image).
    pub min_x: f32,
    pub min_y: f32,
    /// World X/Y mapped to UV (1, 1) (bottom-right of floor image).
    pub max_x: f32,
    pub max_y: f32,
    #[serde(default)]
    pub rotation_deg: f32,
}

#[derive(Deserialize)]
struct RawMapBounds {
    min_x: Option<f32>,
    min_y: Option<f32>,
    max_x: Option<f32>,
    max_y: Option<f32>,
    #[serde(default)]
    rotation_deg: Option<f32>,
}

fn deserialize_opt_map_bounds<'de, D>(deserializer: D) -> Result<Option<MapBounds>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw: Option<RawMapBounds> = Option::deserialize(deserializer)?;
    let Some(r) = raw else {
        return Ok(None);
    };
    match (r.min_x, r.min_y, r.max_x, r.max_y) {
        (Some(min_x), Some(min_y), Some(max_x), Some(max_y)) => {
            let b = MapBounds {
                min_x,
                min_y,
                max_x,
                max_y,
                rotation_deg: r.rotation_deg.unwrap_or(0.0),
            };
            Ok(b.is_valid().then_some(b))
        }
        _ => Ok(None),
    }
}

impl MapBounds {
    pub fn is_valid(&self) -> bool {
        (self.max_x - self.min_x).abs() > 1.0 && (self.max_y - self.min_y).abs() > 1.0
    }

    pub fn world_to_uv(&self, world_x: f32, world_y: f32) -> (f32, f32) {
        if !self.is_valid() {
            return (0.5, 0.5);
        }
        let mut u = (world_x - self.min_x) / (self.max_x - self.min_x);
        let mut v = (world_y - self.min_y) / (self.max_y - self.min_y);

        if self.rotation_deg.abs() > 0.001 {
            let rad = self.rotation_deg.to_radians();
            let (s, c) = rad.sin_cos();
            let du = u - 0.5;
            let dv = v - 0.5;
            u = 0.5 + du * c - dv * s;
            v = 0.5 + du * s + dv * c;
        }
        (u, v)
    }

    pub fn uv_to_world(&self, u: f32, v: f32) -> (f32, f32) {
        if !self.is_valid() {
            return (0.0, 0.0);
        }
        let mut uu = u;
        let mut vv = v;
        if self.rotation_deg.abs() > 0.001 {
            let rad = (-self.rotation_deg).to_radians();
            let (s, c) = rad.sin_cos();
            let du = u - 0.5;
            let dv = v - 0.5;
            uu = 0.5 + du * c - dv * s;
            vv = 0.5 + du * s + dv * c;
        }
        (
            self.min_x + uu * (self.max_x - self.min_x),
            self.min_y + vv * (self.max_y - self.min_y),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FloorMeta {
    pub floor_index: u32,
    pub name: String,
    pub z_min: f32,
    pub z_max: f32,
    pub floor_z: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfficerTelemetry {
    pub slot: u32,
    pub callsign: String,
    #[serde(default)]
    pub weapon_name: String,
    /// 0 = Gold/Lead, 1 = Red, 2 = Blue, 3 = Other
    #[serde(default)]
    pub team_id: u8,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default)]
    pub is_ai: bool,
    /// 0 = OK, 1 = Injured, 2 = Down/Incapacitated, 3 = Dead
    #[serde(default)]
    pub status: u8,
    #[serde(default = "default_hp")]
    pub hp_percent: f32,
    pub world_x: f32,
    pub world_y: f32,
    pub world_z: f32,
    pub yaw_deg: f32,
    #[serde(default)]
    pub floor_index: u8,
    #[serde(default)]
    pub wedges_count: u8,
    #[serde(default)]
    pub has_nvg_on: bool,
}

/// Physical door in the level (rendered as vector schematic lines/arcs on top of the floor map).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoorTelemetry {
    pub id: u32,
    pub world_x: f32,
    pub world_y: f32,
    pub world_z: f32,
    pub yaw_deg: f32,
    #[serde(default = "default_door_width")]
    pub width_cm: f32,
    #[serde(default)]
    pub floor_index: u8,
    /// 0 = Closed, 1 = Open, 2 = Locked, 3 = Wedged, 4 = Breached/Destroyed
    #[serde(default)]
    pub state: u8,
    /// Actual live signed open angle in degrees (e.g. -90..+90; 0 when closed or unknown).
    #[serde(default)]
    pub open_angle_deg: f32,
    /// Only revealed in UI when optional "Extra Intel: Traps" layer is enabled.
    #[serde(default)]
    pub has_trap: bool,
    #[serde(default)]
    pub trap_disarmed: bool,
}

/// Non-SWAT entity (suspect, civilian, or dropped evidence).
/// In Fair TOC default mode, only `state >= 2` (Restrained/Reported/Secured) is shown.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityTelemetry {
    pub id: u32,
    /// 0 = Suspect, 1 = Civilian, 2 = Evidence
    pub kind: u8,
    /// 0 = Active/Unrestrained, 1 = Surrendered, 2 = Restrained/Reported, 3 = Down/Dead, 4 = Secured
    pub state: u8,
    pub world_x: f32,
    pub world_y: f32,
    pub world_z: f32,
    #[serde(default)]
    pub floor_index: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectiveTelemetry {
    pub name: String,
    /// 0 = In Progress, 1 = Completed, 2 = Failed
    #[serde(default)]
    pub status: u8,
    #[serde(default)]
    pub progress: u16,
    #[serde(default)]
    pub total: u16,
    #[serde(default)]
    pub is_soft: bool,
}

fn default_hp() -> f32 {
    100.0
}

fn default_door_width() -> f32 {
    110.0
}

fn default_visual_mode() -> u8 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_world_sync_and_capture_floor() {
        let msg = ControlMessage::CaptureFloor {
            mission_name: "213 Park Homes".into(),
            floor_index: 0,
            floor_name: "1F".into(),
            z_min: -100.0,
            z_max: 240.0,
            floor_z: 0.0,
            rt_addr: 0x1234_5678,
            rt_width: 1024,
            rt_height: 1024,
            visual_mode: 1,
            quadrant: Some(2),
            map_bounds: Some(MapBounds {
                min_x: -3000.0,
                min_y: -3000.0,
                max_x: 3000.0,
                max_y: 3000.0,
                rotation_deg: 0.0,
            }),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        let parsed: ControlMessage = serde_json::from_str(&json).expect("deserialize");
        match parsed {
            ControlMessage::CaptureFloor {
                floor_name,
                quadrant,
                ..
            } => {
                assert_eq!(floor_name, "1F");
                assert_eq!(quadrant, Some(2));
            }
            _ => panic!("unexpected variant"),
        }
    }

    #[test]
    fn world_uv_roundtrip_is_exact() {
        let b = MapBounds {
            min_x: -4000.0,
            min_y: -2500.0,
            max_x: 2000.0,
            max_y: 3500.0,
            rotation_deg: 0.0,
        };
        let (u, v) = b.world_to_uv(-1000.0, 500.0);
        assert!((u - 0.5).abs() < 1e-5);
        assert!((v - 0.5).abs() < 1e-5);
        let (wx, wy) = b.uv_to_world(u, v);
        assert!((wx - (-1000.0)).abs() < 1e-3);
        assert!((wy - 500.0).abs() < 1e-3);
    }

    #[test]
    fn null_map_bounds_degrades_cleanly_to_none() {
        let raw = r#"{"type":"capture_floor","mission_name":"Gas","floor_index":0,"floor_name":"1F","rt_addr":1,"rt_width":1024,"rt_height":1024,"map_bounds":{"min_x":null,"min_y":null,"max_x":null,"max_y":null}}"#;
        let parsed: ControlMessage = serde_json::from_str(raw).expect("parse");
        match parsed {
            ControlMessage::CaptureFloor { map_bounds, .. } => assert!(map_bounds.is_none()),
            _ => panic!("expected CaptureFloor"),
        }
    }
}
