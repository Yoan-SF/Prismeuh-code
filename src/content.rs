//! Contenu d'une instance : mods, mondes, journal.
use crate::prism::{is_jar, mtime};
use fastnbt::Value;
use image::RgbaImage;
use rayon::prelude::*;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- mods

#[derive(Clone, Default)]
pub struct Mod {
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    pub about: String,
    pub enabled: bool,
    pub icon: Option<RgbaImage>,
}

type Zip = zip::ZipArchive<std::io::BufReader<fs::File>>;

fn entry(z: &mut Zip, name: &str, max: u64) -> Option<Vec<u8>> {
    let f = z.by_name(name.trim_start_matches('/')).ok()?;
    let mut v = Vec::new();
    f.take(max).read_to_end(&mut v).ok()?;
    Some(v)
}

/// Beaucoup de fabric.mod.json ont de vrais retours à la ligne dans les chaînes, ce que serde refuse.
fn lenient_json(b: Vec<u8>) -> Option<serde_json::Value> {
    let b: Vec<u8> = b.into_iter().map(|c| if c < 0x20 { b' ' } else { c }).collect();
    serde_json::from_slice(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b)).ok()
}

/// Texte d'un composant Minecraft, sans les codes couleur.
fn plain(v: &serde_json::Value) -> String {
    let t = match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().map(plain).collect(),
        o => o["text"].as_str().unwrap_or("").to_string() + &o["extra"].as_array().into_iter().flatten().map(plain).collect::<String>(),
    };
    let mut out = String::new();
    let mut c = t.chars();
    while let Some(x) = c.next() {
        if x == '§' { c.next(); } else { out.push(x); }
    }
    out
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(180).collect()
}

fn read_mod(path: &Path) -> Mod {
    let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut m = Mod { path: path.into(), enabled: !file.ends_with(".disabled"), ..Default::default() };
    let stem = if path.is_dir() { file.clone() } else { file.trim_end_matches(".disabled").rsplit_once('.').map_or(file.as_str(), |x| x.0).to_string() };
    let mut icon: Option<String> = None;
    if let Some(mut z) = fs::File::open(path).ok().and_then(|f| Zip::new(std::io::BufReader::new(f)).ok()) {
        for toml_path in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
            let Some(t) = entry(&mut z, toml_path, 1 << 20).and_then(|b| String::from_utf8_lossy(&b).parse::<toml::Table>().ok()) else { continue };
            let Some(info) = t.get("mods").and_then(|v| v.as_array()).and_then(|a| a.first()) else { continue };
            let s = |k: &str| info.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            m.name = s("displayName");
            m.version = s("version");
            m.about = one_line(&s("description"));
            icon = info.get("logoFile").or(t.get("logoFile")).and_then(|v| v.as_str()).map(Into::into);
            break;
        }
        if m.version.contains("${") {
            m.version = entry(&mut z, "META-INF/MANIFEST.MF", 1 << 20)
                .and_then(|b| {
                    String::from_utf8_lossy(&b).lines().find_map(|l| l.strip_prefix("Implementation-Version:").map(|v| v.trim().to_string()))
                })
                .unwrap_or_default();
        }
        if m.name.is_empty() {
            if let Some(j) = entry(&mut z, "fabric.mod.json", 1 << 20).and_then(lenient_json) {
                m.name = j["name"].as_str().or(j["id"].as_str()).unwrap_or("").into();
                m.version = j["version"].as_str().unwrap_or("").into();
                m.about = one_line(j["description"].as_str().unwrap_or(""));
                icon = j["icon"].as_str().or_else(|| j["icon"].as_object()?.values().last()?.as_str()).map(Into::into);
            } else if let Some(j) = entry(&mut z, "quilt.mod.json", 1 << 20).and_then(lenient_json) {
                let q = &j["quilt_loader"];
                m.name = q["metadata"]["name"].as_str().or(q["id"].as_str()).unwrap_or("").into();
                m.version = q["version"].as_str().unwrap_or("").into();
                m.about = one_line(q["metadata"]["description"].as_str().unwrap_or(""));
                icon = q["metadata"]["icon"].as_str().map(Into::into);
            } else if let Some(j) = entry(&mut z, "mcmod.info", 1 << 20).and_then(lenient_json) {
                let i = if j.is_array() { &j[0] } else { &j["modList"][0] };
                m.name = i["name"].as_str().unwrap_or("").into();
                m.version = i["version"].as_str().unwrap_or("").into();
                m.about = one_line(i["description"].as_str().unwrap_or(""));
                icon = i["logoFile"].as_str().filter(|s| !s.is_empty()).map(Into::into);
            }
        }
        if m.name.is_empty() {
            if let Some(j) = entry(&mut z, "pack.mcmeta", 1 << 20).and_then(lenient_json) {
                m.about = one_line(&plain(&j["pack"]["description"]));
                icon = Some("pack.png".into());
            }
        }
        m.icon = icon
            .and_then(|i| entry(&mut z, &i, 4 << 20))
            .and_then(|b| decode_limited(&b))
            // les logos en bandeau sont illisibles en 32 px
            .filter(|i| i.width() < i.height() * 2 && i.height() < i.width() * 2)
            .map(|i| if i.width().max(i.height()) > 72 { i.thumbnail(72, 72) } else { i }.to_rgba8());
    }
    if m.name.trim().is_empty() {
        m.name = stem;
    }
    if m.version.contains("${") {
        m.version.clear();
    }
    m
}

