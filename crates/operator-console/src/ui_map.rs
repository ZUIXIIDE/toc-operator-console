use egui::{Align2, Color32, FontId, Pos2, Rect, Rounding, Sense, Shape, Stroke, Ui, Vec2};

use crate::annotations::PinKind;
use crate::shared_hub::AnnotationAction;
use crate::state::{ConsoleState, FollowTarget, MapTool};

pub fn team_color(team_id: u8) -> Color32 {
    match team_id {
        0 => Color32::from_rgb(245, 196, 66),  // GOLD / Lead
        1 => Color32::from_rgb(238, 86, 86),   // RED element
        2 => Color32::from_rgb(76, 166, 255),  // BLUE element
        _ => Color32::from_rgb(160, 225, 180), // OTHER
    }
}

/// Renders identical crisp custom vector icons for each PinKind (used on both toolbar buttons & map pins).
pub fn draw_pin_icon(
    painter: &egui::Painter,
    kind: PinKind,
    center: Pos2,
    r: f32,
    color: Color32,
) {
    let sw = (r * 0.28).clamp(1.3_f32, 2.2_f32);
    match kind {
        PinKind::Cleared => {
            // Crisp 2-segment checkmark
            let p1 = center + Vec2::new(-r * 0.65, r * 0.05);
            let p2 = center + Vec2::new(-r * 0.15, r * 0.55);
            let p3 = center + Vec2::new(r * 0.72, -r * 0.52);
            painter.line_segment([p1, p2], Stroke::new(sw, color));
            painter.line_segment([p2, p3], Stroke::new(sw, color));
        }
        PinKind::Hostile => {
            // Alert triangle + exclamation
            let top = center + Vec2::new(0.0, -r * 0.78);
            let bl = center + Vec2::new(-r * 0.74, r * 0.62);
            let br = center + Vec2::new(r * 0.74, r * 0.62);
            painter.line_segment([top, br], Stroke::new(sw, color));
            painter.line_segment([br, bl], Stroke::new(sw, color));
            painter.line_segment([bl, top], Stroke::new(sw, color));
            painter.line_segment(
                [center + Vec2::new(0.0, -r * 0.30), center + Vec2::new(0.0, r * 0.14)],
                Stroke::new(sw, color),
            );
            painter.circle_filled(center + Vec2::new(0.0, r * 0.38), (r * 0.14).max(1.1), color);
        }
        PinKind::Civilian => {
            // Person silhouette (head + shoulders)
            painter.circle_filled(center + Vec2::new(0.0, -r * 0.36), r * 0.28, color);
            let s_pts = vec![
                center + Vec2::new(-r * 0.58, r * 0.58),
                center + Vec2::new(-r * 0.42, r * 0.08),
                center + Vec2::new(r * 0.42, r * 0.08),
                center + Vec2::new(r * 0.58, r * 0.58),
            ];
            painter.add(Shape::convex_polygon(s_pts, color, Stroke::NONE));
        }
        PinKind::Breach => {
            // 8-point tactical breach starburst
            let mut pts = Vec::with_capacity(16);
            for i in 0..16 {
                let ang = (i as f32) * std::f32::consts::TAU / 16.0 - std::f32::consts::FRAC_PI_2;
                let rad = if i % 2 == 0 { r * 0.80 } else { r * 0.34 };
                pts.push(center + Vec2::new(ang.cos() * rad, ang.sin() * rad));
            }
            for i in 0..16 {
                painter.line_segment([pts[i], pts[(i + 1) % 16]], Stroke::new(sw * 0.85, color));
            }
            painter.circle_filled(center, r * 0.24, color);
        }
        PinKind::Trap => {
            // Hazard diamond + center dot
            let pts = [
                center + Vec2::new(0.0, -r * 0.78),
                center + Vec2::new(r * 0.78, 0.0),
                center + Vec2::new(0.0, r * 0.78),
                center + Vec2::new(-r * 0.78, 0.0),
            ];
            for i in 0..4 {
                painter.line_segment([pts[i], pts[(i + 1) % 4]], Stroke::new(sw, color));
            }
            painter.line_segment(
                [center + Vec2::new(0.0, -r * 0.32), center + Vec2::new(0.0, r * 0.08)],
                Stroke::new(sw, color),
            );
            painter.circle_filled(center + Vec2::new(0.0, r * 0.32), (r * 0.14).max(1.1), color);
        }
        PinKind::Rally => {
            // Tactical flag (pole + pennant)
            let pole_top = center + Vec2::new(-r * 0.36, -r * 0.72);
            let pole_bot = center + Vec2::new(-r * 0.36, r * 0.72);
            painter.line_segment([pole_top, pole_bot], Stroke::new(sw, color));
            let flag = vec![
                pole_top,
                center + Vec2::new(r * 0.66, -r * 0.30),
                center + Vec2::new(-r * 0.36, r * 0.12),
            ];
            painter.add(Shape::convex_polygon(flag, color, Stroke::NONE));
        }
    }
}

