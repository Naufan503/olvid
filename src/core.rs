use rayon::prelude::*;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};

pub const W: usize = 480;
const GX: usize = 8;
const GY: usize = 10;
pub const B: usize = 8;
pub type Bands = [[f32; 2]; B];
pub type Zooms = Vec<(usize, usize)>;

#[derive(Clone)]
pub struct Analysis { pub distort: Vec<[f32; 2]>, pub bands: Vec<Bands>, pub path: Vec<[f32; 3 + 1]>, pub w: usize, pub h: usize, pub fps: String }

#[derive(Clone)]
pub struct Settings {
    pub on: [bool; 4], pub smooth: [usize; 4], // X, Y, rotasi, skala
    pub mode: usize, pub max_crop: f32, pub noise: [f32; 3], pub jelly: f32, pub keep_zoom: bool,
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

fn motion(a: &[u8], b: &[u8], h: usize) -> ([f32; 4], Bands, [f32; 2]) {
    let found: Vec<[f32; 4]> = (0..GX * GY).into_par_iter().filter_map(|n| {
        let (x, y) = ((W * (n % GX + 1) / (GX + 1)) as i32, (h * (n / GX + 1) / (GY + 1)) as i32);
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
        for dy in (-32..=32).step_by(2) { for dx in (-32..=32).step_by(2) { let e = sad(dx, dy); if e < best.0 { best = (e, dx, dy); } } }
        let (cx, cy) = (best.1, best.2);
        for dy in cy - 1..=cy + 1 { for dx in cx - 1..=cx + 1 { let e = sad(dx, dy); if e < best.0 { best = (e, dx, dy); } } }
        let (be, bx, by) = best;
        let sub = |l: i32, r: i32| { let q = l - 2 * be + r; if q > 0 { (0.5 * (l - r) as f32 / q as f32).clamp(-0.5, 0.5) } else { 0.0 } };
        Some([x as f32 - W as f32 / 2.0, y as f32 - h as f32 / 2.0,
              bx as f32 + sub(sad(bx - 1, by), sad(bx + 1, by)), by as f32 + sub(sad(bx, by - 1), sad(bx, by + 1))])
    }).collect();
    let mut p = found.clone();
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
    // distorsi rolling shutter: kemiringan & regangan vertikal (tidak terpengaruh rotasi/zoom)
    let distort = match (fit(&p, |q| [1.0, q[0], q[1]], 2), fit(&p, |q| [1.0, q[0], q[1]], 3)) {
        (Some(u), Some(v)) => [u[2] + v[1], v[2] - u[1]],
        _ => [0.0; 2],
    };
    // wobble: lengkungan halus (kuadrat & kubik) dari sisa gerakan, tidak bisa membuat tepi zig-zag
    let (sc, r) = (t[3].exp() * t[2].cos() - 1.0, t[3].exp() * t[2].sin());
    let res: Vec<[f32; 4]> = p.iter().map(|q| [q[0], q[1] / h as f32,
        q[2] - (t[0] + sc * q[0] - r * q[1]), q[3] - (t[1] + r * q[0] + sc * q[1])]).collect();
    let curve: [Option<[f32; 4]>; 2] = std::array::from_fn(|k| fit4(&res, 2 + k));
    let bands = std::array::from_fn(|b| std::array::from_fn(|k| {
        let y = (b + 1) as f32 / 9.0 - 0.5;
        match curve[k] { Some(c) if res.len() >= 20 => (c[2] * (y * y - 1.0 / 12.0) + c[3] * (y * y * y - 0.15 * y)).clamp(-3.0, 3.0), _ => 0.0 }
    }));
    (t, bands, distort)
}

/// kuadrat terkecil dengan N suku
fn solve<const N: usize>(p: &[[f32; 4]], basis: impl Fn(&[f32; 4]) -> [f32; N], col: usize) -> Option<[f32; N]> {
    let mut a = [[0.0f64; N]; N];
    let mut b = [0.0f64; N];
    for q in p {
        let x = basis(q);
        for i in 0..N { b[i] += x[i] as f64 * q[col] as f64; for j in 0..N { a[i][j] += x[i] as f64 * x[j] as f64; } }
    }
    for i in 0..N {
        if a[i][i].abs() < 1e-9 { return None; }
        for r in i + 1..N {
            let f = a[r][i] / a[i][i];
            for c in i..N { a[r][c] -= f * a[i][c]; }
            b[r] -= f * b[i];
        }
    }
    let mut x = [0.0f64; N];
    for i in (0..N).rev() { x[i] = (b[i] - (i + 1..N).map(|j| a[i][j] * x[j]).sum::<f64>()) / a[i][i]; }
    Some(x.map(|v| v as f32))
}
fn fit(p: &[[f32; 4]], basis: impl Fn(&[f32; 4]) -> [f32; 3], col: usize) -> Option<[f32; 3]> {
    if p.len() < 8 { None } else { solve(p, basis, col) }
}
fn fit4(p: &[[f32; 4]], col: usize) -> Option<[f32; 4]> {
    solve(p, |q| { let y = q[1]; [1.0, y, y * y - 1.0 / 12.0, y * y * y - 0.15 * y] }, col)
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
    let mut bands: Vec<Bands> = Vec::new();
    let mut distort: Vec<[f32; 2]> = Vec::new();
    while fill(&mut r, &mut cur) {
        let (next, band, dist) = match (path.last(), bands.last()) {
            (Some(last), Some(lb)) => {
                let (m, d, e) = motion(&prev, &cur, gh);
                (std::array::from_fn(|k| last[k] + m[k]), std::array::from_fn(|i| [lb[i][0] + d[i][0], lb[i][1] + d[i][1]]), e)
            }
            _ => ([0.0; 4], [[0.0; 2]; B], [0.0; 2]),
        };
        bands.push(band);
        distort.push(dist);
        path.push(next);
        std::mem::swap(&mut prev, &mut cur);
        if path.len() % 10 == 0 { progress(format!("Analisis: {} frame", path.len())); }
    }
    let _ = child.wait();
    if path.is_empty() { return Err("Tidak ada frame".into()); }
    Ok(Analysis { distort, bands, path, w, h, fps: v[2].to_string() })
}

fn smooth(v: &[f32], rad: usize) -> Vec<f32> {
    let (n, rad) = (v.len() as isize, rad.max(1) as isize);
    (0..n).map(|f| {
        let (mut sum, mut tot) = (0.0, 0.0);
        for i in -rad..=rad {
            let g = (-4.5 * (i * i) as f32 / (rad * rad) as f32).exp();
            sum += v[(f + i).clamp(0, n - 1) as usize] * g; tot += g;
        }
        sum / tot
    }).collect()
}
fn fix(v: &[f32], rad: usize) -> Vec<f32> { smooth(v, rad).iter().zip(v).map(|(s, x)| s - x).collect() }

/// tandai bagian yang skalanya berubah terus ke satu arah
pub fn detect_zoom(a: &Analysis) -> Zooms {
    let rate: Vec<f32> = (0..a.path.len()).map(|f| if f == 0 { 0.0 } else { a.path[f][3] - a.path[f - 1][3] }).collect();
    let mut out = Zooms::new();
    let mut start = None;
    for (f, r) in smooth(&rate, 10).iter().chain([0.0].iter()).enumerate() {
        if r.abs() > 0.004 { start.get_or_insert(f); }
        else if let Some(s) = start.take() { if f - s >= 8 { out.push((s, f)); } }
    }
    out
}

#[derive(Clone)]
pub struct Corr { pub m: [f32; 4], pub band: Bands }

/// koreksi per frame untuk satu klip, dan zoom global
pub fn plan(a: &Analysis, g: &Seg, zooms: &Zooms) -> (Vec<Corr>, f32) {
    let s = &g.s;
    let path = &a.path[g.start..g.end];
    let n = path.len();
    let k_px = a.w as f32 / W as f32;
    // pisahkan zoom disengaja dari getaran skala
    let mut zp = vec![0.0f32; n];
    for i in 1..n {
        let f = g.start + i;
        let zooming = zooms.iter().any(|&(x, y)| f >= x && f < y);
        zp[i] = zp[i - 1] + if zooming { path[i][3] - path[i - 1][3] } else { 0.0 };
    }
    let col: [Vec<f32>; 4] = std::array::from_fn(|k| {
        if !s.on[k] { return vec![0.0; n]; }
        let v: Vec<f32> = (0..n).map(|i| path[i][k] - if k == 3 { zp[i] } else { 0.0 }).collect();
        let mut d = fix(&v, s.smooth[k]);
        if k == 3 && !s.keep_zoom { for (x, z) in d.iter_mut().zip(fix(&zp, 8)) { *x += z; } }
        d
    });
    let mut c: Vec<Corr> = (0..n).map(|i| Corr {
        m: [col[0][i] * k_px, col[1][i] * k_px, col[2][i], col[3][i].exp()],
        band: [[0.0; 2]; B],
    }).collect();
    for b in 0..B { for k in 0..2 {
        let v: Vec<f32> = a.bands[g.start..g.end].iter().map(|x| x[b][k]).collect();
        for (i, d) in fix(&v, 8).iter().enumerate() { c[i].band[b][k] = d * k_px * s.jelly; }
    }}
    let (hw, hh) = (a.w as f32 / 2.0, a.h as f32 / 2.0);
    let corners = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)];
    let mut zoom = 1.0f32;
    if s.mode == 0 {
        // kurangi koreksi hanya di sekitar hentakan besar, supaya seluruh klip tidak ikut di-crop dalam
        let limit = s.max_crop.max(1.0);
        let weaken = |m: [f32; 4], k: f32| [m[0] * k, m[1] * k, m[2] * k, 1.0 + (m[3] - 1.0) * k];
        let strength: Vec<f32> = c.iter().map(|x| {
            if need(x.m, hw, hh) <= limit { return 1.0; }
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..12 { let k = (lo + hi) / 2.0; if need(weaken(x.m, k), hw, hh) <= limit { lo = k } else { hi = k } }
            lo
        }).collect();
        let r = (fps(a) / 2.0) as usize;
        let low: Vec<f32> = (0..n).map(|i| strength[i.saturating_sub(r)..(i + r + 1).min(n)].iter().fold(1.0f32, |m, &v| m.min(v))).collect();
        for (x, k) in c.iter_mut().zip(smooth(&low, r)) { x.m = weaken(x.m, k); }
    }
    for x in &c {
        let m = x.m;
        let (sin, cos) = m[2].sin_cos();
        if s.mode == 0 {
            zoom = zoom.max(need(m, hw, hh));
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

/// zoom minimum supaya sudut layar tetap di dalam gambar
fn need(m: [f32; 4], hw: f32, hh: f32) -> f32 {
    let (sin, cos) = m[2].sin_cos();
    let inside = |z: f32| [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].iter().all(|&(x, y)| {
        let (u, v) = (x / z - m[0], y / z - m[1]);
        ((cos * u + sin * v) / m[3]).abs() <= hw + 0.5 && ((-sin * u + cos * v) / m[3]).abs() <= hh + 0.5
    });
    let (mut lo, mut hi) = (1.0, 2.0);
    for _ in 0..12 { let z = (lo + hi) / 2.0; if inside(z) { hi = z } else { lo = z } }
    hi
}

pub fn warp(src: &[u8], dst: &mut [u8], w: usize, h: usize, c: &Corr, px_scale: f32, zoom: f32, roll: [f32; 2]) {
    let m = [c.m[0] * px_scale, c.m[1] * px_scale, c.m[2], c.m[3]];
    let (sin, cos) = m[2].sin_cos();
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    dst.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        let oy = y as f32 + 0.5 - hh;
        let p = ((y as f32 / h as f32) * 9.0 - 1.0).clamp(0.0, (B - 1) as f32);
        let (i, t) = (p as usize, p.fract());
        let j = (i + 1).min(B - 1);
        let band: [f32; 2] = std::array::from_fn(|k| (c.band[i][k] + (c.band[j][k] - c.band[i][k]) * t) * px_scale);
        for (x, px) in row.chunks_mut(3).enumerate() {
            let u = (x as f32 + 0.5 - hw) / zoom - m[0] - band[0];
            let v = oy / zoom - m[1] - band[1];
            let sx = (cos * u + sin * v) / m[3] + hw - 0.5;
            let sy = (-sin * u + cos * v) / m[3] + hh - 0.5;
            // rolling shutter diterapkan di koordinat gambar sumber
            let dy = (sy + 0.5 - hh) / (1.0 - roll[1] * px_scale / h as f32);
            let sx = sx + roll[0] * px_scale * dy / h as f32;
            let sy = dy + hh - 0.5;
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
/// kecepatan kamera di tengah frame f (piksel analisis per frame)
fn velocity(a: &Analysis, f: usize) -> [f32; 2] {
    let (p, n) = (f.saturating_sub(1), (f + 1).min(a.path.len() - 1));
    let d = (n - p).max(1) as f32;
    [(a.path[n][0] - a.path[p][0]) / d, (a.path[n][1] - a.path[p][1]) / d]
}
/// pergeseran baris atas->bawah akibat rolling shutter, dalam piksel video asli
pub fn skew(a: &Analysis, f: usize, rs: f32) -> [f32; 2] {
    velocity(a, f).map(|v| v * a.w as f32 / W as f32 * rs)
}

/// taksir nilai rolling shutter langsung dari video yang sedang diedit
pub fn auto_rs(a: &Analysis) -> Result<f32, String> {
    let gh = ((W * a.h / a.w) & !1) as f32;
    let mut s: Vec<(f32, f32)> = Vec::new(); // (perubahan kecepatan / tinggi, distorsi)
    for f in 1..a.path.len() {
        let (v0, v1) = (velocity(a, f - 1), velocity(a, f));
        for k in 0..2 {
            let (x, y) = ((v1[k] - v0[k]) / gh, a.distort[f][k]);
            if x.abs() > 0.5 / gh && x.abs() < 20.0 / gh && y.abs() < 0.1 { s.push((x, y)); }
        }
    }
    let fail = || "Guncangan di video ini kurang untuk diukur, pakai kalibrasi pola".to_string();
    if s.len() < 30 { return Err(fail()); }
    // regresi tahan pencilan (bobot Huber)
    let (mut k, mut se) = (0.0f32, 1.0f32);
    for _ in 0..8 {
        let mut e: Vec<f32> = s.iter().map(|q| (q.1 - k * q.0).abs()).collect();
        e.sort_by(f32::total_cmp);
        let c = (2.0 * e[e.len() / 2]).max(1e-5);
        let w = |q: &(f32, f32)| (c / (q.1 - k * q.0).abs().max(c)).min(1.0);
        let (num, den) = s.iter().fold((0.0, 0.0), |(x, y), q| (x + w(q) * q.0 * q.1, y + w(q) * q.0 * q.0));
        let ss: f32 = s.iter().map(|q| w(q) * (q.1 - num / den * q.0).powi(2)).sum();
        se = (ss / (s.len() - 1) as f32 / den).sqrt();
        k = num / den;
    }
    if se > 0.12 || k.abs() > 1.2 { return Err(fail()); }
    Ok(k.clamp(-1.0, 1.0))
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
pub fn preview(input: &str, a: &Analysis, g: &Seg, zooms: &Zooms, at: usize, rs: f32, zoom100: bool) -> Result<(usize, usize, Vec<(Vec<u8>, Vec<u8>)>), String> {
    let (c, zoom) = plan(a, g, zooms);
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
        warp(&y, &mut z, a.w, a.h, &c[f - g.start], 1.0, zoom, skew(a, f, rs));
        out.push((small(&x), small(&z)));
    }
    for d in [&mut clean, &mut den] { let _ = d.kill(); let _ = d.wait(); }
    if out.is_empty() { return Err("Pratinjau gagal".into()); }
    Ok((pw, ph, out))
}

pub fn export(input: &str, output: &str, a: &Analysis, segs: &[Seg], zooms: &Zooms, rs: f32, encoder: &str, progress: impl Fn(String)) -> Result<(), String> {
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
        let (c, zoom) = plan(a, g, zooms);
        let mut dec = decoder(input, a, g.start, g.s.noise)?;
        let mut r = dec.stdout.take().unwrap();
        let mut next = 0.0f32; // posisi frame sumber berikutnya
        for n in 0..g.end - g.start {
            if !fill(&mut r, &mut src) { break; }
            if next < (n + 1) as f32 {
                warp(&src, &mut dst, a.w, a.h, &c[n], 1.0, zoom, skew(a, g.start + n, rs));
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
    let mut vel: Vec<f32> = Vec::new();
    let mut tilt: Vec<f32> = Vec::new();
    let mut first = true;
    while fill(&mut r, &mut cur) {
        if !first {
            vel.push(shift(&prev, h / 2, &cur, h / 2));
            tilt.push(shift(&cur, h / 5, &cur, h * 4 / 5) / 0.6);
        }
        first = false;
        std::mem::swap(&mut prev, &mut cur);
    }
    let _ = child.wait();
    let s: Vec<(f32, f32)> = (0..vel.len().saturating_sub(1)).filter_map(|i| {
        let (a, b) = (vel[i], vel[i + 1]);
        let v = (a + b) / 2.0;
        (v.abs() > 2.0 && a.abs() < 55.0 && b.abs() < 55.0).then_some((v, tilt[i]))
    }).collect();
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

/// salinan kecil seluruh video untuk preview instan
pub fn proxy(input: &str, a: &Analysis) -> Result<(usize, usize, Vec<Vec<u8>>), String> {
    let (w, h) = (480, (480 * a.h / a.w) & !1);
    let mut c = spawn(cmd("ffmpeg").args(["-i", input, "-vf", &format!("scale={w}:{h}"), "-fps_mode", "passthrough", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]).stdout(Stdio::piped()))?;
    let mut r = c.stdout.take().unwrap();
    let mut out = Vec::new();
    let mut buf = vec![0u8; w * h * 3];
    while out.len() < a.path.len() && fill(&mut r, &mut buf) { out.push(buf.clone()); }
    let _ = c.kill();
    let _ = c.wait();
    Ok((w, h, out))
}
