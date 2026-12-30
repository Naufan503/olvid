#![windows_subsystem = "windows"]
mod core;
use crate::core::{Analysis, Seg, Settings};
use eframe::egui::{self, ColorImage};
use std::sync::mpsc::{channel, Receiver, Sender};

type Frames = (usize, usize, Vec<(Vec<u8>, Vec<u8>)>);
enum Msg { Info(String), Ready(Analysis), Preview(Frames), Rs(f32), Done(String) }

struct App {
    input: String, status: String, data: Option<Analysis>, segs: Vec<Seg>, sel: usize, at: usize,
    rs: f32, encoder: String, zoom100: bool, clip: Option<Frames>, t0: f64, rx: Option<Receiver<Msg>>,
}

fn base() -> Settings {
    Settings { on: [true, true, true, false], smooth: [24; 4], mode: 0, noise: [3.0, 5.0, 4.0] }
}
fn rs_file() -> std::path::PathBuf {
    std::env::var_os("APPDATA").map(Into::into).unwrap_or_else(std::env::temp_dir).join("olah-video-rs.txt")
}
fn pick() -> Option<String> {
    rfd::FileDialog::new().add_filter("Video", &["mov", "mp4"]).pick_file().map(|p| p.display().to_string())
}

impl App {
    fn job(&mut self, ctx: &egui::Context, f: impl FnOnce(&Sender<Msg>) -> Result<Msg, String> + Send + 'static) {
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let m = f(&tx).unwrap_or_else(Msg::Done);
            let _ = tx.send(m);
            ctx.request_repaint();
        });
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if ui.button("Pilih video").clicked() {
                if let Some(p) = pick() { self.input = p; self.data = None; self.segs.clear(); self.clip = None; }
            }
            if ui.button("Analisis").clicked() && !self.input.is_empty() {
                let input = self.input.clone();
                self.job(ctx, move |tx| core::analyze(&input, |t| { let _ = tx.send(Msg::Info(t)); }).map(Msg::Ready));
            }
        });
        ui.label(&self.input);
        ui.collapsing("Rolling shutter (tersimpan)", |ui| {
            ui.label("Simpan pola, tampilkan penuh di monitor, rekam sambil geser kamera kanan-kiri, lalu kalibrasi.");
            ui.horizontal(|ui| {
                if ui.button("Simpan pola").clicked() {
                    if let Some(p) = rfd::FileDialog::new().set_file_name("pola.png").save_file() {
                        self.status = core::pattern(&p.display().to_string()).err().unwrap_or("Pola tersimpan".into());
                    }
                }
                if ui.button("Kalibrasi dari rekaman").clicked() {
                    if let Some(p) = pick() { self.job(ctx, move |_| core::calibrate(&p).map(Msg::Rs)); }
                }
            });
            if ui.add(egui::Slider::new(&mut self.rs, -1.0..=1.0).text("koreksi")).changed() {
                let _ = std::fs::write(rs_file(), self.rs.to_string());
            }
        });
        let Some(a) = self.data.clone() else { return };
        ui.separator();
        ui.add(egui::Slider::new(&mut self.at, 0..=a.path.len() - 1).text("posisi (frame)"));
        ui.horizontal_wrapped(|ui| {
            for (i, g) in self.segs.iter().enumerate() {
                let r = core::fps(&a);
                let name = format!("Klip {} ({:.1}-{:.1} dtk){}", i + 1, g.start as f32 / r, g.end as f32 / r, if g.cut { " [dibuang]" } else { "" });
                if ui.selectable_label(i == self.sel, name).clicked() { self.sel = i; self.at = g.start; }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Potong di posisi").clicked() {
                if let Some(i) = self.segs.iter().position(|g| self.at > g.start && self.at < g.end) {
                    let mut right = self.segs[i].clone();
                    right.start = self.at;
                    self.segs[i].end = self.at;
                    self.segs.insert(i + 1, right);
                    self.sel = i + 1;
                }
            }
            if ui.button("Salin setelan ke semua klip").clicked() {
                let s = self.segs[self.sel].s.clone();
                for g in &mut self.segs { g.s = s.clone(); }
            }
        });
        let g = &mut self.segs[self.sel];
        ui.checkbox(&mut g.cut, "Buang klip ini");
        ui.add(egui::Slider::new(&mut g.speed, 0.5..=4.0).text("speed"));
        for (k, name) in ["X", "Y", "Rotasi", "Scale"].iter().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut g.s.on[k], *name);
                ui.add(egui::Slider::new(&mut g.s.smooth[k], 1..=120).text("smoothness"));
            });
        }
        ui.horizontal(|ui| for (i, n) in ["Crop", "Tanpa crop", "Utuh (mengecil)"].iter().enumerate() { ui.radio_value(&mut g.s.mode, i, *n); });
        for (k, name) in ["Noise bintik", "Noise warna", "Noise antar-frame"].iter().enumerate() {
            ui.add(egui::Slider::new(&mut g.s.noise[k], 0.0..=15.0).text(*name));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.zoom100, "Zoom 100% (cek noise)");
            if ui.button("Buat pratinjau 3 detik").clicked() {
                let g = self.segs[self.sel].clone();
                let at = if self.at >= g.start && self.at < g.end { self.at } else { g.start };
                let (input, a, rs, z) = (self.input.clone(), a.clone(), self.rs, self.zoom100);
                self.job(ctx, move |_| core::preview(&input, &a, &g, at, rs, z).map(Msg::Preview));
            }
        });
        if let Some((w, h, frames)) = &self.clip {
            let now = ctx.input(|i| i.time);
            let n = ((now - self.t0) * core::fps(&a) as f64) as usize % frames.len();
            ui.label("Kiri asli, kanan hasil");
            ui.columns(2, |col| {
                for (i, data) in [&frames[n].0, &frames[n].1].into_iter().enumerate() {
                    let t = col[i].ctx().load_texture(format!("p{i}"), ColorImage::from_rgb([*w, *h], data), Default::default());
                    col[i].add(egui::Image::new(&t).max_width(col[i].available_width()));
                }
            });
            ctx.request_repaint();
        }
        ui.horizontal(|ui| { ui.label("Encoder"); ui.text_edit_singleline(&mut self.encoder); });
        if ui.button("Ekspor semua klip").clicked() {
            if let Some(out) = rfd::FileDialog::new().set_file_name("hasil.mp4").save_file() {
                let (input, segs, rs, enc) = (self.input.clone(), self.segs.clone(), self.rs, self.encoder.clone());
                self.job(ctx, move |tx| {
                    core::export(&input, &out.display().to_string(), &a, &segs, rs, &enc, |t| { let _ = tx.send(Msg::Info(t)); })
                        .map(|_| Msg::Done("Selesai".into()))
                });
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let msgs: Vec<Msg> = self.rx.as_ref().map(|r| r.try_iter().collect()).unwrap_or_default();
        for m in msgs {
            if !matches!(m, Msg::Info(_)) { self.rx = None; }
            match m {
                Msg::Info(t) => self.status = t,
                Msg::Done(t) => self.status = t,
                Msg::Ready(a) => {
                    self.segs = vec![Seg { start: 0, end: a.path.len(), cut: false, speed: 1.0, s: base() }];
                    self.sel = 0; self.at = 0; self.data = Some(a); self.status = "Analisis selesai".into();
                }
                Msg::Preview(f) => { self.clip = Some(f); self.t0 = ctx.input(|i| i.time); self.status = "Pratinjau berputar".into(); }
                Msg::Rs(v) => { self.rs = v; let _ = std::fs::write(rs_file(), v.to_string()); self.status = format!("Kalibrasi tersimpan: {v:.2}"); }
            }
        }
        if self.rx.is_some() { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.label(&self.status);
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_enabled_ui(self.rx.is_none(), |ui| self.controls(ui, ctx));
            });
        });
    }
}

fn main() -> eframe::Result {
    let rs = std::fs::read_to_string(rs_file()).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0);
    let app = App { input: String::new(), status: "Pilih video".into(), data: None, segs: vec![], sel: 0, at: 0,
        rs, encoder: "libx264".into(), zoom100: false, clip: None, t0: 0.0, rx: None };
    eframe::run_native("Olah Video", Default::default(), Box::new(|_| Ok(Box::new(app))))
}