fn draw_pen_icon(painter: &egui::Painter, center: Pos2, r: f32, color: Color32) {
    // Diagonal pencil/pen shaft + nib pointing bottom-left
    let tip = center + Vec2::new(-r * 0.72, r * 0.72);
    let nib_l = center + Vec2::new(-r * 0.56, r * 0.14);
    let nib_r = center + Vec2::new(-r * 0.14, r * 0.56);
    let top_l = center + Vec2::new(r * 0.24, -r * 0.66);
    let top_r = center + Vec2::new(r * 0.66, -r * 0.24);
    painter.add(Shape::convex_polygon(
        vec![nib_l, top_l, top_r, nib_r],
        color,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![tip, nib_l, nib_r],
        color,
        Stroke::NONE,
    ));
}

fn draw_pen_toolbar_button(
    ui: &mut Ui,
    label: &str,
    col: Color32,
    active: bool,
) -> egui::Response {
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, col);
    let desired = Vec2::new(22.0 + galley.size().x + 8.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    let bg = if active {
        Color32::from_rgb(34, 62, 96)
    } else if resp.hovered() {
        Color32::from_rgb(28, 38, 52)
    } else {
        Color32::from_rgb(20, 26, 36)
    };
    let border = if active {
        col
    } else {
        Color32::from_rgb(36, 48, 64)
    };

    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(4.0), bg);
    p.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, border));

    let icon_center = Pos2::new(rect.left() + 12.0, rect.center().y);
    draw_pen_icon(p, icon_center, 5.8, col);
    p.galley(
        Pos2::new(rect.left() + 22.0, rect.center().y - galley.size().y * 0.5),
        galley,
        col,
    );

    resp.on_hover_text(format!("Draw {label} tactical route"))
}

fn pin_toolbar_button(ui: &mut Ui, kind: PinKind, active: bool) -> egui::Response {
    let [r, g, b] = kind.rgb();
    let col = Color32::from_rgb(r, g, b);
    let label = kind.display_name();
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, col);
    let desired = Vec2::new(22.0 + galley.size().x + 8.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    let bg = if active {
        Color32::from_rgb(34, 62, 96)
    } else if resp.hovered() {
        Color32::from_rgb(28, 38, 52)
    } else {
        Color32::from_rgb(20, 26, 36)
    };
    let border = if active {
        col
    } else {
        Color32::from_rgb(36, 48, 64)
    };

    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(4.0), bg);
    p.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, border));

    let icon_center = Pos2::new(rect.left() + 12.0, rect.center().y);
    draw_pin_icon(p, kind, icon_center, 6.2, col);
    p.galley(
        Pos2::new(rect.left() + 22.0, rect.center().y - galley.size().y * 0.5),
        galley,
        col,
    );

    resp.on_hover_text(format!(
        "Left-click map to place {label} pin (right-click any pin to remove)"
    ))
}

