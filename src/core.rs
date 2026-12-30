use rayon::prelude::*;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};

pub const W: usize = 320;

#[derive(Clone)]
pub struct Analysis { pub path: Vec<[f32; 3 + 1]>, pub w: usize, pub h: usize, pub fps: String }

#[derive(Clone)]
pub struct Settings {
    pub on: [bool; 4], pub smooth: [usize; 4], // X, Y, rotasi, skala
    pub mode: usize, pub noise: [f32; 3], pub rs: f32, pub test: bool, pub encoder: String,
}

fn cmd(name: &str) -> Command {
    let mut c = Command::new(name);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x08000000); }
    c.args(["-v", "error"]);
    c
}
fn spawn(c: &mut Command) -> Result<Child, String> {
    c.spawn().map_err(|e| format!("FFmpeg/FFprobe tidak bisa dijalankan: {e}"))
}
/// false = frame habis
fn fill(r: &mut impl Read, buf: &mut [u8]) -> bool { r.read_exact(buf).is_ok() }

fn motion(a: &[u8], b: &[u8], h: usize) -> [f32; 4] {
    let found: Vec<[f32; 4]> = (0..24).into_par_iter().filter_map(|n| {
        let (x, y) = ((W * (n % 6 + 1) / 7) as i32, (h * (n / 6 + 1) / 5) as i32);
        let at = |f: &[u8], x: i32, y: i32| f[y.clamp(0, h as i32 - 1) as usize * W + x.clamp(0, W as i32 - 1) as usize] as i32;
        let (mut lo, mut hi) = (255, 0);
        for v in -8..8 { for u in -8..8 { let g = at(a, x + u, y + v); lo = lo.min(g); hi = hi.max(g); } }
        if hi - lo < 25 { return None; }
        let sad = |dx: i32, dy: i32| {
            let mut e = 0;
            for v in (-8..8).step_by(2) { for u in (-8..8).step_by(2) { e += (at(a, x + u, y + v) - at(b, x + u + dx, y + v + dy)).abs(); } }
            e
        };
        let mut best = (sad(0, 0), 0, 0);
        for dy in (-20..=20).step_by(2) { for dx in (-20..=20).step_by(2) { let e = sad(dx, dy); if e < best.0 { best = (e, dx, dy); } } }
        let (cx, cy) = (best.1, best.2);
        for dy in cy - 1..=cy + 1 { for dx in cx - 1..=cx + 1 { let e = sad(dx, dy); if e < best.0 { best = (e, dx, dy); } } }
        let (be, bx, by) = best;
        let sub = |l: i32, r: i32| { let q = l - 2 * be + r; if q > 0 { (0.5 * (l - r) as f32 / q as f32).clamp(-0.5, 0.5) } else { 0.0 } };
        Some([x as f32 - W as f32 / 2.0, y as f32 - h as f32 / 2.0,
              bx as f32 + sub(sad(bx - 1, by), sad(bx + 1, by)), by as f32 + sub(sad(bx, by - 1), sad(bx, by + 1))])
    }).collect();
    let mut p = found;
    let mut t = [0.0f32; 4];
    for _ in 0..3 {
        if p.len() < 3 { break; }
        let n = p.len() as f32;
        let m: Vec<f32> = (0..4).map(|k| p.iter().map(|q| q[k]).sum::<f32>() / n).collect();
        let (mut s, mut r, mut d) = (0.0, 0.0, 0.0);
        for q in &p {
            let (x, y, u, v) = (q[0] - m[0], q[1] - m[1], q[2] - m[2], q[3] - m[3]);
            s += x * u + y * v; r += x * v - y * u; d += x * x + y * y;
        }
        if d == 0.0 { break; }
        s /= d; r /= d;
        t = [m[2] - s * m[0] + r * m[1], m[3] - r * m[0] - s * m[1], r.atan2(1.0 + s), (1.0 + s).hypot(r).ln()];
        let err = |q: &[f32; 4]| (q[2] - (t[0] + s * q[0] - r * q[1])).hypot(q[3] - (t[1] + r * q[0] + s * q[1]));
        let mut all: Vec<f32> = p.iter().map(&err).collect();
        all.sort_by(f32::total_cmp);
        let limit = all[all.len() / 2] * 2.0 + 0.5;
        p.retain(|q| err(q) <= limit);
    }
    t
}

