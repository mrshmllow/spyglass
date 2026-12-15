use crate::ui::about::About;

#[derive(Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    About,
    Profiles,
}

pub struct Settings {
    pub open: bool,
    pub page: SettingsPage,

    pub left: bool,

    pub about: About,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            open: false,
            page: SettingsPage::About,
            left: true,
            about: About::default(),
        }
    }
}

impl Settings {
    pub fn ui(&mut self, ui: &egui::Ui) {
        egui::Window::new("Spyglass")
            .open(&mut self.open)
            .movable(true)
            .show(ui, |ui| {
                egui::Panel::left("left_panel")
                    .resizable(true)
                    .default_size(150.0)
                    .size_range(150.0..=200.0)
                    .show_collapsible(ui, &mut true, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.selectable_value(&mut self.page, SettingsPage::Profiles, "Profiles");
                            ui.selectable_value(
                                &mut self.page,
                                SettingsPage::About,
                                "About Spyglass",
                            );
                        });
                    });

                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        ..Default::default()
                    })
                    .show(ui, |ui| match self.page {
                        SettingsPage::About => self.about.ui(ui),
                        SettingsPage::Profiles => {}
                    });
            });
    }
}