pub fn draw_map_canvas(ui: &mut Ui, state: &mut ConsoleState) {
    // 1. Clean Grouped Canvas Toolbar
    ui.horizontal_wrapped(|ui| {
        // Floor Tabs with officer counts
        for f in 0..state.floors.len() {
            if !state.floors[f].active {
                continue;
            }
            let count = state
                .officers
                .iter()
                .filter(|o| o.active && o.floor_index as usize == f)
                .count();
            let label = if count > 0 {
                format!("{} ({count})", state.floors[f].name)
            } else {
                state.floors[f].name.clone()
            };
            let selected = state.selected_floor == f;
            let btn = egui::Button::new(
                egui::RichText::new(label)
                    .monospace()
                    .strong()
                    .size(12.0),
            )
            .fill(if selected {
                Color32::from_rgb(36, 78, 122)
            } else {
                Color32::from_rgb(22, 28, 38)
            });
            if ui.add(btn).clicked() {
                state.selected_floor = f;
                if state.follow_target != FollowTarget::None {
                    state.follow_target = FollowTarget::None;
                }
            }
        }

        ui.separator();

        // Navigation & Draw Tools
        if ui
            .selectable_label(
                state.active_tool == MapTool::Pan,
                egui::RichText::new("Pan").strong().size(11.5),
            )
            .on_hover_text("Pan & zoom map (Esc) - Right-click any pin to remove")
            .clicked()
        {
            state.active_tool = MapTool::Pan;
        }
        for (tid, lbl, col) in [
            (0u8, "Gold", team_color(0)),
            (1u8, "Red", team_color(1)),
            (2u8, "Blue", team_color(2)),
        ] {
            let active = state.active_tool == MapTool::Draw(tid);
            if draw_pen_toolbar_button(ui, lbl, col, active).clicked() {
                state.active_tool = MapTool::Draw(tid);
            }
        }

        ui.separator();

        // Matching Custom Vector Pin Buttons with Full Words
        for kind in PinKind::ALL {
            let active = state.active_tool == MapTool::Pin(kind);
            if pin_toolbar_button(ui, kind, active).clicked() {
                state.active_tool = MapTool::Pin(kind);
            }
        }

        if matches!(state.active_tool, MapTool::Pin(_)) {
            let note_resp = ui
                .add(
                    egui::TextEdit::singleline(&mut state.pin_label_draft)
                        .hint_text("Custom note...")
                        .desired_width(96.0),
                )
                .on_hover_text("Optional custom pin text (Right-click to clear)");
            if note_resp.secondary_clicked() {
                state.pin_label_draft.clear();
            }
        }

        ui.separator();

        if ui
            .small_button("Undo")
            .on_hover_text("Undo last drawing or pin (Ctrl+Z)")
            .clicked()
        {
            if let Ok(mut hub) = state.hub.lock() {
                hub.apply_annotation_action(AnnotationAction::Undo {
                    floor_index: state.selected_floor as u8,
                });
            }
        }
        if ui
            .small_button("Clear")
            .on_hover_text("Clear all drawings and pins on this floor")
            .clicked()
        {
            if let Ok(mut hub) = state.hub.lock() {
                hub.apply_annotation_action(AnnotationAction::ClearFloor {
                    floor_index: state.selected_floor as u8,
                });
            }
        }

        ui.separator();

        let follow_active = state.follow_target == FollowTarget::SquadOnFloor;
        if ui
            .selectable_label(
                follow_active,
                egui::RichText::new("Follow").strong().size(11.5),
            )
            .on_hover_text("Follow squad on your floor (F)")
            .clicked()
        {
            state.follow_target = if follow_active {
                FollowTarget::None
            } else {
                FollowTarget::SquadOnFloor
            };
        }
        if ui
            .small_button("Fit")
            .on_hover_text("Reset zoom & fit full building (R or 0)")
            .clicked()
        {
            state.map_zoom = 1.0;
            state.map_pan = Vec2::ZERO;
            state.follow_target = FollowTarget::None;
        }
    });

    ui.separator();

    // 2. Main Interactive Tactical Map Surface
    let avail = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 4.0, Color32::from_rgb(9, 13, 18));

    // Smooth scroll-wheel zoom around cursor
    if response.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.1 {
            let old_zoom = state.map_zoom;
            let factor = (1.0 + scroll * 0.0018).clamp(0.7, 1.35);
            state.map_zoom = (state.map_zoom * factor).clamp(0.6, 8.0);
            if let Some(hover) = response.hover_pos() {
                let rel = hover - rect.center() - state.map_pan;
                state.map_pan -= rel * (state.map_zoom / old_zoom - 1.0);
            }
        }
    }

    let secondary_drag = ui.input(|i| i.pointer.secondary_down() || i.pointer.middle_down());
    if response.dragged() && (secondary_drag || state.active_tool == MapTool::Pan) {
        state.map_pan += response.drag_delta();
        state.follow_target = FollowTarget::None;
    }

    let bounds = state.current_floor_bounds();
    let base_side = rect.width().min(rect.height()) * 0.96;
    let side = base_side * state.map_zoom;

    // Apply Follow camera lock (Follows whole squad on local player's floor, keeping user's zoom!)
    if let Some(b) = bounds {
        let target_world = match state.follow_target {
            FollowTarget::None => None,
            FollowTarget::Officer(slot) => state
                .officers
                .get(slot)
                .filter(|o| o.active)
                .map(|o| (o.world_x, o.world_y, o.floor_index as usize)),
            FollowTarget::SquadOnFloor => {
                let anchor = state
                    .officers
                    .iter()
                    .find(|o| o.active && o.is_local)
                    .or_else(|| state.officers.iter().find(|o| o.active));
                anchor.map(|a| {
                    let f = a.floor_index;
                    let same_floor: Vec<_> = state
                        .officers
                        .iter()
                        .filter(|o| o.active && o.floor_index == f)
                        .collect();
                    let n = same_floor.len().max(1) as f32;
                    let sx: f32 = same_floor.iter().map(|o| o.world_x).sum::<f32>() / n;
                    let sy: f32 = same_floor.iter().map(|o| o.world_y).sum::<f32>() / n;
                    (sx, sy, f as usize)
                })
            }
        };

        if let Some((wx, wy, fidx)) = target_world {
            if fidx < state.floors.len() && state.floors[fidx].active {
                state.selected_floor = fidx;
            }
            let (u, v) = b.world_to_uv(wx, wy);
            let desired_pan = Vec2::new((0.5 - u) * side, (0.5 - v) * side);
            state.map_pan = state.map_pan + (desired_pan - state.map_pan) * 0.22_f32;
        }
    }

    let map_rect = Rect::from_center_size(rect.center() + state.map_pan, Vec2::splat(side));

    draw_tactical_grid(&painter, rect, map_rect);

    if let Some(fl) = state.floors.get(state.selected_floor) {
        if let Some(tex) = &fl.texture {
            painter.image(
                tex.id(),
                map_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.rect_stroke(
                map_rect,
                2.0,
                Stroke::new(1.2_f32, Color32::from_rgb(48, 72, 98)),
            );
        } else {
            draw_empty_floor_placeholder(&painter, rect, state);
        }
    }

    if let Some(b) = bounds {
        let screen_to_world = |p: Pos2| -> [f32; 2] {
            let u = (p.x - map_rect.left()) / map_rect.width().max(1.0);
            let v = (p.y - map_rect.top()) / map_rect.height().max(1.0);
            let (wx, wy) = b.uv_to_world(u, v);
            [wx, wy]
        };

        match state.active_tool {
            MapTool::Draw(team_col) => {
                if !secondary_drag {
                    if response.drag_started() {
                        state.in_progress_stroke.clear();
                        if let Some(p) = response.interact_pointer_pos() {
                            state.in_progress_stroke.push(screen_to_world(p));
                        }
                    } else if response.dragged() {
                        if let Some(p) = response.interact_pointer_pos() {
                            let wpt = screen_to_world(p);
                            let push = state
                                .in_progress_stroke
                                .last()
                                .map(|l| (l[0] - wpt[0]).hypot(l[1] - wpt[1]) > 18.0)
                                .unwrap_or(true);
                            if push {
                                state.in_progress_stroke.push(wpt);
                            }
                        }
                    } else if response.drag_stopped() && state.in_progress_stroke.len() >= 2 {
                        let pts = std::mem::take(&mut state.in_progress_stroke);
                        if let Ok(mut hub) = state.hub.lock() {
                            hub.apply_annotation_action(AnnotationAction::AddStroke {
                                floor_index: state.selected_floor as u8,
                                team_color: team_col,
                                points: pts,
                            });
                        }
                    }
                }
            }
            MapTool::Pin(kind) => {
                if response.clicked() {
                    if let Some(p) = response.interact_pointer_pos() {
                        let [wx, wy] = screen_to_world(p);
                        let lbl = state.pin_label_draft.trim().to_string();
                        if let Ok(mut hub) = state.hub.lock() {
                            hub.apply_annotation_action(AnnotationAction::AddPin {
                                floor_index: state.selected_floor as u8,
                                kind,
                                label: lbl,
                                world_x: wx,
                                world_y: wy,
                            });
                        }
                    }
                }
            }
            MapTool::Pan => {}
        }

        let world_to_screen = |wx: f32, wy: f32| -> Pos2 {
            let (u, v) = b.world_to_uv(wx, wy);
            Pos2::new(
                map_rect.left() + u * map_rect.width(),
                map_rect.top() + v * map_rect.height(),
            )
        };
        let px_per_cm = map_rect.width() / (b.max_x - b.min_x).abs().max(1.0);

        // Right-click removes nearest pin within 18px
        if response.secondary_clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                let [wx, wy] = screen_to_world(p);
                let max_world = (18.0 / px_per_cm.max(0.0001)).max(20.0);
                if let Ok(mut hub) = state.hub.lock() {
                    if let Some(_id) = hub.annotations.remove_nearest_pin(
                        state.selected_floor as u8,
                        wx,
                        wy,
                        max_world,
                    ) {
                        let snap = hub.annotations.clone();
                        hub.snapshot.annotations = snap;
                        hub.snapshot_json = std::sync::Arc::new(
                            serde_json::to_string(&hub.snapshot).unwrap_or_else(|_| "{}".into()),
                        );
                        hub.snapshot_seq = hub.snapshot_seq.wrapping_add(1);
                    }
                }
            }
        }

        if state.show_doors {
            draw_doors_layer(&painter, state, &world_to_screen, px_per_cm);
        }
        draw_entities_layer(&painter, state, &world_to_screen);
        draw_annotations_layer(&painter, state, &world_to_screen, response.hover_pos());
        draw_officers_layer(&painter, state, &world_to_screen);

        // Subtle Zoom Pill (only visible when zoomed away from 100%)
        if (state.map_zoom - 1.0).abs() > 0.04 {
            let text = format!("{:.0}%", state.map_zoom * 100.0);
            let pos = Pos2::new(rect.left() + 12.0, rect.bottom() - 12.0);
            let galley = painter.layout_no_wrap(
                text.clone(),
                FontId::monospace(11.0),
                Color32::from_rgb(190, 212, 236),
            );
            let bg = Rect::from_min_size(
                Pos2::new(pos.x - 6.0, pos.y - galley.size().y - 4.0),
                galley.size() + Vec2::new(12.0, 8.0),
            );
            painter.rect_filled(bg, 4.0, Color32::from_rgba_unmultiplied(12, 17, 25, 215));
            painter.rect_stroke(bg, 4.0, Stroke::new(1.0_f32, Color32::from_rgb(38, 52, 70)));
            painter.text(
                pos,
                Align2::LEFT_BOTTOM,
                text,
                FontId::monospace(11.0),
                Color32::from_rgb(190, 212, 236),
            );
        }
    }

    painter.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, Color32::from_rgb(32, 42, 56)));
}