pub fn analyze(input: &str, progress: impl Fn(String)) -> Result<Analysis, String> {
    let out = cmd("ffprobe").args(["-select_streams", "v:0", "-show_entries", "stream=width,height,r_frame_rate", "-of", "csv=p=0", input])
        .output().map_err(|e| format!("FFprobe: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Vec<&str> = text.trim().split(',').collect();
    if v.len() < 3 { return Err("Info video tidak terbaca".into()); }
    let (w, h): (usize, usize) = (v[0].parse().map_err(|_| "lebar")?, v[1].parse().map_err(|_| "tinggi")?);
    let gh = (W * h / w) & !1;
    let mut child = spawn(cmd("ffmpeg").args(["-i", input, "-vf", &format!("scale={W}:{gh}"), "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo", "-"]).stdout(Stdio::piped()))?;
    let mut r = child.stdout.take().unwrap();
    let (mut prev, mut cur) = (vec![0u8; W * gh], vec![0u8; W * gh]);
    let mut path: Vec<[f32; 4]> = Vec::new();
    while fill(&mut r, &mut cur) {
        let next = match path.last() {
            Some(last) => { let m = motion(&prev, &cur, gh); std::array::from_fn(|k| last[k] + m[k]) }
            None => [0.0; 4],
        };
        path.push(next);
        std::mem::swap(&mut prev, &mut cur);
        if path.len() % 10 == 0 { progress(format!("Analisis: {} frame", path.len())); }
    }
    let _ = child.wait();
    if path.is_empty() { return Err("Tidak ada frame".into()); }
    Ok(Analysis { path, w, h, fps: v[2].to_string() })
}

/// per frame: [dx, dy, rotasi, skala] koreksi, dan zoom global
fn plan(a: &Analysis, s: &Settings) -> (Vec<[f32; 4]>, f32) {
    let n = a.path.len() as isize;
    let k_px = a.w as f32 / W as f32;
    let c: Vec<[f32; 4]> = (0..n).map(|f| std::array::from_fn(|k| {
        if !s.on[k] { return if k == 3 { 1.0 } else { 0.0 }; }
        let rad = s.smooth[k].max(1) as isize;
        let (mut sum, mut tot) = (0.0, 0.0);
        for i in -rad..=rad {
            let g = (-4.5 * (i * i) as f32 / (rad * rad) as f32).exp();
            sum += a.path[(f + i).clamp(0, n - 1) as usize][k] * g; tot += g;
        }
        let d = sum / tot - a.path[f as usize][k];
        match k { 0 | 1 => d * k_px, 3 => d.exp(), _ => d }
    })).collect();
    let (hw, hh) = (a.w as f32 / 2.0, a.h as f32 / 2.0);
    let corners = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)];
    let mut zoom = 1.0f32;
    for m in &c {
        let (sin, cos) = m[2].sin_cos();
        if s.mode == 0 {
            // sudut layar harus tetap di dalam gambar
            let inside = |z: f32| corners.iter().all(|&(x, y)| {
                let (u, v) = (x / z - m[0], y / z - m[1]);
                ((cos * u + sin * v) / m[3]).abs() <= hw + 0.5 && ((-sin * u + cos * v) / m[3]).abs() <= hh + 0.5
            });
            let (mut lo, mut hi) = (1.0, 2.0);
            for _ in 0..12 { let z = (lo + hi) / 2.0; if inside(z) { hi = z } else { lo = z } }
            zoom = zoom.max(hi);
        } else if s.mode == 2 {
            // sudut gambar harus tetap di dalam layar
            for &(x, y) in &corners {
                let u = m[3] * (cos * x - sin * y) + m[0];
                let v = m[3] * (sin * x + cos * y) + m[1];
                zoom = zoom.min(hw / u.abs().max(1.0)).min(hh / v.abs().max(1.0));
            }
        }
    }
    (c, zoom)
}

