#[cfg(not(any(target_os = "windows", target_os = "linux")))]
compile_error!("This crate only supports Windows and Linux platforms.");

mod app;
mod backend;
mod ui;

use backend::Backend;

fn adjust_window_size(original_size: [f32; 2], _scale_factor: f32) -> [f32; 2] {
    #[cfg(all(target_os = "linux", not(feature = "csd")))]
    {
        if ui::is_gnome_desktop() {
            [
                original_size[0] + (5.0 * _scale_factor),
                original_size[1] + (3.0 * _scale_factor),
            ]
        } else {
            original_size
        }
    }

    #[cfg(feature = "csd")]
    {
        [
            original_size[0] + (4.0 * _scale_factor),
            original_size[1] + (27.0 * _scale_factor),
        ]
    }

    #[cfg(all(not(target_os = "linux"), not(feature = "csd")))]
    {
        original_size
    }
}

fn main() -> Result<(), anyhow::Error> {
    #[cfg(target_os = "linux")]
    let _ = std::fs::write("/proc/self/comm", env!("CARGO_PKG_NAME"));

    let scale_factor = display_info::DisplayInfo::all()
        .ok()
        .and_then(|display| display.into_iter().find(|d| d.is_primary))
        .map(|primary| primary.scale_factor)
        .unwrap_or(1.0);

    let base_size = [221.0 * scale_factor, 117.0 * scale_factor];

    let final_size = adjust_window_size(base_size, scale_factor);

    let viewport = egui::ViewportBuilder::default()
        .with_inner_size(final_size)
        .with_max_inner_size(final_size)
        .with_min_inner_size(final_size)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_decorations(cfg!(not(feature = "csd")))
        .with_app_id(env!("CARGO_PKG_NAME"))
        .with_title("Keep Screen On");

    Backend::new().run(
        viewport,
        Box::new(|cc| {
            cc.set_visuals(egui::Visuals::dark());
            cc.set_theme(egui::Theme::Dark);

            #[cfg(feature = "csd")]
            {
                let mut fonts = egui::FontDefinitions::default();

                fonts.font_data.insert(
                    "material_icons".to_owned(),
                    std::sync::Arc::new(egui::FontData::from_static(material_icons::FONT)),
                );

                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .push("material_icons".to_owned());

                cc.set_fonts(fonts);
            }

            Box::new(ui::AppUI::new())
        }),
    )?;

    Ok(())
}
