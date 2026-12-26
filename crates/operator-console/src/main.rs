#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod annotations;
mod event_log;
mod shared_hub;
mod state;
mod ui_map;
mod ui_panels;
mod web_server;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;
use egui::{Color32, Key, RichText, Stroke, Visuals};

use crate::shared_hub::{AnnotationAction, SharedHub};
use crate::state::{ConsoleState, FollowTarget, MapTool};

const APP_ICON_RGBA_64: &[u8] = include_bytes!("../assets/app_icon_64.rgba");

struct OperatorConsoleApp {
    state: ConsoleState,
    copied_until: Option<Instant>,
}

impl OperatorConsoleApp {
    fn new(cc: &eframe::CreationContext<'_>, demo_mode: bool, hub: Arc<Mutex<SharedHub>>) -> Self {
        let mut visuals = Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(11, 14, 19);
        visuals.window_fill = Color32::from_rgb(14, 18, 25);
        visuals.widgets.noninteractive.bg_stroke =
            Stroke::new(1.0_f32, Color32::from_rgb(30, 38, 51));
        cc.egui_ctx.set_visuals(visuals);
        // Disable click-drag text selection across UI labels (TextEdit inputs remain selectable)
        cc.egui_ctx
            .style_mut(|s| s.interaction.selectable_labels = false);

        Self {
            state: ConsoleState::new(demo_mode, hub),
            copied_until: None,
        }
    }
}

impl eframe::App for OperatorConsoleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.state.poll(ctx);

        // Global hotkeys (disabled while typing in Custom Note or other text inputs)
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.state.active_tool = MapTool::Pan;
            self.state.in_progress_stroke.clear();
        }
        if !ctx.wants_keyboard_input() {
            let undo_pressed = ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Z));
            let follow_pressed = ctx.input(|i| !i.modifiers.any() && i.key_pressed(Key::F));
            let fit_pressed = ctx.input(|i| {
                !i.modifiers.any() && (i.key_pressed(Key::R) || i.key_pressed(Key::Num0))
            });

            if undo_pressed {
                if let Ok(mut hub) = self.state.hub.lock() {
                    hub.apply_annotation_action(AnnotationAction::Undo {
                        floor_index: self.state.selected_floor as u8,
                    });
                }
            }
            if follow_pressed {
                self.state.follow_target = match self.state.follow_target {
                    FollowTarget::None => FollowTarget::SquadOnFloor,
                    _ => FollowTarget::None,
                };
            }
            if fit_pressed {
                self.state.map_zoom = 1.0;
                self.state.map_pan = egui::Vec2::ZERO;
                self.state.follow_target = FollowTarget::None;
            }
        }

        // Clean Minimal Top Header Bar (zero dev tags)
        egui::TopBottomPanel::top("toc_header")
            .exact_height(42.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("TOC OPERATOR CONSOLE")
                            .monospace()
                            .strong()
                            .size(14.0)
                            .color(Color32::from_rgb(232, 240, 250)),
                    );
                    ui.separator();

                    let (badge_txt, badge_col, filled_dot) = if self.state.demo_mode {
                        ("DEMO", Color32::from_rgb(245, 188, 66), true)
                    } else if self.state.connected {
                        ("LIVE", Color32::from_rgb(66, 212, 126), true)
                    } else {
                        ("STANDBY", Color32::from_rgb(220, 90, 90), false)
                    };

                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    if filled_dot {
                        ui.painter()
                            .circle_filled(dot_rect.center(), 4.2, badge_col);
                    } else {
                        ui.painter().circle_stroke(
                            dot_rect.center(),
                            4.0,
                            Stroke::new(1.5_f32, badge_col),
                        );
                    }

                    ui.label(
                        RichText::new(badge_txt)
                            .monospace()
                            .strong()
                            .size(12.0)
                            .color(badge_col),
                    );

                    if self.state.demo_mode || self.state.connected {
                        ui.separator();

                        let mins = (self.state.mission_elapsed_sec as u32) / 60;
                        let secs = (self.state.mission_elapsed_sec as u32) % 60;
                        let active_cnt = self.state.officers.iter().filter(|o| o.active).count();
                        let alive_cnt = self
                            .state
                            .officers
                            .iter()
                            .filter(|o| o.active && o.status < 2)
                            .count();

                        if !self.state.mission_name.is_empty() {
                            ui.label(
                                RichText::new(&self.state.mission_name)
                                    .strong()
                                    .size(13.0)
                                    .color(Color32::from_rgb(222, 232, 244)),
                            );
                            ui.add_space(6.0);
                        }
                        ui.label(
                            RichText::new(format!("{mins:02}:{secs:02}"))
                                .monospace()
                                .size(12.0)
                                .color(Color32::from_rgb(156, 176, 202)),
                        );
                        ui.separator();
                        ui.label(
                            RichText::new(format!("SWAT {alive_cnt}/{active_cnt}"))
                                .monospace()
                                .strong()
                                .size(12.0)
                                .color(Color32::from_rgb(184, 204, 228)),
                        );
                    }

                    // Right side: Share Web + Optional 4-Digit Operator PIN
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Ok(mut hub) = self.state.hub.lock() {
                            let pin_txt = if hub.pin_enabled {
                                format!("PIN: {}", hub.operator_pin)
                            } else {
                                "PIN: OFF".into()
                            };
                            if ui
                                .button(
                                    RichText::new(pin_txt)
                                        .monospace()
                                        .size(11.5)
                                        .color(if hub.pin_enabled {
                                            Color32::from_rgb(245, 196, 66)
                                        } else {
                                            Color32::from_rgb(155, 174, 196)
                                        }),
                                )
                                .on_hover_text(
                                    "Require a 4-digit PIN for browser friends to place pins, draw, or adjust settings",
                                )
                                .clicked()
                            {
                                hub.pin_enabled = !hub.pin_enabled;
                            }

                            let url = format!("http://{}:{}", hub.lan_ip, hub.bound_port);
                            let just_copied = self
                                .copied_until
                                .map(|t| Instant::now() < t)
                                .unwrap_or(false);
                            let share_lbl = if just_copied {
                                "Copied Link!"
                            } else {
                                "Share Web"
                            };
                            if ui
                                .button(
                                    RichText::new(share_lbl)
                                        .monospace()
                                        .strong()
                                        .size(11.5)
                                        .color(if just_copied {
                                            Color32::from_rgb(66, 212, 126)
                                        } else {
                                            Color32::from_rgb(96, 192, 255)
                                        }),
                                )
                                .on_hover_text(format!("Copy browser URL: {url}"))
                                .clicked()
                            {
                                ui.output_mut(|o| o.copied_text = url);
                                self.copied_until =
                                    Some(Instant::now() + std::time::Duration::from_secs(2));
                            }
                        }
                    });
                });
            });

        // Left Side Panel: Squad Roster + Mission Objectives
        egui::SidePanel::left("toc_left_panel")
            .resizable(true)
            .default_width(265.0)
            .min_width(220.0)
            .max_width(360.0)
            .show(ctx, |ui| {
                ui_panels::draw_left_panel(ui, &mut self.state);
            });

        // Right Side Panel: Streamlined Map Controls + Layers + Mission Feed
        egui::SidePanel::right("toc_right_panel")
            .resizable(true)
            .default_width(275.0)
            .min_width(230.0)
            .max_width(380.0)
            .show(ctx, |ui| {
                ui_panels::draw_right_panel(ui, &mut self.state);
            });

        // Central Panel: Full-Canvas Multi-Floor Tactical Map
        egui::CentralPanel::default().show(ctx, |ui| {
            ui_map::draw_map_canvas(ui, &mut self.state);
        });

        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
}

