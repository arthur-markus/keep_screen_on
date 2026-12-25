#[cfg(not(any(target_os = "windows", target_os = "linux")))]
compile_error!("This crate only supports Windows and Linux platforms.");

mod app;
mod backend;
mod ui;

use backend::Backend;

fn main() -> Result<(), anyhow::Error> {
    #[cfg(target_os = "linux")]
    let _ = std::fs::write("/proc/self/comm", env!("CARGO_PKG_NAME"));

    let base_size = [225.0, 147.0];

    let viewport = egui::ViewportBuilder::default()
        .with_inner_size(base_size)
        .with_max_inner_size(base_size)
        .with_min_inner_size(base_size)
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
