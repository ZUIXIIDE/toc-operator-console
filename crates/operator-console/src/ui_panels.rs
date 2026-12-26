use egui::{Color32, RichText, Rounding, ScrollArea, Stroke, Ui, Vec2};
use operator_ipc::shm::{VISUAL_MODE_LIT_FINAL, VISUAL_MODE_UNLIT_BASECOLOR};

use crate::annotations::PinKind;
use crate::event_log::EventSeverity;
use crate::state::{ConsoleState, FollowTarget};
use crate::ui_map::{draw_pin_icon, team_color};

pub fn draw_left_panel(ui: &mut Ui, state: &mut ConsoleState) {
    // Section 1: Squad Roster Cards
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("SQUAD")
                .monospace()
                .strong()
                .size(12.0)
                .color(Color32::from_rgb(196, 214, 236)),
        );
        let active_cnt = state.officers.iter().filter(|o| o.active).count();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{active_cnt} ACTIVE"))
                    .monospace()
                    .size(10.5)
                    .color(Color32::from_rgb(115, 140, 168)),
            );
        });
    });
    ui.separator();

    let mut focus_slot: Option<usize> = None;

    ScrollArea::vertical()
        .id_salt("roster_scroll")
        .max_height((ui.available_height() * 0.56).max(200.0))
        .show(ui, |ui| {
            let mut any = false;
            for o in &state.officers {
                if !o.active {
                    continue;
                }
                any = true;
                let tcol = team_color(o.team_id);
                let is_followed = state.follow_target == FollowTarget::Officer(o.slot)
                    || (state.follow_target == FollowTarget::SquadOnFloor
                        && o.floor_index as usize == state.selected_floor);

                let frame = egui::Frame::none()
                    .fill(if is_followed {
                        Color32::from_rgb(24, 38, 56)
                    } else {
                        Color32::from_rgb(16, 21, 29)
                    })
                    .stroke(Stroke::new(
                        if is_followed { 1.5_f32 } else { 1.0_f32 },
                        if is_followed {
                            tcol
                        } else {
                            Color32::from_rgb(30, 39, 52)
                        },
                    ))
                    .rounding(Rounding::same(5.0))
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0));

                let resp = frame
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) =
                                ui.allocate_exact_size(Vec2::new(4.0, 16.0), egui::Sense::hover());
                            ui.painter().rect_filled(r, 2.0, tcol);

                            ui.label(
                                RichText::new(&o.callsign)
                                    .strong()
                                    .size(12.5)
                                    .color(Color32::from_rgb(234, 241, 250)),
                            );

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (st_txt, st_col) = match o.status {
                                    1 => ("INJURED", Color32::from_rgb(245, 180, 60)),
                                    2 => ("DOWN", Color32::from_rgb(242, 74, 74)),
                                    3 => ("KIA", Color32::from_rgb(200, 46, 46)),
                                    _ => ("OK", Color32::from_rgb(66, 212, 126)),
                                };
                                ui.label(
                                    RichText::new(st_txt)
                                        .monospace()
                                        .strong()
                                        .size(10.5)
                                        .color(st_col),
                                );

                                let fl_name = state
                                    .floors
                                    .get(o.floor_index as usize)
                                    .map(|f| f.name.as_str())
                                    .unwrap_or("1F");
                                ui.label(
                                    RichText::new(fl_name)
                                        .monospace()
                                        .size(10.5)
                                        .color(Color32::from_rgb(138, 172, 210)),
                                );
                            });
                        });

                        let hp_frac = (o.hp_percent / 100.0).clamp(0.0, 1.0);
                        let (bar_rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 4.5),
                            egui::Sense::hover(),
                        );
                        ui.painter()
                            .rect_filled(bar_rect, 2.0, Color32::from_rgb(26, 33, 44));
                        let fill_rect = egui::Rect::from_min_size(
                            bar_rect.min,
                            Vec2::new(bar_rect.width() * hp_frac, bar_rect.height()),
                        );
                        let hp_col = if hp_frac > 0.65 {
                            Color32::from_rgb(64, 206, 124)
                        } else if hp_frac > 0.3 {
                            Color32::from_rgb(245, 180, 60)
                        } else {
                            Color32::from_rgb(236, 72, 72)
                        };
                        ui.painter().rect_filled(fill_rect, 2.0, hp_col);

                        ui.horizontal(|ui| {
                            let weapon = if o.weapon_name.is_empty() {
                                if o.is_ai { "AI SWAT" } else { "SWAT" }
                            } else {
                                o.weapon_name.as_str()
                            };
                            ui.label(
                                RichText::new(weapon)
                                    .size(10.5)
                                    .color(Color32::from_rgb(142, 160, 182)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if o.has_nvg_on {
                                    ui.label(
                                        RichText::new("NVG")
                                            .monospace()
                                            .strong()
                                            .size(9.5)
                                            .color(Color32::from_rgb(80, 238, 128)),
                                    );
                                }
                                if o.wedges_count > 0 {
                                    ui.label(
                                        RichText::new(format!("Wedges: {}", o.wedges_count))
                                            .size(9.5)
                                            .color(Color32::from_rgb(246, 152, 66)),
                                    );
                                }
                            });
                        });
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_text("Click to center & follow officer");

                if resp.clicked() {
                    focus_slot = Some(o.slot);
                }
                ui.add_space(4.0);
            }

            if !any {
                ui.label(
                    RichText::new("Waiting for squad...")
                        .size(11.5)
                        .color(Color32::from_rgb(120, 136, 156)),
                );
            }
        });

    if let Some(slot) = focus_slot {
        state.focus_officer(slot);
    }

    ui.add_space(8.0);

    // Section 2: Mission Objectives
    ui.label(
        RichText::new("OBJECTIVES")
            .monospace()
            .strong()
            .size(12.0)
            .color(Color32::from_rgb(196, 214, 236)),
    );
    ui.separator();

    ScrollArea::vertical()
        .id_salt("objectives_scroll")
        .max_height((ui.available_height() * 0.56).max(95.0))
        .show(ui, |ui| {
            if state.objectives.is_empty() {
                ui.label(
                    RichText::new("No active objectives.")
                        .size(11.5)
                        .color(Color32::from_rgb(118, 134, 152)),
                );
                return;
            }
            for obj in &state.objectives {
                let col = match obj.status {
                    1 => Color32::from_rgb(66, 212, 126),
                    2 => Color32::from_rgb(240, 74, 74),
                    _ => Color32::from_rgb(212, 224, 238),
                };
                ui.horizontal_wrapped(|ui| {
                    let (box_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
                    let p = ui.painter();
                    match obj.status {
                        1 => {
                            p.rect_filled(box_rect, 2.5, col);
                            let c = box_rect.center();
                            p.line_segment(
                                [c + Vec2::new(-3.8, 0.2), c + Vec2::new(-1.0, 3.0)],
                                Stroke::new(1.8_f32, Color32::from_rgb(10, 14, 20)),
                            );
                            p.line_segment(
                                [c + Vec2::new(-1.0, 3.0), c + Vec2::new(4.0, -3.0)],
                                Stroke::new(1.8_f32, Color32::from_rgb(10, 14, 20)),
                            );
                        }
                        2 => {
                            p.rect_filled(box_rect, 2.5, col);
                            let c = box_rect.center();
                            p.line_segment(
                                [c + Vec2::new(-3.2, -3.2), c + Vec2::new(3.2, 3.2)],
                                Stroke::new(1.8_f32, Color32::from_rgb(10, 14, 20)),
                            );
                            p.line_segment(
                                [c + Vec2::new(-3.2, 3.2), c + Vec2::new(3.2, -3.2)],
                                Stroke::new(1.8_f32, Color32::from_rgb(10, 14, 20)),
                            );
                        }
                        _ => {
                            p.rect_stroke(
                                box_rect.shrink(1.0),
                                2.5,
                                Stroke::new(1.3_f32, Color32::from_rgb(142, 164, 190)),
                            );
                        }
                    }

                    let suffix = if obj.total > 1 {
                        format!(" ({}/{})", obj.progress, obj.total)
                    } else {
                        String::new()
                    };
                    let soft = if obj.is_soft { " (Soft)" } else { "" };
                    ui.label(
                        RichText::new(format!("{}{suffix}{soft}", obj.name))
                            .size(11.5)
                            .color(if obj.is_soft && obj.status == 0 {
                                Color32::from_rgb(156, 180, 210)
                            } else {
                                col
                            }),
                    );
                });
                ui.add_space(3.0);
            }
        });

    // Section 3: Dynamic Map Legend (shows ONLY items currently visible on the selected floor)
    draw_dynamic_legend(ui, state);
}