fn draw_tactical_grid(painter: &egui::Painter, clip: Rect, map_rect: Rect) {
    let step = (map_rect.width() / 16.0).max(24.0);
    let col = Color32::from_rgba_unmultiplied(44, 62, 86, 36);
    let mut x = map_rect.left();
    while x <= map_rect.right() {
        if x >= clip.left() && x <= clip.right() {
            painter.line_segment(
                [Pos2::new(x, clip.top()), Pos2::new(x, clip.bottom())],
                Stroke::new(1.0_f32, col),
            );
        }
        x += step;
    }
    let mut y = map_rect.top();
    while y <= map_rect.bottom() {
        if y >= clip.top() && y <= clip.bottom() {
            painter.line_segment(
                [Pos2::new(clip.left(), y), Pos2::new(clip.right(), y)],
                Stroke::new(1.0_f32, col),
            );
        }
        y += step;
    }
}

fn draw_empty_floor_placeholder(painter: &egui::Painter, rect: Rect, state: &ConsoleState) {
    let msg = if state.connected {
        "Capturing building floorplan..."
    } else {
        "Waiting for Ready or Not..."
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        msg,
        FontId::proportional(14.0),
        Color32::from_rgb(138, 158, 184),
    );
}

/// Computes exact screen-space geometry for an open door:
/// - `hinge`..`jamb` spans the full doorway width (`2 * half_len`) flush along the wall (`yaw + 90 deg`)
/// - `hinge`..`leaf_tip` has the exact same physical length (`2 * half_len`) swung by `open_angle_deg`.
fn compute_open_door_leaf(
    center: Pos2,
    yaw_deg: f32,
    half_len: f32,
    open_angle_deg: f32,
) -> (Pos2, Pos2, Pos2) {
    let wall_rad = (yaw_deg + 90.0).to_radians();
    let dir = Vec2::new(wall_rad.cos(), wall_rad.sin()) * half_len;
    let hinge = center - dir;
    let jamb = center + dir;
    let swing = if open_angle_deg.abs() > 2.0 {
        open_angle_deg.clamp(-120.0, 120.0)
    } else {
        80.0
    };
    let leaf_rad = wall_rad + swing.to_radians();
    let leaf_tip = hinge + Vec2::new(leaf_rad.cos(), leaf_rad.sin()) * (half_len * 2.0);
    (hinge, jamb, leaf_tip)
}

