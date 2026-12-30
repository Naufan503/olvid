#![windows_subsystem = "windows"]
mod core;
use crate::core::*;
use eframe::egui::{self, Color32, ColorImage, Key, Rect};
use std::sync::mpsc::{channel, Receiver, Sender};

type Proxy = (usize, usize, Vec<Vec<u8>>);
enum Msg { Info(String), Ready(Analysis, Proxy), Noise(ColorImage), Rs(f32), Done(String) }

#[derive(Default)]
struct App {
    input: String, status: String, data: Option<Analysis>, proxy: Proxy, segs: Vec<Seg>, sel: usize,
    zooms: Zooms, mark: Option<usize>, pos: f32, playing: bool, original: bool,
    plan: Option<(usize, Vec<Corr>, f32)>, noise: Option<egui::TextureHandle>, rs: f32, rx: Option<Receiver<Msg>>,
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
        self.playing = false;
        let ctx = ctx.clone();
        std::thread::spawn(move || { let m = f(&tx).unwrap_or_else(Msg::Done); let _ = tx.send(m); ctx.request_repaint(); });
    }

    fn files(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.button("Buka video").clicked() {
            if let Some(p) = pick() {
                self.input = p.clone();
                self.data = None; self.segs.clear(); self.plan = None; self.noise = None;
                self.job(ctx, move |tx| {
                    let a = analyze(&p, |t| { let _ = tx.send(Msg::Info(t)); })?;
                    let _ = tx.send(Msg::Info("Menyiapkan preview...".into()));
                    let px = proxy(&p, &a)?;
                    Ok(Msg::Ready(a, px))
                });
            }
        }
        if let Some(a) = self.data.clone() {
            if ui.button("Ekspor").clicked() {
                if let Some(out) = rfd::FileDialog::new().set_file_name("hasil.mp4").save_file() {
                    let (input, segs, z, rs) = (self.input.clone(), self.segs.clone(), self.zooms.clone(), self.rs);
                    self.job(ctx, move |tx| export(&input, &out.display().to_string(), &a, &segs, &z, rs, "libx264", |t| { let _ = tx.send(Msg::Info(t)); })
                        .map(|_| Msg::Done("Ekspor selesai".into())));
                }
            }
        }
        if ui.button("Simpan pola kalibrasi").clicked() {
            if let Some(p) = rfd::FileDialog::new().set_file_name("pola.png").save_file() {
                self.status = pattern(&p.display().to_string()).err().unwrap_or("Pola tersimpan".into());
            }
        }
        if ui.button("Kalibrasi rolling shutter").clicked() {
            if let Some(p) = pick() { self.job(ctx, move |_| calibrate(&p).map(Msg::Rs)); }
        }
        ui.label(&self.status);
    }

    fn settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(a) = self.data.clone() else { return };
        let g = &mut self.segs[self.sel];
        let before = (g.s.on, g.s.smooth, g.s.mode, g.s.jelly, g.s.keep_zoom, g.s.max_crop);
        ui.heading(format!("Klip {}", self.sel + 1));
        for (k, name) in ["X", "Y", "Rotasi", "Scale"].iter().enumerate() {
            ui.checkbox(&mut g.s.on[k], *name);
            ui.add(egui::Slider::new(&mut g.s.smooth[k], 1..=120).text("halus"));
        }
        ui.checkbox(&mut g.s.keep_zoom, "Biarkan zoom asli");
        for (i, n) in ["Crop", "Tanpa crop", "Utuh (mengecil)"].iter().enumerate() { ui.radio_value(&mut g.s.mode, i, *n); }
        ui.add(egui::Slider::new(&mut g.s.jelly, 0.0..=1.5).text("anti-wobble (eksperimen)"));
        ui.add(egui::Slider::new(&mut g.s.max_crop, 1.0..=1.5).text("maks crop"));
        if ui.add(egui::Slider::new(&mut self.rs, -1.0..=1.0).text("rolling shutter")).changed() {
            let _ = std::fs::write(rs_file(), self.rs.to_string());
        }
        if ui.button("Ukur RS dari video ini").clicked() {
            match auto_rs(&a) {
                Ok(v) => { self.rs = v; let _ = std::fs::write(rs_file(), v.to_string()); self.status = format!("RS dari video: {v:.2}"); }
                Err(e) => self.status = e,
            }
        }
        ui.add(egui::Slider::new(&mut g.speed, 0.5..=4.0).text("speed"));
        if before != (g.s.on, g.s.smooth, g.s.mode, g.s.jelly, g.s.keep_zoom, g.s.max_crop) { self.plan = None; }
        ui.separator();
        for (k, name) in ["bintik", "warna", "antar-frame"].iter().enumerate() {
            ui.add(egui::Slider::new(&mut g.s.noise[k], 0.0..=15.0).text(*name));
        }
        if ui.button("Cek noise 100%").clicked() {
            let (g, at, input, z, rs, ctx2) = (g.clone(), self.pos as usize, self.input.clone(), self.zooms.clone(), self.rs, ctx.clone());
            let at = at.clamp(g.start, g.end - 1);
            self.job(&ctx2, move |_| preview(&input, &a, &g, &z, at, rs, true).map(|(w, h, f)| Msg::Noise(ColorImage::from_rgb([w, h], &f[0].1))));
        }
        if ui.button("Salin setelan ke semua klip").clicked() {
            let s = self.segs[self.sel].s.clone();
            for g in &mut self.segs { g.s = s.clone(); }
        }
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        let Some(a) = &self.data else { return };
        let (n, fps) = (a.path.len(), fps(a));
        ui.horizontal(|ui| {
            if ui.button(if self.playing { "Pause" } else { "Play" }).clicked() || ui.input(|i| i.key_pressed(Key::Space)) { self.playing = !self.playing; }
            let at = self.pos as usize;
            if ui.button("Potong (S)").clicked() || ui.input(|i| i.key_pressed(Key::S)) {
                if let Some(i) = self.segs.iter().position(|g| at > g.start && at < g.end) {
                    let mut right = self.segs[i].clone();
                    right.start = at;
                    self.segs[i].end = at;
                    self.segs.insert(i + 1, right);
                    self.sel = i + 1; self.plan = None;
                }
            }
            let cut = &mut self.segs[self.sel].cut;
            if ui.button(if *cut { "Pakai klip" } else { "Buang klip" }).clicked() { *cut = !*cut; }
            if ui.button(if self.mark.is_some() { "Zoom selesai di sini" } else { "Zoom mulai di sini" }).clicked() {
                match self.mark.take() {
                    Some(m) => { self.zooms.push((m.min(at), m.max(at) + 1)); self.plan = None; }
                    None => self.mark = Some(at),
                }
            }
            if ui.button("Hapus tanda zoom").clicked() { self.zooms.retain(|&(x, y)| at < x || at >= y); self.plan = None; }
            ui.checkbox(&mut self.original, "Lihat asli");
            ui.label(format!("{:.2} / {:.2} dtk", self.pos / fps, n as f32 / fps));
        });
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), egui::Sense::click_and_drag());
        let x = |f: usize| r.left() + r.width() * f as f32 / n as f32;
        let p = ui.painter();
        for (i, g) in self.segs.iter().enumerate() {
            let col = if g.cut { Color32::from_rgb(90, 40, 40) } else if i == self.sel { Color32::from_rgb(70, 130, 190) } else { Color32::from_rgb(60, 80, 100) };
            p.rect_filled(Rect::from_x_y_ranges(x(g.start) + 1.0..=x(g.end) - 1.0, r.top() + 10.0..=r.bottom()), 4.0, col);
        }
        for &(s, e) in &self.zooms { p.rect_filled(Rect::from_x_y_ranges(x(s)..=x(e), r.top()..=r.top() + 8.0), 0.0, Color32::YELLOW); }
        p.vline(x(self.pos as usize), r.y_range(), (2.0, Color32::WHITE));
        if let Some(m) = resp.interact_pointer_pos() {
            self.pos = ((m.x - r.left()) / r.width() * n as f32).clamp(0.0, (n - 1) as f32);
            let at = self.pos as usize;
            if let Some(i) = self.segs.iter().position(|g| at >= g.start && at < g.end) { if i != self.sel { self.sel = i; self.plan = None; } }
        }
    }

    fn view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if let Some(t) = &self.noise {
            ui.label("Cek noise (klik gambar untuk menutup)");
            if ui.add(egui::Image::new(t).shrink_to_fit().sense(egui::Sense::click())).clicked() { self.noise = None; }
            return;
        }
        let Some(a) = &self.data else { return };
        let (w, h, frames) = &self.proxy;
        if frames.is_empty() { return; }
        if self.playing {
            let at = self.pos as usize;
            let cur = self.segs.iter().position(|g| at >= g.start && at < g.end).unwrap_or(0);
            self.pos += ctx.input(|i| i.stable_dt).min(0.1) * fps(a) * self.segs[cur].speed;
            // lompati klip yang dibuang
            while let Some(g) = self.segs.iter().find(|g| g.cut && self.pos >= g.start as f32 && self.pos < g.end as f32) { self.pos = g.end as f32; }
            if self.pos >= frames.len() as f32 { self.pos = 0.0; self.playing = false; }
            ctx.request_repaint();
        }
        let f = (self.pos as usize).min(frames.len() - 1);
        let i = self.segs.iter().position(|g| f >= g.start && f < g.end).unwrap_or(0);
        if self.plan.as_ref().map(|p| p.0) != Some(i) {
            let (c, z) = plan(a, &self.segs[i], &self.zooms);
            self.plan = Some((i, c, z));
        }
        let mut out = frames[f].clone();
        if let (false, Some((_, c, z))) = (self.original, &self.plan) {
            let k = *w as f32 / a.w as f32;
            warp(&frames[f], &mut out, *w, *h, &c[f - self.segs[i].start], k, *z, skew(a, f, self.rs));
        }
        let t = ctx.load_texture("view", ColorImage::from_rgb([*w, *h], &out), Default::default());
        let fit = (ui.available_width() / *w as f32).min(ui.available_height() / *h as f32);
        ui.centered_and_justified(|ui| ui.image((t.id(), egui::vec2(*w as f32, *h as f32) * fit)));
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let msgs: Vec<Msg> = self.rx.as_ref().map(|r| r.try_iter().collect()).unwrap_or_default();
        for m in msgs {
            if !matches!(m, Msg::Info(_)) { self.rx = None; }
            match m {
                Msg::Info(t) | Msg::Done(t) => self.status = t,
                Msg::Ready(a, p) => {
                    let s = Settings { on: [true, true, true, false], smooth: [24; 4], mode: 0, max_crop: 1.15, noise: [3.0, 5.0, 4.0], jelly: 0.0, keep_zoom: false };
                    self.segs = vec![Seg { start: 0, end: a.path.len(), cut: false, speed: 1.0, s }];
                    self.zooms = detect_zoom(&a); self.sel = 0; self.pos = 0.0;
                    self.proxy = p; self.data = Some(a); self.status = "Siap".into();
                }
                Msg::Noise(img) => self.noise = Some(ctx.load_texture("noise", img, Default::default())),
                Msg::Rs(v) => { self.rs = v; let _ = std::fs::write(rs_file(), v.to_string()); self.status = format!("Kalibrasi tersimpan: {v:.2}"); }
            }
        }
        let idle = self.rx.is_none();
        if !idle { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
        egui::TopBottomPanel::top("top").show(ctx, |ui| ui.add_enabled_ui(idle, |ui| ui.horizontal(|ui| self.files(ui, ctx))));
        egui::TopBottomPanel::bottom("time").show(ctx, |ui| ui.add_enabled_ui(idle, |ui| self.timeline(ui)));
        egui::SidePanel::right("set").min_width(260.0).show(ctx, |ui| egui::ScrollArea::vertical().show(ui, |ui| ui.add_enabled_ui(idle, |ui| self.settings(ui, ctx))));
        egui::CentralPanel::default().show(ctx, |ui| self.view(ui, ctx));
    }
}

fn main() -> eframe::Result {
    let rs = std::fs::read_to_string(rs_file()).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0);
    let app = App { rs, status: "Buka video untuk mulai".into(), ..Default::default() };
    eframe::run_native("Olah Video", Default::default(), Box::new(|_| Ok(Box::new(app))))
}
