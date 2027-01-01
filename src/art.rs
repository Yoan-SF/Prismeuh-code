//! Images : fonds, vignettes, couleurs, et paysages générés quand il n'y a pas de capture.
use crate::prism::mtime;
use image::{imageops, DynamicImage, Rgb, RgbImage};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default)]
pub struct Palette {
    pub base: [u8; 3],
    pub accent: [u8; 3],
    pub ink: [u8; 3],
    pub text: [u8; 3],
}

pub struct Hero {
    pub sharp: RgbImage,
    pub blur: RgbImage,
    pub palette: Palette,
}

fn hash(x: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}

fn cache_dir() -> Option<PathBuf> {
    let d = crate::prism::local_dir().join("images");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

/// Image réduite (jamais agrandie) pour couvrir w×h, gardée en cache disque.
pub fn load_scaled(src: &Path, w: u32, h: u32) -> Option<RgbImage> {
    let cached = cache_dir().map(|d| d.join(format!("{:016x}.jpg", hash((src, mtime(src), w, h, 2)))));
    if let Some(i) = cached.as_ref().and_then(|c| image::open(c).ok()) {
        return Some(i.to_rgb8());
    }
    let img = image::ImageReader::open(src).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let k = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let img = if k < 1.0 {
        let (nw, nh) = ((img.width() as f32 * k).ceil() as u32, (img.height() as f32 * k).ceil() as u32);
        DynamicImage::ImageRgb8(imageops::thumbnail(&img.to_rgb8(), nw.max(1), nh.max(1)))
    } else {
        img
    };
    let rgb = img.to_rgb8();
    if let Some(c) = cached {
        let mut out = Vec::new();
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&rgb).is_ok() {
            let _ = crate::prism::write_atomic(&c, &out);
        }
    }
    Some(rgb)
}

/// Vide les vignettes inutilisées depuis longtemps.
pub fn prune_cache() {
    let Some(rd) = cache_dir().and_then(|d| std::fs::read_dir(d).ok()) else { return };
    let mut files: Vec<_> = rd.flatten().map(|e| (mtime(&e.path()), e.path())).collect();
    files.sort_by(|a, b| b.cmp(a));
    for (_, p) in files.into_iter().skip(1500) {
        let _ = std::fs::remove_file(p);
    }
}

pub fn hero(src: Option<&Path>, name: &str) -> Hero {
    let sharp = src.and_then(|p| load_scaled(p, 1920, 1080)).unwrap_or_else(|| landscape(name));
    let small = imageops::thumbnail(&sharp, 320, 180);
    let palette = palette(&small);
    Hero { blur: imageops::blur(&small, 9.0), palette, sharp }
}

pub fn tile(src: Option<&Path>, name: &str) -> RgbImage {
    src.and_then(|p| load_scaled(p, 480, 270)).unwrap_or_else(|| imageops::thumbnail(&landscape(name), 480, 270))
}

// ---------------------------------------------------------------- couleur (OKLCH)

