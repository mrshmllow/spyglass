use egui::{Color32, Frame, RichText, Stroke};
use smithay::utils::{Physical, Size};

use crate::ui::about::About;

#[derive(Default)]
pub struct VisualEditor {
    about: Option<About>,
    about_open: bool,
}

impl VisualEditor {
    #[expect(clippy::cast_precision_loss)]
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        preview: egui::TextureId,
        preview_size: Size<i32, Physical>,
    ) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Spyglass", |ui| {
                ui.hyperlink_to(
                    "Report Issue",
                    "https://github.com/mrshmllow/spyglass/issues/new",
                );

                ui.hyperlink_to("Documentation", "https://mrshmllow.github.io/spyglass/");

                if ui.button("About").clicked() {
                    self.about = Some(About::default());
                    self.about_open = true;
                }
            });
        });

        let red = Color32::from_rgb(220, 60, 60);
        Frame::new()
            .fill(red.gamma_multiply(0.15))
            .stroke(Stroke::new(1.0, red))
            .corner_radius(6)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("This feature is in development.").strong());
                });
            });

        if let Some(about) = self.about.as_mut() {
            egui::Window::new("About Spyglass")
                .resizable(true)
                .open(&mut self.about_open)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .movable(true)
                .show(ui, |ui| {
                    about.ui(ui);
                });
        }

        egui::CentralPanel::default().show(ui, |ui| {
            let available = ui.available_rect_before_wrap();
            let canvas_size = egui::vec2(preview_size.w as f32, preview_size.h as f32);
            let scale = (available.width() / canvas_size.x)
                .min(available.height() / canvas_size.y)
                .min(1.0); // matches shrink_to_fit(); drop .min(1.0) to allow upscaling
            let preview_rect =
                egui::Rect::from_center_size(available.center(), canvas_size * scale);
            egui::Image::new(egui::load::SizedTexture::new(preview, canvas_size))
                .paint_at(ui, preview_rect);
        });
    }
}
