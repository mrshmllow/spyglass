use egui::{RichText, ScrollArea, TextStyle, TextureOptions};
use license_fetcher::read_package_list_from_out_dir;

#[derive(Default, PartialEq, Eq)]
pub enum AboutTab {
    #[default]
    Version,
    Licenses,
}

#[derive(Default)]
pub struct About {
    pub tab: AboutTab,
    pub text: Option<Vec<String>>,
}

impl About {
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, AboutTab::Version, "Version");

            ui.selectable_value(&mut self.tab, AboutTab::Licenses, "Licenses");
        });

        ui.separator();

        match self.tab {
            AboutTab::Version => {
                ui.vertical_centered(|ui| {
                    ui.add_space(32.0);
                    ui.add(
                        egui::Image::new(egui::include_image!(concat!(
                            env!("CARGO_MANIFEST_DIR"),
                            "/../../assets/spyglass.webp"
                        )))
                        .texture_options(TextureOptions::NEAREST)
                        .max_width(128.0),
                    );
                    ui.add_space(16.0);

                    ui.add(egui::Label::new(RichText::new(format!(
                        "{} {}",
                        env!("CARGO_PKG_NAME"),
                        env!("CARGO_PKG_VERSION")
                    ))));

                    ui.add(egui::Label::new(RichText::new(env!("CARGO_PKG_AUTHORS"))));

                    ui.add_space(16.0);
                    ui.separator();
                    ui.add_space(16.0);

                    ui.hyperlink(env!("CARGO_PKG_REPOSITORY"));

                    ui.add_space(16.0);
                    ui.separator();
                    ui.add_space(16.0);

                    ui.add(egui::Label::new(
                        RichText::new(concat!("ref: ", env!("BUILD_GIT"))).monospace(),
                    ));
                    ui.add(egui::Label::new(
                        RichText::new(concat!("rustc: ", env!("BUILD_RUSTC"))).monospace(),
                    ));
                    ui.add(egui::Label::new(
                        RichText::new(concat!("target: ", env!("BUILD_TARGET"))).monospace(),
                    ));
                    ui.add(egui::Label::new(
                        RichText::new(concat!("profile: ", env!("BUILD_PROFILE"))).monospace(),
                    ));
                    ui.add(egui::Label::new(
                        RichText::new(concat!("opt level: ", env!("BUILD_OPT_LEVEL"))).monospace(),
                    ));
                    ui.add(egui::Label::new(
                        RichText::new(format!("debug assertions: {}", cfg!(debug_assertions)))
                            .monospace(),
                    ));
                });
            }

            AboutTab::Licenses => {
                ui.label("Adwaita Sans and Adwaita Mono are licensed under OFL-1.1.");
                ui.add_space(4.0);

                let row_height = ui.text_style_height(&TextStyle::Body);

                let text = self.text.get_or_insert_with(|| {
                    read_package_list_from_out_dir!()
                        .unwrap()
                        .to_string()
                        .lines()
                        .map(str::to_owned)
                        .collect()
                });

                ScrollArea::both().auto_shrink(false).show_rows(
                    ui,
                    row_height,
                    text.len(),
                    |ui, row_range| {
                        for line in &text[row_range] {
                            ui.add(
                                egui::Label::new(RichText::new(line).monospace())
                                    .wrap_mode(egui::TextWrapMode::Extend),
                            );
                        }
                    },
                );
            }
        }
    }
}
