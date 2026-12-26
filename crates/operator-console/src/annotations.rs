use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinKind {
    Cleared,
    Hostile,
    Civilian,
    Breach,
    Trap,
    Rally,
}

impl PinKind {
    pub const ALL: [PinKind; 6] = [
        PinKind::Cleared,
        PinKind::Hostile,
        PinKind::Civilian,
        PinKind::Breach,
        PinKind::Trap,
        PinKind::Rally,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            PinKind::Cleared => "Cleared",
            PinKind::Hostile => "Hostile",
            PinKind::Civilian => "Civilian",
            PinKind::Breach => "Breach",
            PinKind::Trap => "Trap",
            PinKind::Rally => "Rally",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            PinKind::Cleared => [66, 212, 126],
            PinKind::Hostile => [240, 74, 74],
            PinKind::Civilian => [74, 178, 255],
            PinKind::Breach => [246, 176, 56],
            PinKind::Trap => [255, 118, 42],
            PinKind::Rally => [212, 132, 255],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrawStroke {
    pub id: u64,
    pub floor_index: u8,
    /// 0 = Gold, 1 = Red, 2 = Blue
    pub team_color: u8,
    /// World coordinates `[world_x, world_y]`
    pub points: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TacticalPin {
    pub id: u64,
    pub floor_index: u8,
    pub kind: PinKind,
    pub label: String,
    pub world_x: f32,
    pub world_y: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnnotationStore {
    pub rev: u64,
    next_id: u64,
    pub strokes: Vec<DrawStroke>,
    pub pins: Vec<TacticalPin>,
}

impl AnnotationStore {
    pub fn add_stroke(&mut self, floor_index: u8, team_color: u8, points: Vec<[f32; 2]>) {
        if points.len() < 2 {
            return;
        }
        self.next_id += 1;
        self.strokes.push(DrawStroke {
            id: self.next_id,
            floor_index,
            team_color,
            points,
        });
        if self.strokes.len() > 250 {
            self.strokes.remove(0);
        }
        self.rev += 1;
    }

    pub fn add_pin(
        &mut self,
        floor_index: u8,
        kind: PinKind,
        label: String,
        world_x: f32,
        world_y: f32,
    ) {
        self.next_id += 1;
        let lbl = if label.trim().is_empty() {
            kind.display_name().to_string()
        } else {
            label.chars().take(18).collect()
        };
        self.pins.push(TacticalPin {
            id: self.next_id,
            floor_index,
            kind,
            label: lbl,
            world_x,
            world_y,
        });
        if self.pins.len() > 200 {
            self.pins.remove(0);
        }
        self.rev += 1;
    }

    pub fn remove_pin_by_id(&mut self, id: u64) -> bool {
        let before = self.pins.len();
        self.pins.retain(|p| p.id != id);
        if self.pins.len() != before {
            self.rev += 1;
            true
        } else {
            false
        }
    }

    pub fn remove_nearest_pin(
        &mut self,
        floor_index: u8,
        world_x: f32,
        world_y: f32,
        max_dist_world: f32,
    ) -> Option<u64> {
        let mut best_idx = None;
        let mut best_d = max_dist_world;
        for (i, p) in self.pins.iter().enumerate() {
            if p.floor_index != floor_index {
                continue;
            }
            let d = (p.world_x - world_x).hypot(p.world_y - world_y);
            if d <= best_d {
                best_d = d;
                best_idx = Some(i);
            }
        }
        if let Some(i) = best_idx {
            let removed = self.pins.remove(i);
            self.rev += 1;
            Some(removed.id)
        } else {
            None
        }
    }

    pub fn undo_last(&mut self, floor_index: u8) {
        let last_stroke_id = self
            .strokes
            .iter()
            .rev()
            .find(|s| s.floor_index == floor_index)
            .map(|s| s.id)
            .unwrap_or(0);
        let last_pin_id = self
            .pins
            .iter()
            .rev()
            .find(|p| p.floor_index == floor_index)
            .map(|p| p.id)
            .unwrap_or(0);

        if last_stroke_id == 0 && last_pin_id == 0 {
            return;
        }
        if last_stroke_id >= last_pin_id {
            if let Some(pos) = self.strokes.iter().rposition(|s| s.id == last_stroke_id) {
                self.strokes.remove(pos);
            }
        } else if let Some(pos) = self.pins.iter().rposition(|p| p.id == last_pin_id) {
            self.pins.remove(pos);
        }
        self.rev += 1;
    }

    pub fn clear_floor(&mut self, floor_index: u8) {
        let before = self.strokes.len() + self.pins.len();
        self.strokes.retain(|s| s.floor_index != floor_index);
        self.pins.retain(|p| p.floor_index != floor_index);
        if self.strokes.len() + self.pins.len() != before {
            self.rev += 1;
        }
    }

    pub fn clear_all(&mut self) {
        if !self.strokes.is_empty() || !self.pins.is_empty() {
            self.strokes.clear();
            self.pins.clear();
            self.rev += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_add_undo_clear_works() {
        let mut store = AnnotationStore::default();
        store.add_stroke(0, 0, vec![[0.0, 0.0], [100.0, 50.0]]);
        store.add_pin(0, PinKind::Breach, "C2".into(), 120.0, 60.0);
        store.add_pin(1, PinKind::Cleared, "".into(), 10.0, 20.0);
        assert_eq!(store.pins.last().unwrap().label, "Cleared");
        assert_eq!(store.strokes.len(), 1);
        assert_eq!(store.pins.len(), 2);

        store.undo_last(0); // removes Breach pin (id=2)
        assert_eq!(store.pins.len(), 1);
        assert_eq!(store.strokes.len(), 1);

        store.clear_floor(0);
        assert!(store.strokes.is_empty());
        assert_eq!(store.pins.len(), 1); // floor 1 untouched
    }

    #[test]
    fn remove_pin_by_id_and_nearest_works() {
        let mut store = AnnotationStore::default();
        store.add_pin(0, PinKind::Breach, "A".into(), 100.0, 200.0);
        store.add_pin(0, PinKind::Hostile, "B".into(), 500.0, 500.0);
        store.add_pin(1, PinKind::Cleared, "C".into(), 100.0, 200.0);

        // Out of range should not remove anything
        assert_eq!(store.remove_nearest_pin(0, 0.0, 0.0, 40.0), None);
        assert_eq!(store.pins.len(), 3);

        // Right-clicking near pin A on floor 0 removes only pin A (leaving floor 1 pin C intact)
        let removed_id = store.remove_nearest_pin(0, 112.0, 195.0, 40.0);
        assert_eq!(removed_id, Some(1));
        assert_eq!(store.pins.len(), 2);

        // Removing by explicit ID (web right-click)
        assert!(store.remove_pin_by_id(2));
        assert!(!store.remove_pin_by_id(999));
        assert_eq!(store.pins.len(), 1);
        assert_eq!(store.pins[0].floor_index, 1);
    }
}