fn draw_doors_layer(
    painter: &egui::Painter,
    state: &ConsoleState,
    world_to_screen: &impl Fn(f32, f32) -> Pos2,
    px_per_cm: f32,
) {
    let sel = state.selected_floor as u8;
    for d in &state.doors {
        if d.floor_index != sel {
            continue;
        }
        let center = world_to_screen(d.world_x, d.world_y);
        let half_len = (d.width_cm * 0.5 * px_per_cm).clamp(6.0, 28.0);
        // UE Door forward (+X) points THROUGH the doorway; the door leaf spans perpendicular (+90 deg) along the wall
        let rad = (d.yaw_deg + 90.0).to_radians();
        let dir = Vec2::new(rad.cos(), rad.sin()) * half_len;
        let perp = Vec2::new(-rad.sin(), rad.cos()) * (half_len * 0.85);

        let col = match d.state {
            1 => Color32::from_rgb(66, 214, 128),
            2 => Color32::from_rgb(245, 204, 72),
            3 => Color32::from_rgb(255, 134, 48),
            4 => Color32::from_rgb(242, 74, 74),
            _ => Color32::from_rgb(176, 202, 228),
        };

        match d.state {
            1 => {
                let (hinge, jamb, leaf_tip) =
                    compute_open_door_leaf(center, d.yaw_deg, half_len, d.open_angle_deg);
                painter.line_segment(
                    [hinge, jamb],
                    Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(66, 214, 128, 95)),
                );
                painter.line_segment([hinge, leaf_tip], Stroke::new(2.6_f32, col));
                painter.circle_filled(hinge, 2.4, col);
            }
            4 => {
                let d1 = Vec2::new(5.5, 5.5);
                let d2 = Vec2::new(5.5, -5.5);
                painter.line_segment([center - d1, center + d1], Stroke::new(2.2_f32, col));
                painter.line_segment([center - d2, center + d2], Stroke::new(2.2_f32, col));
            }
            _ => {
                painter.line_segment([center - dir, center + dir], Stroke::new(3.2_f32, col));
                if d.state == 3 {
                    let tip = center + perp.normalized() * 7.0;
                    let base_l = center - dir * 0.35;
                    let base_r = center + dir * 0.35;
                    painter.add(Shape::convex_polygon(
                        vec![tip, base_l, base_r],
                        Color32::from_rgb(255, 134, 48),
                        Stroke::new(1.0_f32, Color32::BLACK),
                    ));
                } else if d.state == 2 {
                    painter.circle_filled(center, 3.0, Color32::from_rgb(245, 204, 72));
                }
            }
        }

        if state.extra_intel_traps && d.has_trap && !d.trap_disarmed {
            let badge = center + Vec2::new(0.0, -11.0);
            painter.circle_filled(badge, 6.5, Color32::from_rgb(220, 48, 36));
            painter.circle_stroke(badge, 6.5, Stroke::new(1.2_f32, Color32::YELLOW));
            painter.text(
                badge,
                Align2::CENTER_CENTER,
                "!",
                FontId::monospace(10.0),
                Color32::YELLOW,
            );
        }
    }
}