fn decode_limited(b: &[u8]) -> Option<image::DynamicImage> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?;
    let mut l = image::Limits::default();
    l.max_image_width = Some(4096);
    l.max_image_height = Some(4096);
    l.max_alloc = Some(96 << 20);
    r.limits(l);
    r.decode().ok()
}

/// Dossier de chaque type de contenu : mods, textures, shaders.
pub const FOLDERS: [&str; 3] = ["mods", "resourcepacks", "shaderpacks"];

pub fn items(game: &Path, kind: usize) -> Vec<Mod> {
    let files: Vec<PathBuf> = fs::read_dir(game.join(FOLDERS[kind]))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| is_jar(&n.to_string_lossy())) || (kind > 0 && p.is_dir()))
        .collect();
    let mut v: Vec<Mod> = files.par_iter().map(|p| read_mod(p)).collect();
    v.sort_by_key(|m| m.name.to_lowercase());
    v
}

/// Renvoie le nouveau chemin. Même convention que Prism : suffixe `.disabled`.
pub fn toggle_mod(path: &Path) -> std::io::Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let new = path.with_file_name(match name.strip_suffix(".disabled") {
        Some(n) => n.to_string(),
        None => format!("{name}.disabled"),
    });
    if new.exists() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(path, &new)?;
    Ok(new)
}

// ---------------------------------------------------------------- mondes

#[derive(Clone, Default)]
pub struct World {
    pub folder: String,
    pub path: PathBuf,
    pub name: String,
    pub mode: String,
    pub last_ms: i64,
    pub icon: Option<RgbaImage>,
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Byte(x) => Some(*x as i64),
        Value::Short(x) => Some(*x as i64),
        Value::Int(x) => Some(*x as i64),
        Value::Long(x) => Some(*x),
        _ => None,
    }
}

fn read_world(dir: &Path) -> Option<World> {
    let level = dir.join("level.dat");
    let raw = fs::read(&level).ok()?;
    let folder = dir.file_name()?.to_string_lossy().into_owned();
    let mut w = World { name: folder.clone(), folder, path: dir.into(), last_ms: mtime(&level) as i64 * 1000, ..Default::default() };
    let mut nbt = Vec::new();
    if flate2::read::GzDecoder::new(&raw[..]).take(64 << 20).read_to_end(&mut nbt).is_ok() {
        if let Ok(Value::Compound(root)) = fastnbt::from_bytes::<Value>(&nbt) {
            if let Some(Value::Compound(d)) = root.get("Data") {
                if let Some(Value::String(n)) = d.get("LevelName") {
                    w.name = n.clone();
                }
                if let Some(t) = int(d.get("LastPlayed")).filter(|t| *t > 0) {
                    w.last_ms = t;
                }
                w.mode = match (int(d.get("hardcore")), int(d.get("GameType"))) {
                    (Some(1), _) => "Hardcore",
                    (_, Some(0)) => "Survie",
                    (_, Some(1)) => "Créatif",
                    (_, Some(2)) => "Aventure",
                    (_, Some(3)) => "Spectateur",
                    _ => "",
                }
                .into();
            }
        }
    }
    w.icon = fs::read(dir.join("icon.png")).ok().and_then(|b| decode_limited(&b)).map(|i| i.to_rgba8());
    Some(w)
}

