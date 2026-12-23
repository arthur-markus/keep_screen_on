use std::time::{Duration, Instant};

use egui::Widget;

use winit::window::Window;

use crate::app;

use screen_control_library::KeepScreenOn;

pub struct AppUI {
    current_mode: CurrentMode,
    current_state: CurrentState,
    duration: DurationUnit,
    backend: KeepScreenOn,
    wrap_up_time: Instant,
    status_text: String,
    did_error_occur: bool,
}

#[derive(Default, PartialEq)]
enum CurrentState {
    Enabled,
    #[default]
    Disabled,
}

#[derive(Default, PartialEq)]
enum CurrentMode {
    #[default]
    Infinite,
    Timed,
}

enum DurationUnit {
    Minutes(u32),
    Hours(u32),
}

#[cfg(not(feature = "csd"))]
pub fn is_gnome_desktop() -> bool {
    #[cfg(target_os = "linux")]
    for env_var in &[
        "XDG_MENU_PREFIX",
        "XDG_CURRENT_DESKTOP",
        "DESKTOP_SESSION",
        "GDMSESSION",
    ] {
        if let Ok(value) = std::env::var(env_var) && value.to_lowercase().contains("gnome") {
                return true;
        }
    }

    false
}

impl AppUI {
    pub fn new() -> Self {
        Self {
            current_mode: CurrentMode::default(),
            current_state: CurrentState::default(),
            duration: DurationUnit::Minutes(1),
            backend: KeepScreenOn::default(),
            wrap_up_time: Instant::now(),
            status_text: "Ready".into(),
            did_error_occur: false,
        }
    }

    fn clean_up(&mut self) {
        if self.current_state == CurrentState::Enabled {
            match self.backend.disable() {
                Ok(_) => {
                    self.current_state = CurrentState::Disabled;
                    self.status_text = "Successfully Deactivated".into();
                    self.did_error_occur = false;
                }
                Err(_) => {
                    self.status_text = "Failed to toggle state".into();
                    self.did_error_occur = true;
                }
            }
        }
    }

