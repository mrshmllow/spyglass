use egui::{RichText, ScrollArea, TextStyle};
use license_fetcher::read_package_list_from_out_dir;

#[derive(Default, PartialEq, Eq)]
pub enum AboutTab {
    #[default]
    About,
    Licenses,
}

#[derive(Default)]
pub struct About {
    pub tab: AboutTab,
    pub open: bool,
    pub text: Option<Vec<String>>,
}

impl About {
    pub fn ui(&mut self, ui: &egui::Ui) {
        egui::Window::new("About Spyglass")
            .open(&mut self.open)
            .movable(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, AboutTab::About, "General");

                    ui.selectable_value(&mut self.tab, AboutTab::Licenses, "Licenses");
                });

                ui.separator();

                match self.tab {
                    AboutTab::About => {
                        ui.label("hi");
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
            });

        if !self.open {
            self.text = None;
        }
    }
}