#[derive(Clone, Copy)]
enum LegendGlyph {
    DoorClosed,
    DoorOpen,
    DoorLocked,
    DoorWedged,
    DoorBreached,
    DoorTrapped,
    Diamond(&'static str),
    Circle(&'static str),
    CircleCheck,
    Square(&'static str),
}

fn draw_dynamic_legend(ui: &mut Ui, state: &ConsoleState) {
    let sel = state.selected_floor as u8;
    let mut items: Vec<(LegendGlyph, Color32, &'static str)> = Vec::new();

    if state.show_doors {
        let mut has_door = [false; 5];
        let mut has_trap = false;
        for d in &state.doors {
            if d.floor_index != sel {
                continue;
            }
            if (d.state as usize) < has_door.len() {
                has_door[d.state as usize] = true;
            }
            if state.extra_intel_traps && d.has_trap && !d.trap_disarmed {
                has_trap = true;
            }
        }
        if has_door[0] {
            items.push((LegendGlyph::DoorClosed, Color32::from_rgb(176, 202, 228), "Closed Door"));
        }
        if has_door[1] {
            items.push((LegendGlyph::DoorOpen, Color32::from_rgb(66, 214, 128), "Open Door"));
        }
        if has_door[2] {
            items.push((LegendGlyph::DoorLocked, Color32::from_rgb(245, 204, 72), "Locked Door"));
        }
        if has_door[3] {
            items.push((LegendGlyph::DoorWedged, Color32::from_rgb(255, 134, 48), "Wedged Door"));
        }
        if has_door[4] {
            items.push((LegendGlyph::DoorBreached, Color32::from_rgb(242, 74, 74), "Breached Door"));
        }
        if has_trap {
            items.push((LegendGlyph::DoorTrapped, Color32::from_rgb(220, 48, 36), "Door Trap"));
        }
    }

    let mut has_sus_active = false;
    let mut has_sus_restr = false;
    let mut has_sus_down = false;
    let mut has_secured = false;
    let mut has_civ = false;
    let mut has_evidence = false;

    for e in &state.entities {
        if e.floor_index != sel {
            continue;
        }
        let visible = match e.kind {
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
        if !visible {
            continue;
        }
        match e.kind {
            0 => match e.state {
                0 | 1 => has_sus_active = true,
                2 => has_sus_restr = true,
                3 => has_sus_down = true,
                _ => has_secured = true,
            },
            1 => {
                if e.state >= 4 {
                    has_secured = true;
                } else {
                    has_civ = true;
                }
            }
            _ => has_evidence = true,
        }
    }

    if has_sus_active {
        items.push((LegendGlyph::Diamond("S"), Color32::from_rgb(235, 58, 58), "Active Suspect"));
    }
    if has_sus_restr {
        items.push((LegendGlyph::Diamond("R"), Color32::from_rgb(235, 160, 56), "Restrained"));
    }
    if has_sus_down {
        items.push((LegendGlyph::Diamond("X"), Color32::from_rgb(165, 66, 66), "Down Suspect"));
    }
    if has_civ {
        items.push((LegendGlyph::Circle("C"), Color32::from_rgb(80, 178, 255), "Civilian"));
    }
    if has_secured {
        items.push((LegendGlyph::CircleCheck, Color32::from_rgb(66, 206, 134), "Secured"));
    }
    if has_evidence {
        items.push((LegendGlyph::Square("E"), Color32::from_rgb(245, 210, 78), "Evidence"));
    }

    if items.is_empty() {
        return;
    }

    ui.add_space(8.0);
    ui.label(
        RichText::new("LEGEND")
            .monospace()
            .strong()
            .size(12.0)
            .color(Color32::from_rgb(196, 214, 236)),
    );
    ui.separator();

    egui::Grid::new("dynamic_legend_grid")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (idx, (glyph, col, label)) in items.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(14.0, 12.0), egui::Sense::hover());
                    let p = ui.painter();
                    let c = rect.center();
                    match glyph {
                        LegendGlyph::DoorClosed => {
                            p.line_segment(
                                [c + Vec2::new(-5.5, 0.0), c + Vec2::new(5.5, 0.0)],
                                Stroke::new(2.8_f32, *col),
                            );
                        }
                        LegendGlyph::DoorOpen => {
                            p.line_segment(
                                [c + Vec2::new(-5.0, 3.0), c + Vec2::new(4.5, -3.5)],
                                Stroke::new(2.4_f32, *col),
                            );
                            p.circle_filled(c + Vec2::new(-5.0, 3.0), 2.0, *col);
                        }
                        LegendGlyph::DoorLocked => {
                            p.line_segment(
                                [c + Vec2::new(-5.5, 0.0), c + Vec2::new(5.5, 0.0)],
                                Stroke::new(2.6_f32, *col),
                            );
                            p.circle_filled(c, 2.8, *col);
                        }
                        LegendGlyph::DoorWedged => {
                            p.line_segment(
                                [c + Vec2::new(-5.5, 2.0), c + Vec2::new(5.5, 2.0)],
                                Stroke::new(2.4_f32, *col),
                            );
                            p.add(egui::Shape::convex_polygon(
                                vec![
                                    c + Vec2::new(0.0, -4.5),
                                    c + Vec2::new(-3.5, 2.0),
                                    c + Vec2::new(3.5, 2.0),
                                ],
                                *col,
                                Stroke::NONE,
                            ));
                        }
                        LegendGlyph::DoorBreached => {
                            p.line_segment(
                                [c + Vec2::new(-4.0, -4.0), c + Vec2::new(4.0, 4.0)],
                                Stroke::new(2.0_f32, *col),
                            );
                            p.line_segment(
                                [c + Vec2::new(-4.0, 4.0), c + Vec2::new(4.0, -4.0)],
                                Stroke::new(2.0_f32, *col),
                            );
                        }
                        LegendGlyph::DoorTrapped => {
                            p.circle_filled(c, 5.5, *col);
                            p.circle_stroke(c, 5.5, Stroke::new(1.1_f32, Color32::YELLOW));
                            p.text(
                                c,
                                egui::Align2::CENTER_CENTER,
                                "!",
                                egui::FontId::monospace(8.5),
                                Color32::YELLOW,
                            );
                        }
                        LegendGlyph::Diamond(sym) => {
                            p.add(egui::Shape::convex_polygon(
                                vec![
                                    c + Vec2::new(0.0, -6.0),
                                    c + Vec2::new(6.0, 0.0),
                                    c + Vec2::new(0.0, 6.0),
                                    c + Vec2::new(-6.0, 0.0),
                                ],
                                *col,
                                Stroke::new(1.0_f32, Color32::from_rgb(14, 18, 24)),
                            ));
                            p.text(
                                c,
                                egui::Align2::CENTER_CENTER,
                                *sym,
                                egui::FontId::monospace(8.0),
                                Color32::BLACK,
                            );
                        }
                        LegendGlyph::Circle(sym) => {
                            p.circle_filled(c, 5.5, *col);
                            p.circle_stroke(c, 5.5, Stroke::new(1.0_f32, Color32::from_rgb(12, 18, 24)));
                            p.text(
                                c,
                                egui::Align2::CENTER_CENTER,
                                *sym,
                                egui::FontId::monospace(8.0),
                                Color32::BLACK,
                            );
                        }
                        LegendGlyph::CircleCheck => {
                            p.circle_filled(c, 5.5, *col);
                            p.circle_stroke(c, 5.5, Stroke::new(1.0_f32, Color32::from_rgb(12, 18, 24)));
                            draw_pin_icon(p, PinKind::Cleared, c, 4.2, Color32::BLACK);
                        }
                        LegendGlyph::Square(sym) => {
                            let r = egui::Rect::from_center_size(c, Vec2::splat(10.0));
                            p.rect_filled(r, 1.8, *col);
                            p.rect_stroke(r, 1.8, Stroke::new(1.0_f32, Color32::BLACK));
                            p.text(
                                c,
                                egui::Align2::CENTER_CENTER,
                                *sym,
                                egui::FontId::monospace(8.0),
                                Color32::BLACK,
                            );
                        }
                    }
                    ui.label(
                        RichText::new(*label)
                            .size(10.5)
                            .color(Color32::from_rgb(188, 204, 224)),
                    );
                });
                if idx % 2 == 1 {
                    ui.end_row();
                }
            }
        });
}