    #[cfg(feature = "csd")]
    fn window_decorations(&mut self, ui: &mut egui::Ui, window: &Window) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .inner_margin(2)
                    .fill(egui::Color32::from_rgb(0, 0, 0)),
            )
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.horizontal(|ui| {
                        let titlebar_interaction = ui.interact(
                            ui.max_rect(),
                            ui.scope_id().with("drag_area"),
                            egui::Sense::click_and_drag(),
                        );

                        if titlebar_interaction.drag_started_by(egui::PointerButton::Primary) {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }

                        let title_interaction = ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new("Keep Screen On")
                                        .heading()
                                        .color(egui::Color32::from_rgb(210, 210, 210)),
                                )
                                .selectable(false),
                            )
                            .interact(egui::Sense::click_and_drag());

                        if title_interaction.drag_started_by(egui::PointerButton::Primary) {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }

                        if title_interaction.secondary_clicked()
                            && let Some(pos) = ui.ctx().pointer_interact_pos()
                        {
                            let scale_factor = window.scale_factor();

                            let pos = winit::dpi::LogicalPosition::new(pos.x, pos.y)
                                .to_physical::<f64>(scale_factor);

                            window.show_window_menu(pos);
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::RIGHT), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.spacing_mut().button_padding = egui::Vec2::new(3.0, 2.0);

                            if ui
                                .add(egui::Button::new(material_icons::icon_to_char(material_icons::Icon::Close).to_string())
                                .fill(egui::Color32::TRANSPARENT)).clicked() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                            }

                            if ui
                                .add(egui::Button::new(material_icons::icon_to_char(material_icons::Icon::Minimize).to_string())
                                .fill(egui::Color32::TRANSPARENT))
                                .clicked() {
                                ui.ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                        });
                    });

                    ui.horizontal_centered(|ui| {
                        self.client_area(
                            ui,
                            egui::Frame::default()
                                .inner_margin(4)
                                .fill(egui::Color32::from_rgb(20, 20, 20)),
                        );
                    });
                });
            });
    }

    fn client_area(&mut self, ui: &mut egui::Ui, frame: egui::Frame) {
        let ctx = ui.ctx();

        #[cfg(not(feature = "csd"))]
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }

        if self.current_state == CurrentState::Enabled && self.current_mode == CurrentMode::Timed {
            if Instant::now() >= self.wrap_up_time {
                match self.backend.disable() {
                    Ok(_) => {
                        self.current_state = CurrentState::Disabled;
                        self.status_text = "Successfully Deactivated".into();
                        self.did_error_occur = false;
                    }
                    Err(_) => {
                        self.status_text = "Failed to toggle state".into();
                        self.did_error_occur = true;
                    }
                }
            } else {
                ctx.request_repaint_after(self.wrap_up_time.duration_since(Instant::now()));
            }
        }

        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.add_enabled_ui(self.current_state == CurrentState::Disabled, |ui| {
                    ui.radio_value(
                        &mut self.current_mode,
                        CurrentMode::Infinite,
                        "Infinite Mode",
                    );

                    ui.radio_value(
                        &mut self.current_mode,
                        CurrentMode::Timed,
                        "Time-Limited Mode",
                    );

                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(self.current_mode == CurrentMode::Timed, |ui| {
                            ui.add(egui::Label::new("Duration: ").selectable(false));

                            match &mut self.duration {
                                DurationUnit::Minutes(value) => {
                                    egui::DragValue::new(value).range(1..=60).ui(ui);
                                },
                                DurationUnit::Hours(value) => {
                                    egui::DragValue::new(value).range(1..=12).ui(ui);
                                },
                            }

                            let value = match self.duration {
                                DurationUnit::Minutes(value) => value,
                                DurationUnit::Hours(value) => value.min(12)
                            };

                            egui::ComboBox::from_label("")
                                .selected_text(match self.duration {
                                    DurationUnit::Minutes(_) => "Minutes",
                                    DurationUnit::Hours(_) => "Hours",
                                })
                                .show_ui(ui, |ui| {
                                    if ui.selectable_label(matches!(self.duration, DurationUnit::Minutes(_)), "Minutes").clicked() {
                                        self.duration = DurationUnit::Minutes(value);
                                    }

                                    if ui.selectable_label(matches!(self.duration, DurationUnit::Hours(_)), "Hours").clicked() {
                                        self.duration = DurationUnit::Hours(value);
                                    }
                                });
                        });
                    });
                });

                ui.vertical_centered(|ui| {
                    if ui
                        .button(match self.current_state {
                            CurrentState::Enabled => "Deactivate",
                            CurrentState::Disabled => "Activate",
                        })
                        .clicked()
                    {
                        match self.current_state {
                            CurrentState::Enabled => match self.backend.disable() {
                                Ok(_) => {
                                    self.current_state = CurrentState::Disabled;
                                    self.status_text = "Successfully Deactivated".into();
                                    self.did_error_occur = false;
                                }
                                Err(_) => {
                                    self.status_text = "Failed to toggle state".into();
                                    self.did_error_occur = true;
                                }
                            },
                            CurrentState::Disabled => match self.backend.enable() {
                                Ok(_) => {
                                    self.wrap_up_time = Instant::now() + match self.duration {
                                        DurationUnit::Minutes(value) => Duration::from_mins(value.into()),
                                        DurationUnit::Hours(value) => Duration::from_hours(value.into())
                                    };

                                    self.current_state = CurrentState::Enabled;
                                    self.status_text = "Successfully Activated".into();
                                    self.did_error_occur = false;
                                }
                                Err(_) => {
                                    self.status_text = "Failed to toggle state".into();
                                    self.did_error_occur = true;
                                }
                            },
                        }
                    }
                });

                ui.add(
                    egui::Label::new(egui::RichText::new(self.status_text.clone()).color(
                        match self.did_error_occur {
                            true => egui::Color32::RED,
                            false => egui::Color32::GREEN,
                        },
                    ))
                    .selectable(false),
                );
            });
        });
    }
}

impl app::App for AppUI {
    fn ui(&mut self, ui: &mut egui::Ui, _window: &Window) {
        #[cfg(feature = "csd")]
        {
            self.window_decorations(ui, _window);
        }

        #[cfg(not(feature = "csd"))]
        {
            let offset = 2 * (is_gnome_desktop() as i8);

            self.client_area(ui, egui::Frame::default().inner_margin(4 + offset));
        }
    }

    fn on_exit(&mut self) {
        self.clean_up();
    }
}