fn load_app_icon() -> egui::IconData {
    egui::IconData {
        rgba: APP_ICON_RGBA_64.to_vec(),
        width: 64,
        height: 64,
    }
}

fn main() -> eframe::Result<()> {
    let demo_mode = std::env::args().any(|a| a == "--demo" || a == "-d");
    let hub = SharedHub::new(demo_mode);
    web_server::spawn_web_server(Arc::clone(&hub), 8765);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("TOC Operator Console")
            .with_icon(load_app_icon())
            .with_inner_size([1600.0, 920.0])
            .with_min_inner_size([1024.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "TOC Operator Console",
        options,
        Box::new(move |cc| Ok(Box::new(OperatorConsoleApp::new(cc, demo_mode, hub)))),
    )
}

#[cfg(test)]
mod tests {
    use egui::{epaint::text::Fonts, FontDefinitions, FontId};

    #[test]
    fn all_desktop_ui_icons_render_real_glyphs_in_egui_default_fonts() {
        let fonts = Fonts::new(1.0, 1024, FontDefinitions::default());
        let sources = [
            ("main.rs", include_str!("main.rs")),
            ("ui_map.rs", include_str!("ui_map.rs")),
            ("ui_panels.rs", include_str!("ui_panels.rs")),
            ("annotations.rs", include_str!("annotations.rs")),
        ];

        let mut missing = Vec::new();
        for (file, src) in sources {
            let body = src.split("#[cfg(test)]").next().unwrap_or(src);
            for line in body.lines() {
                let code = line.split("//").next().unwrap_or("");
                for ch in code.chars() {
                    if ch.is_ascii() || ch == '\u{00D7}' {
                        continue;
                    }
                    let has_prop = fonts.has_glyph(&FontId::proportional(12.0), ch);
                    let has_mono = fonts.has_glyph(&FontId::monospace(12.0), ch);
                    let entry = format!(
                        "{file}: '{}' (U+{:04X}) prop={} mono={}",
                        ch, ch as u32, has_prop, has_mono
                    );
                    if !missing.contains(&entry) {
                        missing.push(entry);
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "Desktop UI uses icons missing from egui default fonts (renders as boxes):\n{}",
            missing.join("\n")
        );
    }
}
