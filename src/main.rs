#![windows_subsystem = "windows"]
mod core;
use crate::core::{Analysis, Settings};
use eframe::egui;
use std::sync::mpsc::{channel, Receiver};

enum Msg { Info(String), Ready(Analysis), Done(String) }

struct App { input: String, status: String, data: Option<Analysis>, s: Settings, rx: Option<Receiver<Msg>> }

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(rx) = &self.rx {
            let mut finished = false;
            while let Ok(m) = rx.try_recv() {
                match m {
                    Msg::Info(t) => self.status = t,
                    Msg::Ready(a) => { self.data = Some(a); self.status = "Analisis selesai".into(); finished = true; }
                    Msg::Done(t) => { self.status = t; finished = true; }
                }
            }
            if finished { self.rx = None; }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_enabled_ui(self.rx.is_none(), |ui| self.controls(ui, ctx));
                ui.separator();
                ui.label(&self.status);
            });
        });
    }
}

impl App {
    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.button("Pilih video").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("Video", &["mov", "mp4"]).pick_file() {
                self.input = p.display().to_string();
                self.data = None;
            }
        }
        ui.label(&self.input);
        if ui.button("Analisis").clicked() && !self.input.is_empty() {
            let (tx, rx) = channel();
            self.rx = Some(rx);
            let (input, ctx) = (self.input.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = core::analyze(&input, |t| { let _ = tx.send(Msg::Info(t)); });
                let _ = tx.send(match r { Ok(a) => Msg::Ready(a), Err(e) => Msg::Done(e) });
                ctx.request_repaint();
            });
        }
        ui.heading("Stabilizer");
        for (k, name) in ["X", "Y", "Rotasi", "Scale"].iter().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.s.on[k], *name);
                ui.add(egui::Slider::new(&mut self.s.smooth[k], 1..=120).text("smoothness"));
            });
        }
        ui.horizontal(|ui| for (i, n) in ["Crop", "Tanpa crop", "Utuh (mengecil)"].iter().enumerate() {
            ui.radio_value(&mut self.s.mode, i, *n);
        });
        ui.heading("Noise");
        for (k, name) in ["Bintik", "Warna", "Antar-frame"].iter().enumerate() {
            ui.add(egui::Slider::new(&mut self.s.noise[k], 0.0..=15.0).text(*name));
        }
        ui.heading("Rolling shutter");
        ui.add(egui::Slider::new(&mut self.s.rs, -1.0..=1.0).text("koreksi"));
        ui.heading("Ekspor");
        ui.checkbox(&mut self.s.test, "Tes 5 detik saja");
        ui.horizontal(|ui| { ui.label("Encoder"); ui.text_edit_singleline(&mut self.s.encoder); });
        if ui.add_enabled(self.data.is_some(), egui::Button::new("Ekspor")).clicked() {
            if let Some(out) = rfd::FileDialog::new().set_file_name("hasil.mp4").save_file() {
                let (tx, rx) = channel();
                self.rx = Some(rx);
                let (input, a, s, ctx) = (self.input.clone(), self.data.clone().unwrap(), self.s.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let r = core::export(&input, &out.display().to_string(), &a, &s, |t| { let _ = tx.send(Msg::Info(t)); });
                    let _ = tx.send(Msg::Done(match r { Ok(()) => "Selesai".into(), Err(e) => e }));
                    ctx.request_repaint();
                });
            }
        }
    }
}

fn main() -> eframe::Result {
    let s = Settings { on: [true, true, true, false], smooth: [24; 4], mode: 0, noise: [3.0, 5.0, 4.0], rs: 0.0, test: true, encoder: "libx264".into() };
    eframe::run_native("Olah Video", Default::default(), Box::new(|_| Ok(Box::new(App {
        input: String::new(), status: "Pilih video".into(), data: None, s, rx: None,
    }))))
}
