use std::collections::{HashMap, VecDeque};

use operator_ipc::protocol::{DoorTelemetry, EntityTelemetry, ObjectiveTelemetry};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSeverity {
    Info,
    Success,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionEvent {
    pub id: u64,
    pub timestamp_sec: f32,
    pub severity: EventSeverity,
    pub text: String,
}

pub struct OfficerBrief {
    pub slot: usize,
    pub callsign: String,
    pub status: u8,
    pub hp_percent: f32,
}

#[derive(Default)]
pub struct EventLogTracker {
    next_id: u64,
    pub events: VecDeque<MissionEvent>,
    prev_mission: String,
    prev_officer_status: HashMap<usize, u8>,
    prev_door_state: HashMap<u32, u8>,
    prev_entity_state: HashMap<u32, (u8, u8)>, // id -> (kind, state)
    prev_obj_status: HashMap<String, u8>,
    primed: bool,
}

impl EventLogTracker {
    pub fn push(&mut self, timestamp_sec: f32, severity: EventSeverity, text: impl Into<String>) {
        self.next_id += 1;
        self.events.push_front(MissionEvent {
            id: self.next_id,
            timestamp_sec,
            severity,
            text: text.into(),
        });
        while self.events.len() > 80 {
            self.events.pop_back();
        }
    }

    pub fn reset_for_mission(&mut self, mission_name: &str, elapsed_sec: f32) {
        self.prev_mission = mission_name.to_string();
        self.prev_officer_status.clear();
        self.prev_door_state.clear();
        self.prev_entity_state.clear();
        self.prev_obj_status.clear();
        self.primed = false;
        self.push(
            elapsed_sec,
            EventSeverity::Info,
            mission_name.to_string(),
        );
    }

    pub fn update(
        &mut self,
        mission_name: &str,
        elapsed_sec: f32,
        officers: &[OfficerBrief],
        doors: &[DoorTelemetry],
        entities: &[EntityTelemetry],
        objectives: &[ObjectiveTelemetry],
    ) {
        if mission_name != self.prev_mission && !mission_name.is_empty() && mission_name != "STANDBY" {
            self.reset_for_mission(mission_name, elapsed_sec);
        }

        if !self.primed {
            for o in officers {
                self.prev_officer_status.insert(o.slot, o.status);
            }
            for d in doors {
                self.prev_door_state.insert(d.id, d.state);
            }
            for e in entities {
                self.prev_entity_state.insert(e.id, (e.kind, e.state));
            }
            for obj in objectives {
                self.prev_obj_status.insert(obj.name.clone(), obj.status);
            }
            if !officers.is_empty() || !doors.is_empty() {
                self.primed = true;
            }
            return;
        }

        // 1. Officer status changes
        for o in officers {
            if let Some(&old) = self.prev_officer_status.get(&o.slot) {
                if old != o.status {
                    match o.status {
                        1 => self.push(
                            elapsed_sec,
                            EventSeverity::Warning,
                            format!("{} INJURED ({:.0}% HP)", o.callsign, o.hp_percent),
                        ),
                        2 => self.push(
                            elapsed_sec,
                            EventSeverity::Critical,
                            format!("{} INCAPACITATED!", o.callsign),
                        ),
                        3 => self.push(
                            elapsed_sec,
                            EventSeverity::Critical,
                            format!("{} KIA — OFFICER DOWN!", o.callsign),
                        ),
                        _ => {}
                    }
                }
            }
            self.prev_officer_status.insert(o.slot, o.status);
        }

        // 2. Door state changes (wedged / breached)
        for d in doors {
            if let Some(&old) = self.prev_door_state.get(&d.id) {
                if old != d.state {
                    match d.state {
                        3 => self.push(
                            elapsed_sec,
                            EventSeverity::Info,
                            format!("Door #{} WEDGED (Floor {})", d.id, d.floor_index + 1),
                        ),
                        4 => self.push(
                            elapsed_sec,
                            EventSeverity::Warning,
                            format!("Door #{} BREACHED (Floor {})", d.id, d.floor_index + 1),
                        ),
                        _ => {}
                    }
                }
            }
            self.prev_door_state.insert(d.id, d.state);
        }

        // 3. Entity Fair TOC events (restrained / down / secured)
        for e in entities {
            if let Some(&(_, old_state)) = self.prev_entity_state.get(&e.id) {
                if old_state != e.state && e.state >= 2 {
                    let who = match e.kind {
                        0 => "Suspect",
                        1 => "Civilian",
                        _ => "Evidence",
                    };
                    let (sev, action) = match e.state {
                        2 => (EventSeverity::Success, "RESTRAINED / REPORTED"),
                        3 => (EventSeverity::Warning, "NEUTRALIZED"),
                        4 => (EventSeverity::Success, "SECURED TO TOC"),
                        _ => (EventSeverity::Info, "UPDATED"),
                    };
                    self.push(elapsed_sec, sev, format!("{who} #{}: {action}", e.id));
                }
            }
            self.prev_entity_state.insert(e.id, (e.kind, e.state));
        }

        // 4. Objective updates
        for obj in objectives {
            if let Some(&old_status) = self.prev_obj_status.get(&obj.name) {
                if old_status != obj.status {
                    match obj.status {
                        1 => self.push(
                            elapsed_sec,
                            EventSeverity::Success,
                            format!("OBJECTIVE COMPLETE: {}", obj.name),
                        ),
                        2 => self.push(
                            elapsed_sec,
                            EventSeverity::Critical,
                            format!("OBJECTIVE FAILED: {}", obj.name),
                        ),
                        _ => {}
                    }
                }
            }
            self.prev_obj_status.insert(obj.name.clone(), obj.status);
        }
    }
}