pub fn draw_right_panel(ui: &mut Ui, state: &mut ConsoleState) {
    // Section 1: Quick Map Quality & Refresh (Everyday Controls)
    ui.label(
        RichText::new("MAP")
            .monospace()
            .strong()
            .size(12.0)
            .color(Color32::from_rgb(196, 214, 236)),
    );
    ui.separator();

    ui.horizontal(|ui| {
        if ui
            .selectable_label(!state.hd_stitch, "2K")
            .on_hover_text("2048x2048 floor capture (cached in RAM)")
            .clicked()
            && state.hd_stitch
        {
            state.select_desktop_variant(state.visual_mode, false);
        }
        if ui
            .selectable_label(state.hd_stitch, "4K")
            .on_hover_text("4096x4096 high-detail capture (cached in RAM)")
            .clicked()
            && !state.hd_stitch
        {
            state.select_desktop_variant(state.visual_mode, true);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button("Refresh")
                .on_hover_text("Clear map cache & re-capture current floors")
                .clicked()
            {
                state.trigger_recapture();
            }
        });
    });

    ui.add_space(4.0);

    // Collapsible Map Settings Drawer (closed by default to keep UI clean)
    egui::CollapsingHeader::new(
        RichText::new("Map Settings")
            .strong()
            .size(11.5)
            .color(Color32::from_rgb(172, 194, 220)),
    )
    .default_open(false)
    .show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui
                .selectable_label(state.visual_mode == VISUAL_MODE_LIT_FINAL, "Realistic")
                .clicked()
                && state.visual_mode != VISUAL_MODE_LIT_FINAL
            {
                state.select_desktop_variant(VISUAL_MODE_LIT_FINAL, state.hd_stitch);
            }
            if ui
                .selectable_label(
                    state.visual_mode == VISUAL_MODE_UNLIT_BASECOLOR,
                    "Blueprint",
                )
                .clicked()
                && state.visual_mode != VISUAL_MODE_UNLIT_BASECOLOR
            {
                state.select_desktop_variant(VISUAL_MODE_UNLIT_BASECOLOR, state.hd_stitch);
            }
        });

        ui.checkbox(&mut state.blueprint_tint, "Blueprint Tint");

        let exp_resp = ui
            .add(
                egui::Slider::new(&mut state.exposure_ev, -5.0..=5.0)
                    .text("Exposure")
                    .fixed_decimals(1),
            )
            .on_hover_text("Adjust map camera exposure (re-captures on release)");
        if exp_resp.drag_stopped() || exp_resp.lost_focus() {
            state.apply_global_capture_settings();
        }

        ui.add(
            egui::Slider::new(&mut state.shadow_lift, 0.0..=1.0)
                .text("Shadow Lift")
                .fixed_decimals(2),
        );
        ui.add(
            egui::Slider::new(&mut state.brightness, 0.4..=1.6)
                .text("Brightness")
                .fixed_decimals(2),
        );
        ui.add(
            egui::Slider::new(&mut state.contrast, 0.6..=1.8)
                .text("Contrast")
                .fixed_decimals(2),
        );

        let slice_resp = ui.add(
            egui::Slider::new(&mut state.slice_height_cm, 140..=420).text("Ceiling Cut"),
        );
        if slice_resp.drag_stopped() || slice_resp.lost_focus() {
            state.apply_global_capture_settings();
        }

        if ui
            .button("Rescan Building")
            .on_hover_text("Re-detect all floors, doors, and squad")
            .clicked()
        {
            state.trigger_rescan();
        }
    });

    ui.add_space(6.0);

    // Section 2: Tactical Intel Layers
    ui.label(
        RichText::new("LAYERS")
            .monospace()
            .strong()
            .size(12.0)
            .color(Color32::from_rgb(196, 214, 236)),
    );
    ui.separator();

    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut state.show_doors, "Doors");
        ui.checkbox(&mut state.show_fair_entities, "Reported");
        ui.checkbox(&mut state.show_trails, "Trails");
        ui.checkbox(&mut state.show_fov_cones, "Vision");
    });

    egui::CollapsingHeader::new(
        RichText::new("Extra Intel")
            .size(11.0)
            .color(Color32::from_rgb(240, 178, 72)),
    )
    .default_open(false)
    .show(ui, |ui| {
        ui.checkbox(&mut state.extra_intel_traps, "Door Traps");
        ui.checkbox(&mut state.extra_intel_suspects, "Active Suspects");
        ui.checkbox(&mut state.extra_intel_civilians, "Active Civilians");
        ui.checkbox(&mut state.extra_intel_evidence, "Evidence");
    });

    ui.add_space(6.0);

    // Section 3: Tactical Mission Feed (mission events only)
    ui.label(
        RichText::new("MISSION FEED")
            .monospace()
            .strong()
            .size(12.0)
            .color(Color32::from_rgb(196, 214, 236)),
    );
    ui.separator();

    ScrollArea::vertical()
        .id_salt("event_log_scroll")
        .show(ui, |ui| {
            if state.event_log.events.is_empty() {
                ui.label(
                    RichText::new("Standing by...")
                        .size(11.0)
                        .color(Color32::from_rgb(115, 132, 152)),
                );
                return;
            }
            for ev in &state.event_log.events {
                let mins = (ev.timestamp_sec as u32) / 60;
                let secs = (ev.timestamp_sec as u32) % 60;
                let col = match ev.severity {
                    EventSeverity::Info => Color32::from_rgb(166, 188, 214),
                    EventSeverity::Success => Color32::from_rgb(76, 214, 134),
                    EventSeverity::Warning => Color32::from_rgb(245, 188, 66),
                    EventSeverity::Critical => Color32::from_rgb(242, 78, 78),
                };
                ui.label(
                    RichText::new(format!("[{mins:02}:{secs:02}] {}", ev.text))
                        .size(11.0)
                        .color(col),
                );
            }
        });
}