fn draw_entities_layer(
    painter: &egui::Painter,
    state: &ConsoleState,
    world_to_screen: &impl Fn(f32, f32) -> Pos2,
) {
    let sel = state.selected_floor as u8;
    for e in &state.entities {
        if e.floor_index != sel {
            continue;
        }
        let show = match e.kind {
            0 => {
                if e.state >= 2 {
                    state.show_fair_entities
                } else {
                    state.extra_intel_suspects
                }
            }
            1 => {
                if e.state >= 2 {
                    state.show_fair_entities
                } else {
                    state.extra_intel_civilians
                }
            }
            _ => {
                if e.state >= 4 {
                    state.show_fair_entities
                } else {
                    state.extra_intel_evidence
                }
            }
        };
        if !show {
            continue;
        }

        let (ex, ey) = state
            .smooth_entities
            .get(&e.id)
            .copied()
            .unwrap_or((e.world_x, e.world_y));
        let pos = world_to_screen(ex, ey);
        match e.kind {
            0 => {
                let fill = match e.state {
                    0 | 1 => Color32::from_rgb(235, 58, 58),
                    2 => Color32::from_rgb(235, 160, 56),
                    3 => Color32::from_rgb(165, 66, 66),
                    _ => Color32::from_rgb(76, 196, 120),
                };
                painter.add(Shape::convex_polygon(
                    vec![
                        pos + Vec2::new(0.0, -7.5),
                        pos + Vec2::new(7.5, 0.0),
                        pos + Vec2::new(0.0, 7.5),
                        pos + Vec2::new(-7.5, 0.0),
                    ],
                    fill,
                    Stroke::new(1.2_f32, Color32::from_rgb(14, 18, 24)),
                ));
                if e.state >= 4 {
                    draw_pin_icon(painter, PinKind::Cleared, pos, 4.8, Color32::BLACK);
                } else {
                    let sym = match e.state {
                        0 | 1 => "S",
                        2 => "R",
                        _ => "X",
                    };
                    painter.text(
                        pos,
                        Align2::CENTER_CENTER,
                        sym,
                        FontId::monospace(9.0),
                        Color32::BLACK,
                    );
                }
            }
            1 => {
                let fill = if e.state >= 4 {
                    Color32::from_rgb(66, 206, 134)
                } else if e.state >= 2 {
                    Color32::from_rgb(80, 178, 255)
                } else {
                    Color32::from_rgb(140, 212, 255)
                };
                painter.circle_filled(pos, 6.2, fill);
                painter.circle_stroke(pos, 6.2, Stroke::new(1.2_f32, Color32::from_rgb(12, 18, 24)));
                if e.state >= 4 {
                    draw_pin_icon(painter, PinKind::Cleared, pos, 4.6, Color32::BLACK);
                } else {
                    let sym = if e.state >= 2 { "C" } else { "c" };
                    painter.text(
                        pos,
                        Align2::CENTER_CENTER,
                        sym,
                        FontId::monospace(9.0),
                        Color32::BLACK,
                    );
                }
            }
            _ => {
                let fill = if e.state >= 4 {
                    Color32::from_rgb(90, 210, 145)
                } else {
                    Color32::from_rgb(245, 210, 78)
                };
                let r = Rect::from_center_size(pos, Vec2::splat(10.0));
                painter.rect_filled(r, 2.0, fill);
                painter.rect_stroke(r, 2.0, Stroke::new(1.0_f32, Color32::BLACK));
                painter.text(
                    pos,
                    Align2::CENTER_CENTER,
                    "E",
                    FontId::monospace(8.5),
                    Color32::BLACK,
                );
            }
        }
    }
}