fn warp(src: &[u8], dst: &mut [u8], w: usize, h: usize, m: [f32; 4], zoom: f32, skew: f32) {
    let (sin, cos) = m[2].sin_cos();
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    dst.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        let oy = y as f32 + 0.5 - hh;
        let shift = skew * (oy / h as f32);
        for (x, px) in row.chunks_mut(3).enumerate() {
            let u = (x as f32 + 0.5 - hw + shift) / zoom - m[0];
            let v = oy / zoom - m[1];
            let sx = (cos * u + sin * v) / m[3] + hw - 0.5;
            let sy = (-sin * u + cos * v) / m[3] + hh - 0.5;
            if sx < -0.5 || sy < -0.5 || sx > w as f32 - 0.5 || sy > h as f32 - 0.5 { px.fill(0); continue; }
            let (sx, sy) = (sx.clamp(0.0, (w - 1) as f32), sy.clamp(0.0, (h - 1) as f32));
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            for k in 0..3 {
                let g = |x: usize, y: usize| src[(y * w + x) * 3 + k] as f32;
                let top = g(x0, y0) + (g(x1, y0) - g(x0, y0)) * fx;
                let bot = g(x0, y1) + (g(x1, y1) - g(x0, y1)) * fx;
                px[k] = (top + (bot - top) * fy + 0.5) as u8;
            }
        }
    });
}

pub fn export(input: &str, output: &str, a: &Analysis, s: &Settings, progress: impl Fn(String)) -> Result<(), String> {
    if input == output { return Err("File hasil harus beda dari file asli".into()); }
    let (c, zoom) = plan(a, s);
    let size = format!("{}x{}", a.w, a.h);
    let [l, ch, t] = s.noise;
    let mut dec = cmd("ffmpeg");
    dec.args(["-i", input]);
    if l + ch + t > 0.0 { dec.args(["-vf", &format!("hqdn3d={l}:{ch}:{t}:{t}")]); }
    let mut dec = spawn(dec.args(["-fps_mode", "passthrough", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]).stdout(Stdio::piped()))?;
    let mut enc = spawn(cmd("ffmpeg").args(["-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &size, "-r", &a.fps, "-i", "-", "-i", input,
        "-map", "0:v", "-map", "1:a?", "-c:v", &s.encoder, "-b:v", "25M", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", output]).stdin(Stdio::piped()))?;
    let mut r = dec.stdout.take().unwrap();
    let mut wr = enc.stdin.take().unwrap();
    let (mut src, mut dst) = (vec![0u8; a.w * a.h * 3], vec![0u8; a.w * a.h * 3]);
    let fps: Vec<f32> = a.fps.split('/').filter_map(|x| x.parse().ok()).collect();
    let limit = if s.test { (5.0 * fps[0] / fps.get(1).unwrap_or(&1.0)) as usize } else { usize::MAX };
    let mut f = 0;
    while f < c.len().min(limit) && fill(&mut r, &mut src) {
        let vx = if f > 0 { (a.path[f][0] - a.path[f - 1][0]) * a.w as f32 / W as f32 } else { 0.0 };
        warp(&src, &mut dst, a.w, a.h, c[f], zoom, vx * s.rs);
        if wr.write_all(&dst).is_err() { break; }
        f += 1;
        if f % 5 == 0 { progress(format!("Ekspor: {f}/{}", c.len().min(limit))); }
    }
    drop(wr);
    drop(r);
    let _ = dec.kill();
    let _ = dec.wait();
    if !enc.wait().map_err(|e| e.to_string())?.success() { return Err("Encoder gagal. Coba libx264".into()); }
    Ok(())
}