pub fn worlds(game: &Path) -> Vec<World> {
    let mut v: Vec<World> =
        fs::read_dir(game.join("saves")).into_iter().flatten().flatten().filter_map(|e| read_world(&e.path())).collect();
    v.sort_by_key(|w| -w.last_ms);
    v
}

// ---------------------------------------------------------------- journal

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Level {
    Info = 0,
    Warn = 1,
    Error = 2,
}

pub fn log_path(game: &Path) -> PathBuf {
    game.join("logs").join("latest.log")
}

fn level_of(l: &str) -> Option<Level> {
    if !l.starts_with('[') {
        return None;
    }
    let head: String = l.chars().take(120).collect();
    if head.contains("/ERROR]") || head.contains("/FATAL]") {
        Some(Level::Error)
    } else if head.contains("/WARN]") {
        Some(Level::Warn)
    } else {
        Some(Level::Info)
    }
}

pub fn parse_log(text: &str, max: usize) -> Vec<(Level, String)> {
    let mut cur = Level::Info;
    let mut v: Vec<(Level, String)> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            // une stack trace garde le niveau de la ligne qui l'a déclenchée
            cur = level_of(l).unwrap_or(cur);
            (cur, l.replace('\t', "    ").chars().take(600).collect())
        })
        .collect();
    if v.len() > max {
        v.drain(..v.len() - max);
    }
    v
}

pub fn read_log(game: &Path) -> Vec<(Level, String)> {
    const TAIL: u64 = 3 << 20;
    let Ok(mut f) = fs::File::open(log_path(game)) else { return vec![] };
    let len = f.metadata().map_or(0, |m| m.len());
    if len > TAIL {
        let _ = f.seek(SeekFrom::Start(len - TAIL));
    }
    let mut b = Vec::new();
    let _ = f.take(TAIL).read_to_end(&mut b);
    parse_log(&String::from_utf8_lossy(&b), 8000)
}

/// Rapport de crash écrit après `since` (secondes unix).
pub fn crash_since(game: &Path, since: u64) -> Option<PathBuf> {
    fs::read_dir(game.join("crash-reports"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt") && mtime(p) >= since)
        .max_by_key(|p| mtime(p))
}

/// Zippe un monde dans `backups`, comme le fait Minecraft.
pub fn backup_world(w: &World, game: &Path, stamp: &str) -> Result<PathBuf, String> {
    let dir = game.join("backups");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out = dir.join(format!("{stamp}_{}.zip", w.folder));
    let r = zip_dir(&w.path, &w.folder, &out);
    if r.is_err() {
        let _ = fs::remove_file(&out);
    }
    r.map(|_| out)
}

fn zip_dir(src: &Path, prefix: &str, out: &Path) -> Result<(), String> {
    let mut z = zip::ZipWriter::new(std::io::BufWriter::new(fs::File::create(out).map_err(|e| e.to_string())?));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    let mut todo = vec![(src.to_path_buf(), prefix.to_string())];
    while let Some((d, p)) = todo.pop() {
        for e in fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
            let n = format!("{p}/{}", e.file_name().to_string_lossy());
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                todo.push((e.path(), n));
            } else if t.is_file() && e.file_name() != "session.lock" {
                z.start_file(n, o).map_err(|e| e.to_string())?;
                std::io::copy(&mut fs::File::open(e.path()).map_err(|e| e.to_string())?, &mut z).map_err(|e| e.to_string())?;
            }
        }
    }
    z.finish().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stack_traces_inherit_level() {
        let t = "[12:00:00] [main/INFO]: ok\n[12:00:01] [Render thread/ERROR]: boum\njava.lang.X: y\n\tat a.b(C.java:1)\n[12:00:02] [main/WARN]: hm\n";
        let l: Vec<Level> = parse_log(t, 99).into_iter().map(|x| x.0).collect();
        assert_eq!(l, [Level::Info, Level::Error, Level::Error, Level::Error, Level::Warn]);
        assert_eq!(parse_log(t, 2).len(), 2);
    }
}