fn draw_annotations_layer(
    painter: &egui::Painter,
    state: &ConsoleState,
    world_to_screen: &impl Fn(f32, f32) -> Pos2,
    hover_pos: Option<Pos2>,
) {
    let sel = state.selected_floor as u8;
    let snapshot = state.hub.lock().ok().map(|h| h.annotations.clone());
    if let Some(ann) = snapshot {
        for s in &ann.strokes {
            if s.floor_index != sel || s.points.len() < 2 {
                continue;
            }
            let pts: Vec<Pos2> = s
                .points
                .iter()
                .map(|&[wx, wy]| world_to_screen(wx, wy))
                .collect();
            painter.add(Shape::line(pts, Stroke::new(2.6_f32, team_color(s.team_color))));
        }

        for p in &ann.pins {
            if p.floor_index != sel {
                continue;
            }
            let pos = world_to_screen(p.world_x, p.world_y);
            let [r, g, b] = p.kind.rgb();
            let col = Color32::from_rgb(r, g, b);
            let hovered = hover_pos.map(|hp| hp.distance(pos) <= 18.0).unwrap_or(false);

            if hovered {
                painter.circle_stroke(
                    pos,
                    14.0,
                    Stroke::new(1.6_f32, Color32::from_rgb(245, 92, 92)),
                );
            }

            painter.circle_filled(pos, 11.0, Color32::from_rgba_unmultiplied(12, 16, 22, 232));
            painter.circle_stroke(pos, 11.0, Stroke::new(2.0_f32, col));
            draw_pin_icon(painter, p.kind, pos, 6.8, col);

            let lbl_pos = pos + Vec2::new(0.0, 15.0);
            let galley = painter.layout_no_wrap(p.label.clone(), FontId::proportional(10.5), col);
            let bg = Rect::from_center_size(
                lbl_pos + Vec2::new(0.0, galley.size().y * 0.5),
                galley.size() + Vec2::new(8.0, 2.0),
            );
            painter.rect_filled(bg, 3.0, Color32::from_rgba_unmultiplied(10, 14, 20, 210));
            painter.text(lbl_pos, Align2::CENTER_TOP, &p.label, FontId::proportional(10.5), col);

            if hovered {
                painter.text(
                    pos + Vec2::new(0.0, -17.0),
                    Align2::CENTER_BOTTOM,
                    "Right-click to remove",
                    FontId::proportional(10.0),
                    Color32::from_rgb(245, 130, 130),
                );
            }
        }
    }

    if state.in_progress_stroke.len() >= 2 {
        let col = match state.active_tool {
            MapTool::Draw(t) => team_color(t),
            _ => team_color(0),
        };
        let pts: Vec<Pos2> = state
            .in_progress_stroke
            .iter()
            .map(|&[wx, wy]| world_to_screen(wx, wy))
            .collect();
        painter.add(Shape::line(pts, Stroke::new(2.8_f32, col)));
    }
}