fn lin(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn oklab(p: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = p.map(lin);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn oklch(l: f32, mut c: f32, h: f32) -> [u8; 3] {
    loop {
        let (a, b) = (c * h.cos(), c * h.sin());
        let q = [l + 0.396_337_78 * a + 0.215_803_76 * b, l - 0.105_561_346 * a - 0.063_854_17 * b, l - 0.089_484_18 * a - 1.291_485_5 * b]
            .map(|x| x * x * x);
        let rgb = [
            4.076_741_7 * q[0] - 3.307_711_6 * q[1] + 0.230_969_94 * q[2],
            -1.268_438 * q[0] + 2.609_757_4 * q[1] - 0.341_319_4 * q[2],
            -0.004_196_086_3 * q[0] - 0.703_418_6 * q[1] + 1.707_614_7 * q[2],
        ];
        // hors gamut : on désature au lieu d'écrêter, pour garder la teinte
        if c < 0.004 || rgb.iter().all(|v| (-0.001..=1.001).contains(v)) {
            return rgb.map(|v| {
                let v = v.clamp(0.0, 1.0);
                ((if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0).round() as u8
            });
        }
        c *= 0.94;
    }
}

pub fn palette(img: &RgbImage) -> Palette {
    const N: usize = 24;
    let mut bins = [(0f32, 0f32, 0f32); N];
    for p in img.pixels().step_by(5) {
        let [l, a, b] = oklab(p.0);
        let c = a.hypot(b);
        let w = c * c * (1.0 - (l - 0.65).abs()).max(0.0);
        let i = ((b.atan2(a) / std::f32::consts::TAU + 1.0).fract() * N as f32) as usize % N;
        bins[i].0 += w;
        bins[i].1 += a * w;
        bins[i].2 += b * w;
    }
    let win = |i: usize| -> (f32, f32, f32) {
        [N - 1, 0, 1].iter().fold((0.0, 0.0, 0.0), |s, d| {
            let b = bins[(i + d) % N];
            (s.0 + b.0, s.1 + b.1, s.2 + b.2)
        })
    };
    let best = (0..N).max_by(|a, b| win(*a).0.total_cmp(&win(*b).0)).unwrap_or(0);
    let (w, a, b) = win(best);
    let (h, c) = if w > 1e-4 { (b.atan2(a), (a / w).hypot(b / w)) } else { (4.2, 0.0) };
    // Le fond prend une teinte seconde (celle des zones sombres) pour ne pas faire monochrome.
    let (mut sa, mut sb) = (0.0, 0.0);
    for p in img.pixels().step_by(7) {
        let [l, a, b] = oklab(p.0);
        let w = (0.75 - l).max(0.0);
        sa += a * w;
        sb += b * w;
    }
    let bh = if sa.hypot(sb) > 1e-3 { sb.atan2(sa) } else { h };
    Palette {
        base: oklch(0.185, 0.035, bh),
        accent: oklch(0.83, (c * 1.5).clamp(0.03, 0.17), h),
        ink: oklch(0.20, 0.045, h),
        text: oklch(0.965, 0.012, h),
    }
}

// ---------------------------------------------------------------- paysages générés

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
}

struct Scene {
    sky: [[u8; 3]; 3],
    sun: [u8; 3],
    far: [u8; 3],
    near: [u8; 3],
    grass: [u8; 3],
    leaf: [u8; 3],
    water: Option<[u8; 3]>,
    stars: bool,
}

const SCENES: [Scene; 7] = [
    // océan au lever du jour
    Scene { sky: [[38, 78, 122], [122, 164, 184], [250, 205, 158]], sun: [255, 240, 205], far: [126, 160, 178], near: [25, 58, 66], grass: [70, 122, 92], leaf: [44, 96, 82], water: Some([42, 122, 142]), stars: false },
    // forêt, plein jour
    Scene { sky: [[72, 134, 196], [142, 190, 220], [214, 230, 222]], sun: [255, 252, 228], far: [146, 184, 196], near: [52, 48, 38], grass: [98, 146, 62], leaf: [56, 104, 48], water: None, stars: false },
    // nether
    Scene { sky: [[42, 10, 16], [104, 22, 20], [226, 92, 34]], sun: [255, 176, 66], far: [128, 38, 30], near: [38, 12, 16], grass: [146, 34, 34], leaf: [188, 58, 32], water: Some([244, 126, 32]), stars: false },
    // end
    Scene { sky: [[12, 8, 24], [36, 22, 58], [82, 58, 104]], sun: [226, 206, 244], far: [84, 66, 108], near: [58, 54, 46], grass: [214, 214, 158], leaf: [138, 92, 146], water: None, stars: true },
    // neige au crépuscule
    Scene { sky: [[42, 50, 96], [128, 112, 158], [244, 180, 176]], sun: [255, 226, 206], far: [148, 138, 176], near: [48, 54, 84], grass: [228, 232, 244], leaf: [58, 88, 98], water: None, stars: true },
    // mesa
    Scene { sky: [[52, 118, 150], [168, 192, 180], [246, 214, 158]], sun: [255, 244, 214], far: [206, 154, 120], near: [104, 44, 28], grass: [198, 104, 54], leaf: [112, 122, 62], water: None, stars: false },
    // nuit bleue
    Scene { sky: [[8, 16, 40], [22, 46, 82], [62, 108, 132]], sun: [232, 240, 250], far: [38, 72, 98], near: [10, 22, 34], grass: [38, 84, 78], leaf: [22, 58, 58], water: Some([24, 66, 98]), stars: true },
];

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

pub fn landscape(name: &str) -> RgbImage {
    const W: i32 = 240;
    const H: i32 = 135;
    let n = name.to_lowercase();
    let has = |k: &[&str]| k.iter().any(|k| n.contains(k));
    let seed = n.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    let s = &SCENES[if has(&["ocean", "océan", "sea", "water", "île", "island"]) {
        0
    } else if has(&["nether", "hell", "fire", "lava"]) {
        2
    } else if has(&["end", "ender", "void", "sky", "magi"]) {
        3
    } else if has(&["snow", "neige", "ice", "winter", "north"]) {
        4
    } else {
        (seed >> 7) as usize % SCENES.len()
    }];
    let mut r = Rng(seed);
    let mut img = RgbImage::new(W as u32, H as u32);
    let horizon = 80;
    let mut put = |x: i32, y: i32, c: [u8; 3]| {
        if (0..W).contains(&x) && (0..H).contains(&y) {
            img.put_pixel(x as u32, y as u32, Rgb(c));
        }
    };
    let sky = |y: i32| {
        let t = y as f32 / horizon as f32;
        if t < 0.55 { mix(s.sky[0], s.sky[1], t / 0.55) } else { mix(s.sky[1], s.sky[2], (t - 0.55) / 0.45) }
    };
    for y in 0..H {
        for x in 0..W {
            put(x, y, sky(y / 3 * 3));
        }
    }
    if s.stars {
        for _ in 0..110 {
            let (x, y) = ((r.next() * W as f32) as i32, (r.next() * 50.0) as i32);
            put(x, y, mix(sky(y), s.sun, 0.25 + r.next() * 0.6));
        }
    }
    // soleil carré, évidemment
    let (sx, sy, sz) = (130 + (r.next() * 70.0) as i32, 22 + (r.next() * 26.0) as i32, 13);
    for (grow, a) in [(9, 0.10), (5, 0.16), (2, 0.28), (0, 1.0)] {
        for y in sy - grow..sy + sz + grow {
            for x in sx - grow..sx + sz + grow {
                put(x, y, mix(sky(y), s.sun, a));
            }
        }
    }
    for _ in 0..7 {
        let (cx, cy, cw) = ((r.next() * 250.0) as i32 - 20, 8 + (r.next() * 38.0) as i32, 14 + (r.next() * 32.0) as i32);
        for row in 0..2 + (r.next() * 2.0) as i32 {
            let (a, b) = ((r.next() * 9.0) as i32, (r.next() * 9.0) as i32);
            for x in cx + a..cx + cw - b {
                put(x, cy + row * 2, mix(sky(cy), s.sun, 0.42));
                put(x, cy + row * 2 + 1, mix(sky(cy), s.sun, 0.30));
            }
        }
    }
    const LAYERS: i32 = 5;
    for l in 0..LAYERS {
        let t = l as f32 / (LAYERS - 1) as f32;
        let step = 2 + l; // blocs plus gros en se rapprochant
        let base = horizon as f32 - 14.0 + t * 46.0;
        let amp = 20.0 - t * 5.0;
        let ph: Vec<f32> = (0..4).map(|_| r.next() * std::f32::consts::TAU).collect();
        let height = |c: i32| {
            let x = (c * step) as f32 / W as f32;
            let v = (x * 5.0 + ph[0]).sin() * 0.55 + (x * 11.0 + ph[1]).sin() * 0.28 + (x * 23.0 + ph[2]).sin() * 0.13 + (x * 41.0 + ph[3]).sin() * 0.06;
            ((base - v * amp) / step as f32).round() as i32 * step
        };
        if let (Some(w), 3) = (s.water, l) {
            for y in 92..H {
                for x in 0..W {
                    let k = (y - 92) as f32 / 43.0;
                    let mut c = mix(mix(s.sky[2], w, 0.55 + k * 0.8), s.near, k * 0.35);
                    if (x - sx - 6).abs() < 5 + (y - 92) / 3 && (x / 3 + y * 7 / 2) % 5 < 2 {
                        c = mix(c, s.sun, 0.5 - k * 0.35);
                    } else if (x / 4 * 5 + y * 3) % 23 == 0 {
                        c = mix(c, s.sky[2], 0.22);
                    }
                    put(x, y, c);
                }
            }
        }
        let haze = (1.0 - t).powf(0.8) * 0.88;
        for c in 0..=W / step {
            let top = height(c);
            for y in top..H {
                let d = (y - top) / step;
                let jitter = ((hash((c, y / step, l)) % 100) as f32 / 100.0 - 0.5) * 0.16;
                let col = if d == 0 { s.grass } else { mix(mix(s.grass, s.near, 0.75), s.near, d as f32 / 6.0) };
                let col = mix(col, if jitter > 0.0 { [255; 3] } else { [0; 3] }, jitter.abs());
                for x in c * step..(c + 1) * step {
                    put(x, y, mix(col, s.far, haze));
                }
            }
            if l >= 1 && r.next() < 0.13 {
                let trunk = 2 + (r.next() * 2.0) as i32;
                let b = step.min(4);
                let cx = c * step;
                for ty in 1..=trunk {
                    for y in 0..b {
                        for x in 0..b {
                            put(cx + x, top - ty * b + y, mix(mix(s.near, [0; 3], 0.2), s.far, haze));
                        }
                    }
                }
                for (row, w) in [(0, 2), (1, 2), (2, 1)] {
                    for bx in -w..=w {
                        let shade = (hash((bx, row, c)) % 100) as f32 / 100.0 * 0.22;
                        for y in 0..b {
                            for x in 0..b {
                                put(cx + bx * b + x, top - (trunk + row) * b + y, mix(mix(s.leaf, [0; 3], shade), s.far, haze));
                            }
                        }
                    }
                }
            }
        }
    }
    imageops::resize(&img, W as u32 * 8, H as u32 * 8, imageops::FilterType::Nearest)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lum(c: [u8; 3]) -> f32 {
        let [r, g, b] = c.map(lin);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    #[test]
    fn palettes_stay_readable() {
        let flat = |c: [u8; 3]| RgbImage::from_pixel(64, 36, Rgb(c));
        let mut imgs: Vec<RgbImage> = ["ocean", "nether", "end", "snow", "a", "b", "c", "d"].iter().map(|n| landscape(n)).collect();
        imgs.extend([flat([0; 3]), flat([255; 3]), flat([255, 0, 0]), flat([0, 0, 255])]);
        for i in &imgs {
            let p = palette(i);
            let cr = |a, b| (lum(a) + 0.05) / (lum(b) + 0.05);
            assert!(cr(p.text, p.base) > 12.0, "{p:?}");
            assert!(cr(p.accent, p.ink) > 7.0, "{p:?}");
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "écrit des paysages de démo dans $PRISME_DEMO_OUT"]
fn dump_landscapes() {
    let out = PathBuf::from(std::env::var("PRISME_DEMO_OUT").unwrap());
    for n in ["ocean 1", "ocean 2", "ocean 3", "nether", "end", "snow", "foret", "mesa", "nuit", "x1", "x2", "x3"] {
        landscape(n).save(out.join(format!("{n}.png"))).unwrap();
    }
}
