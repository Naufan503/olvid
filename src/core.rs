use rayon::prelude::*;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};

pub const W: usize = 320;

#[derive(Clone)]
pub struct Analysis { pub path: Vec<[f32; 3 + 1]>, pub w: usize, pub h: usize, pub fps: String }

#[derive(Clone)]
pub struct Settings {
    pub on: [bool; 4], pub smooth: [usize; 4], // X, Y, rotasi, skala
    pub mode: usize, pub noise: [f32; 3],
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
fn plan(a: &Analysis, path: &[[f32; 4]], s: &Settings) -> (Vec<[f32; 4]>, f32) {
    let n = path.len() as isize;
    let k_px = a.w as f32 / W as f32;
    let c: Vec<[f32; 4]> = (0..n).map(|f| std::array::from_fn(|k| {
        if !s.on[k] { return if k == 3 { 1.0 } else { 0.0 }; }
        let rad = s.smooth[k].max(1) as isize;
        let (mut sum, mut tot) = (0.0, 0.0);
        for i in -rad..=rad {
            let g = (-4.5 * (i * i) as f32 / (rad * rad) as f32).exp();
            sum += path[(f + i).clamp(0, n - 1) as usize][k] * g; tot += g;
        }
        let d = sum / tot - path[f as usize][k];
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

#[derive(Clone)]
pub struct Seg { pub start: usize, pub end: usize, pub cut: bool, pub speed: f32, pub s: Settings }

pub fn fps(a: &Analysis) -> f32 {
    let v: Vec<f32> = a.fps.split('/').filter_map(|x| x.parse().ok()).collect();
    v[0] / v.get(1).copied().unwrap_or(1.0)
}
fn skew(a: &Analysis, f: usize, rs: f32) -> f32 {
    if f == 0 { 0.0 } else { (a.path[f][0] - a.path[f - 1][0]) * a.w as f32 / W as f32 * rs }
}
/// decoder rgb24 mulai dari frame tertentu
fn decoder(input: &str, a: &Analysis, from: usize, noise: [f32; 3]) -> Result<Child, String> {
    let ss = format!("{:.4}", (from as f32 - 0.5).max(0.0) / fps(a));
    let [l, c, t] = noise;
    let mut d = cmd("ffmpeg");
    d.args(["-ss", &ss, "-i", input]);
    if l + c + t > 0.0 { d.args(["-vf", &format!("hqdn3d={l}:{c}:{t}:{t}")]); }
    spawn(d.args(["-fps_mode", "passthrough", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]).stdout(Stdio::piped()))
}

/// pratinjau maksimal 3 detik: (lebar, tinggi, [(asli, hasil)])
pub fn preview(input: &str, a: &Analysis, g: &Seg, at: usize, rs: f32, zoom100: bool) -> Result<(usize, usize, Vec<(Vec<u8>, Vec<u8>)>), String> {
    let (c, zoom) = plan(a, &a.path[g.start..g.end], &g.s);
    let step = if zoom100 { 1 } else { (a.w / 640).max(1) };
    let (pw, ph) = if zoom100 { (a.w.min(640), a.h.min(360)) } else { (a.w / step, a.h / step) };
    let small = |v: &[u8]| {
        let (ox, oy) = if zoom100 { ((a.w - pw) / 2, (a.h - ph) / 2) } else { (0, 0) };
        let mut o = Vec::with_capacity(pw * ph * 3);
        for y in 0..ph { for x in 0..pw { let i = ((oy + y * step) * a.w + ox + x * step) * 3; o.extend_from_slice(&v[i..i + 3]); } }
        o
    };
    let mut clean = decoder(input, a, at, [0.0; 3])?;
    let mut den = decoder(input, a, at, g.s.noise)?;
    let (mut r1, mut r2) = (clean.stdout.take().unwrap(), den.stdout.take().unwrap());
    let size = a.w * a.h * 3;
    let (mut x, mut y, mut z) = (vec![0u8; size], vec![0u8; size], vec![0u8; size]);
    let mut out = Vec::new();
    for f in at..g.end.min(at + (3.0 * fps(a)) as usize) {
        if !fill(&mut r1, &mut x) || !fill(&mut r2, &mut y) { break; }
        warp(&y, &mut z, a.w, a.h, c[f - g.start], zoom, skew(a, f, rs));
        out.push((small(&x), small(&z)));
    }
    for d in [&mut clean, &mut den] { let _ = d.kill(); let _ = d.wait(); }
    if out.is_empty() { return Err("Pratinjau gagal".into()); }
    Ok((pw, ph, out))
}

pub fn export(input: &str, output: &str, a: &Analysis, segs: &[Seg], rs: f32, encoder: &str, progress: impl Fn(String)) -> Result<(), String> {
    if input == output { return Err("File hasil harus beda dari file asli".into()); }
    let keep: Vec<&Seg> = segs.iter().filter(|g| !g.cut).collect();
    if keep.is_empty() { return Err("Semua klip dipotong".into()); }
    let audio = cmd("ffprobe").args(["-select_streams", "a:0", "-show_entries", "stream=index", "-of", "csv=p=0", input])
        .output().map(|o| !o.stdout.is_empty()).unwrap_or(false);
    let size = format!("{}x{}", a.w, a.h);
    let mut e = cmd("ffmpeg");
    e.args(["-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &size, "-r", &a.fps, "-i", "-"]);
    if audio {
        let r = fps(a);
        let mut graph = String::new();
        for (i, g) in keep.iter().enumerate() {
            graph += &format!("[1:a]atrim=start={}:end={},asetpts=PTS-STARTPTS,atempo={}[a{i}];", g.start as f32 / r, g.end as f32 / r, g.speed);
        }
        for i in 0..keep.len() { graph += &format!("[a{i}]"); }
        graph += &format!("concat=n={}:v=0:a=1[a]", keep.len());
        e.args(["-i", input, "-filter_complex", &graph, "-map", "0:v", "-map", "[a]", "-c:a", "aac"]);
    }
    let mut enc = spawn(e.args(["-c:v", encoder, "-b:v", "25M", "-pix_fmt", "yuv420p", output]).stdin(Stdio::piped()))?;
    let mut wr = enc.stdin.take().unwrap();
    let (mut src, mut dst) = (vec![0u8; a.w * a.h * 3], vec![0u8; a.w * a.h * 3]);
    for (i, g) in keep.iter().enumerate() {
        let (c, zoom) = plan(a, &a.path[g.start..g.end], &g.s);
        let mut dec = decoder(input, a, g.start, g.s.noise)?;
        let mut r = dec.stdout.take().unwrap();
        let mut next = 0.0f32; // posisi frame sumber berikutnya
        for n in 0..g.end - g.start {
            if !fill(&mut r, &mut src) { break; }
            if next < (n + 1) as f32 {
                warp(&src, &mut dst, a.w, a.h, c[n], zoom, skew(a, g.start + n, rs));
                while next < (n + 1) as f32 {
                    if wr.write_all(&dst).is_err() { return Err("Encoder gagal. Coba libx264".into()); }
                    next += g.speed;
                }
            }
            if n % 5 == 0 { progress(format!("Klip {}/{}: {n}/{}", i + 1, keep.len(), g.end - g.start)); }
        }
        let _ = dec.kill();
        let _ = dec.wait();
    }
    drop(wr);
    if !enc.wait().map_err(|x| x.to_string())?.success() { return Err("Encoder gagal. Coba libx264".into()); }
    Ok(())
}

/// ukur rolling shutter dari rekaman pola garis yang digeser kanan-kiri
pub fn calibrate(input: &str) -> Result<f32, String> {
    let h = 180;
    let mut child = spawn(cmd("ffmpeg").args(["-i", input, "-t", "10", "-vf", &format!("scale={W}:{h}"), "-pix_fmt", "gray", "-f", "rawvideo", "-"]).stdout(Stdio::piped()))?;
    let mut r = child.stdout.take().unwrap();
    let shift = |a: &[u8], ya: usize, b: &[u8], yb: usize| {
        let e: Vec<i32> = (-60i32..=60).map(|d| (60..W - 60).map(|x| (b[yb * W + x] as i32 - a[ya * W + (x as i32 - d) as usize] as i32).abs()).sum()).collect();
        let i = (0..e.len()).min_by_key(|&i| e[i]).unwrap();
        let mut v = i as f32 - 60.0;
        if i > 0 && i < 120 { let q = e[i - 1] - 2 * e[i] + e[i + 1]; if q > 0 { v += 0.5 * (e[i - 1] - e[i + 1]) as f32 / q as f32; } }
        v
    };
    let (mut prev, mut cur) = (vec![0u8; W * h], vec![0u8; W * h]);
    let mut s: Vec<(f32, f32)> = Vec::new();
    let mut first = true;
    while fill(&mut r, &mut cur) {
        if !first {
            let v = shift(&prev, h / 2, &cur, h / 2);
            if v.abs() > 2.0 && v.abs() < 55.0 { s.push((v, shift(&cur, h / 5, &cur, h * 4 / 5) / 0.6)); }
        }
        first = false;
        std::mem::swap(&mut prev, &mut cur);
    }
    let _ = child.wait();
    if s.len() < 10 { return Err("Gerakan kurang terbaca, rekam ulang".into()); }
    let n = s.len() as f32;
    let (mv, ms) = (s.iter().map(|q| q.0).sum::<f32>() / n, s.iter().map(|q| q.1).sum::<f32>() / n);
    let (num, den) = s.iter().fold((0.0, 0.0), |(x, y), q| (x + (q.0 - mv) * (q.1 - ms), y + (q.0 - mv) * (q.0 - mv)));
    if den / n < 9.0 { return Err("Gerakkan kamera ke kanan DAN kiri".into()); }
    Ok((num / den).clamp(-1.0, 1.0))
}

pub fn pattern(path: &str) -> Result<(), String> {
    let (w, h) = (1920usize, 1080usize);
    let widths = [60, 110, 40, 150, 80, 45, 130, 70, 95, 55];
    let mut row = vec![255u8; w];
    let (mut x, mut i) = (30, 0);
    while x < w { let b = widths[i % 10]; row[x..(x + b).min(w)].fill(0); x += b + widths[(i * 3 + 4) % 10]; i += 1; }
    let mut c = spawn(cmd("ffmpeg").args(["-y", "-f", "rawvideo", "-pix_fmt", "gray", "-s", "1920x1080", "-i", "-", "-frames:v", "1", path]).stdin(Stdio::piped()))?;
    let mut o = c.stdin.take().unwrap();
    for _ in 0..h { o.write_all(&row).map_err(|e| e.to_string())?; }
    drop(o);
    c.wait().map_err(|e| e.to_string())?;
    Ok(())
}