fn draw_officers_layer(
    painter: &egui::Painter,
    state: &ConsoleState,
    world_to_screen: &impl Fn(f32, f32) -> Pos2,
) {
    let sel = state.selected_floor as u8;
    for o in &state.officers {
        if !o.active {
            continue;
        }
        let on_floor = o.floor_index == sel;
        let base_col = team_color(o.team_id);
        let col = if on_floor {
            base_col
        } else {
            Color32::from_rgba_unmultiplied(base_col.r(), base_col.g(), base_col.b(), 82)
        };

        if state.show_trails && on_floor && o.trail.len() >= 2 {
            let pts: Vec<Pos2> = o
                .trail
                .iter()
                .filter(|&&(_, _, f)| f == sel)
                .map(|&(wx, wy, _)| world_to_screen(wx, wy))
                .collect();
            for pair in pts.windows(2) {
                painter.line_segment(
                    [pair[0], pair[1]],
                    Stroke::new(
                        2.0_f32,
                        Color32::from_rgba_unmultiplied(base_col.r(), base_col.g(), base_col.b(), 120),
                    ),
                );
            }
        }

        let pos = world_to_screen(o.world_x, o.world_y);
        let yaw_rad = o.yaw_deg.to_radians();
        let fwd = Vec2::new(yaw_rad.cos(), yaw_rad.sin());

        if state.show_fov_cones && on_floor && o.status < 2 {
            let cone_len = (40.0 * state.map_zoom.sqrt()).clamp(30.0, 76.0);
            let half_fov = 0.44f32;
            let l_dir = Vec2::new((yaw_rad - half_fov).cos(), (yaw_rad - half_fov).sin());
            let r_dir = Vec2::new((yaw_rad + half_fov).cos(), (yaw_rad + half_fov).sin());
            painter.add(Shape::convex_polygon(
                vec![pos, pos + l_dir * cone_len, pos + r_dir * cone_len],
                Color32::from_rgba_unmultiplied(base_col.r(), base_col.g(), base_col.b(), 44),
                Stroke::NONE,
            ));
        }

        let radius = if o.is_local { 8.5 } else { 7.2 };
        let fill = match o.status {
            2 | 3 => Color32::from_rgb(200, 48, 48),
            _ => col,
        };
        painter.circle_filled(pos, radius, fill);
        painter.circle_stroke(
            pos,
            radius,
            Stroke::new(
                if o.is_local { 2.0_f32 } else { 1.3_f32 },
                if on_floor {
                    Color32::from_rgb(10, 14, 20)
                } else {
                    Color32::from_rgba_unmultiplied(200, 210, 225, 110)
                },
            ),
        );

        let tip = pos + fwd * (radius + 6.0);
        let side_v = Vec2::new(-fwd.y, fwd.x) * 4.2;
        painter.add(Shape::convex_polygon(
            vec![
                tip,
                pos + fwd * (radius - 1.0) + side_v,
                pos + fwd * (radius - 1.0) - side_v,
            ],
            fill,
            Stroke::NONE,
        ));

        let tag = if on_floor {
            o.callsign.clone()
        } else {
            let fname = state
                .floors
                .get(o.floor_index as usize)
                .map(|f| f.name.as_str())
                .unwrap_or("?");
            format!("{} ({})", o.callsign, fname)
        };

        let label_pos = pos + Vec2::new(0.0, -(radius + 11.0));
        let galley = painter.layout_no_wrap(tag.clone(), FontId::monospace(10.5), col);
        let bg = Rect::from_center_size(label_pos, galley.size() + Vec2::new(6.0, 2.0));
        painter.rect_filled(bg, 2.0, Color32::from_rgba_unmultiplied(8, 12, 18, 200));
        painter.text(label_pos, Align2::CENTER_CENTER, tag, FontId::monospace(10.5), col);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_door_leaf_matches_doorway_width_and_swing_side() {
        let center = Pos2::new(100.0, 100.0);
        let half_len = 15.0;

        let (hinge_p, jamb_p, tip_p) = compute_open_door_leaf(center, 0.0, half_len, 90.0);
        let doorway_len = hinge_p.distance(jamb_p);
        let leaf_len = hinge_p.distance(tip_p);
        assert!((doorway_len - 30.0).abs() < 1e-3);
        assert!(
            (leaf_len - doorway_len).abs() < 1e-3,
            "open door leaf ({leaf_len}) must match doorway width ({doorway_len})"
        );

        let (hinge_n, _, tip_n) = compute_open_door_leaf(center, 0.0, half_len, -90.0);
        assert!((hinge_p.x - hinge_n.x).abs() < 1e-3);
        // Opposite swing angles must swing to opposite sides of the wall
        assert!(
            (tip_p.x - hinge_p.x) * (tip_n.x - hinge_n.x) < 0.0,
            "+90 and -90 must swing to opposite sides of the doorway"
        );
    }
}
