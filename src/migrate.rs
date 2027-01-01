//! Copie les instances d'autres launchers. Les originaux ne sont jamais modifiés.
use crate::net::{disk, Job, R};
use crate::packs::{free_dir, write_instance};
use crate::prism::{self, load_instance, Instance, Store};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum App {
    Prism,
    CurseForge,
    Modrinth,
}
impl App {
    pub fn name(self) -> &'static str {
        match self {
            App::Prism => "Prism",
            App::CurseForge => "CurseForge",
            App::Modrinth => "Modrinth",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Found {
    pub app: App,
    pub i: Instance,
    pub icon: Option<PathBuf>,
    pub size: u64,
    /// (type, projet, version) du modpack d'origine
    pub pack: Option<(String, String, String)>,
}

fn loader(name: &str) -> (&'static str, &'static str) {
    crate::packs::LOADERS.iter().find(|l| !l.2.is_empty() && l.2 == name).map_or(("", ""), |l| (l.0, l.1))
}

/// 2026-12-28T14:03:22.123Z → millisecondes unix
pub fn iso_ms(s: &str) -> i64 {
    let n: Vec<i64> = s.split(|c: char| !c.is_ascii_digit()).take(6).map(|x| x.parse().unwrap_or(0)).collect();
    let [y, m, d, h, mi, sec] = n[..] else { return 0 };
    if y < 1971 {
        return 0;
    }
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    (days * 86_400 + h * 3600 + mi * 60 + sec) * 1000
}

// ---------------------------------------------------------------- CurseForge

/// « neoforge-21.1.72 », « fabric-0.16.9-1.21.1 », « neoforge-1.20.1-47.1.106 »
pub fn curse_loader(name: &str, mc: &str) -> (&'static str, &'static str, String) {
    let (l, v) = name.split_once('-').unwrap_or((name, ""));
    let v = v.strip_prefix(&format!("{mc}-")).unwrap_or(v);
    let v = v.strip_suffix(&format!("-{mc}")).unwrap_or(v);
    let (n, uid) = loader(l);
    (n, uid, v.to_string())
}

fn curse_instance(dir: &Path) -> Option<Found> {
    let b = fs::read(dir.join("minecraftinstance.json")).ok()?;
    let t = String::from_utf8_lossy(&b);
    let v: Value = serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()?;
    let mc = v["gameVersion"].as_str().or(v["baseModLoader"]["minecraftVersion"].as_str())?.to_string();
    let (l, uid, ver) = v["baseModLoader"]["name"].as_str().map_or(("", "", String::new()), |n| curse_loader(n, &mc));
    let folder = dir.file_name()?.to_string_lossy().into_owned();
    let p = &v["installedModpack"];
    Some(Found {
        app: App::CurseForge,
        icon: v["profileImagePath"].as_str().map(PathBuf::from).filter(|p| p.is_file()),
        pack: p["addonID"].as_i64().map(|a| ("flame".into(), a.to_string(), p["installedFile"]["id"].as_i64().unwrap_or(0).to_string())),
        i: Instance {
            name: v["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(&folder).into(),
            id: folder,
            dir: dir.into(),
            game: dir.into(),
            mc,
            loader: l.into(),
            loader_uid: uid.into(),
            loader_ver: ver,
            last_ms: v["lastPlayed"].as_str().map_or(0, iso_ms),
            ram: (v["isMemoryOverride"].as_bool() == Some(true)).then(|| v["allocatedMemory"].as_u64().map(|m| m as u32)).flatten(),
            ..Default::default()
        },
        size: 0,
    })
}

// ---------------------------------------------------------------- Modrinth

fn modrinth(root: &Path) -> R<Vec<Found>> {
    use rusqlite::{Connection, OpenFlags};
    let src = root.join("app.db");
    if !src.is_file() {
        return Ok(vec![]);
    }
    // on lit une copie : la base reste intacte même si l'appli Modrinth est ouverte
    let tmp = std::env::temp_dir().join(format!("prismeuh-modrinth-{}", std::process::id()));
    fs::create_dir_all(&tmp).map_err(|e| disk(&tmp, e))?;
    for ext in ["", "-wal"] {
        let f = root.join(format!("app.db{ext}"));
        if f.is_file() {
            fs::copy(&f, tmp.join(format!("app.db{ext}"))).map_err(|e| format!("Base Modrinth illisible ({e})"))?;
        }
    }
    let r = (|| -> rusqlite::Result<Vec<Found>> {
        let c = Connection::open_with_flags(tmp.join("app.db"), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let custom: Option<String> = c.query_row("SELECT custom_dir FROM settings LIMIT 1", [], |r| r.get(0)).unwrap_or(None);
        let base = custom.map(PathBuf::from).unwrap_or(root.into()).join("profiles");
        // schéma actuel, puis celui d'avant mi-2026
        let new = "SELECT i.path, i.name, i.icon_path, s.game_version, s.loader, s.loader_version, i.last_played,
              i.submitted_time_played + i.recent_time_played, json_extract(json(o.overrides), '$.memory.maximum'),
              l.modrinth_project_id, l.modrinth_version_id
            FROM instances i JOIN instance_content_sets s ON s.id = i.applied_content_set_id
            LEFT JOIN instance_launch_overrides o ON o.instance_id = i.id LEFT JOIN instance_links l ON l.instance_id = i.id";
        let old = "SELECT path, name, icon_path, game_version, mod_loader, mod_loader_version, last_played,
              submitted_time_played + recent_time_played, override_mc_memory_max, linked_project_id, linked_version_id FROM profiles";
        let mut q = c.prepare(new).or_else(|_| c.prepare(old))?;
        let rows = q.query_map([], |r| {
            let path: String = r.get(0)?;
            let dir = base.join(&path);
            let (l, uid) = loader(&r.get::<_, String>(4)?);
            let icon: Option<String> = r.get(2)?;
            let pack: (Option<String>, Option<String>) = (r.get(9)?, r.get(10)?);
            Ok(Found {
                app: App::Modrinth,
                icon: icon.map(|i| root.join(i)).filter(|p| p.is_file()),
                pack: pack.0.map(|p| ("modrinth".into(), p, pack.1.unwrap_or_default())),
                i: Instance {
                    id: path,
                    name: r.get(1)?,
                    game: dir.clone(),
                    dir,
                    mc: r.get(3)?,
                    loader: l.into(),
                    loader_uid: uid.into(),
                    loader_ver: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    last_ms: r.get::<_, Option<i64>>(6)?.unwrap_or(0) * 1000,
                    played_s: r.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0),
                    ram: r.get::<_, Option<i64>>(8)?.map(|m| m as u32),
                    ..Default::default()
                },
                size: 0,
            })
        })?;
        // « profiles » ne doit pas pouvoir pointer ailleurs
        Ok(rows.flatten().filter(|f| f.i.dir.is_dir() && f.i.dir.starts_with(&base) && !f.i.id.contains("..")).collect())
    })();
    let _ = fs::remove_dir_all(&tmp);
    r.map_err(|e| format!("Base Modrinth illisible ({e})"))
}

// ---------------------------------------------------------------- recherche

fn sub(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

fn walk(dir: &Path, rel: &Path, out: &mut Vec<(PathBuf, u64)>) {
    for e in fs::read_dir(dir.join(rel)).into_iter().flatten().flatten() {
        let Ok(t) = e.file_type() else { continue };
        let r = rel.join(e.file_name());
        if t.is_dir() {
            walk(dir, &r, out);
        } else if t.is_file() {
            out.push((r, e.metadata().map_or(0, |m| m.len())));
        }
    }
}

/// `extra` : dossier choisi à la main, quand les launchers sont installés ailleurs.
pub fn detect(store: &Store, extra: Option<&Path>) -> (Vec<Found>, Vec<String>) {
    let (mut out, mut errors) = (vec![], vec![]);
    for i in store.instances().into_iter().filter(|i| !i.dir.starts_with(prism::own_dir())) {
        out.push(Found { app: App::Prism, icon: store.icon_file(&i.icon_key), size: 0, pack: None, i });
    }
    let home = std::env::var_os("PRISME_HOME").map(PathBuf::from).or_else(dirs::home_dir).unwrap_or_default();
    let mut curse = vec![home.join("curseforge/minecraft/Instances"), home.join("Documents/curseforge/minecraft/Instances"), home.join("Documents/Curse/Minecraft/Instances")];
    let data = std::env::var_os("PRISME_HOME").map(|h| PathBuf::from(h).join("data")).or_else(dirs::data_dir).unwrap_or_default();
    let mut rinth = vec![data.join("ModrinthApp"), data.join("com.modrinth.theseus")];
    if let Some(x) = extra {
        curse.extend([x.to_path_buf(), x.join("Instances"), x.join("minecraft/Instances")]);
        rinth.push(x.into());
        out.extend(curse_instance(x));
        if let Some(i) = load_instance(x, &HashMap::new()) {
            out.push(Found { app: App::Prism, icon: None, size: 0, pack: None, i });
        }
        for d in sub(x).into_iter().chain(sub(&x.join("instances"))) {
            out.extend(load_instance(&d, &HashMap::new()).map(|i| Found { app: App::Prism, icon: None, size: 0, pack: None, i }));
        }
    }
    out.extend(curse.iter().flat_map(|d| sub(d)).filter_map(|d| curse_instance(&d)));
    for d in rinth {
        match modrinth(&d) {
            Ok(v) => out.extend(v),
            Err(e) => errors.push(e),
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|f| !f.i.dir.starts_with(prism::own_dir()) && seen.insert(f.i.dir.canonicalize().unwrap_or(f.i.dir.clone())));
    use rayon::prelude::*;
    out.par_iter_mut().for_each(|f| {
        let mut v = vec![];
        walk(&f.i.dir, Path::new(""), &mut v);
        f.size = v.iter().map(|x| x.1).sum();
    });
    (out, errors)
}

// ---------------------------------------------------------------- copie

/// Copie en gardant les dates. Ignore les liens, et les verrous de mondes ouverts.
pub fn copy_tree(from: &Path, to: &Path, skip: &[&str], job: &Job) -> R<()> {
    let mut files = vec![];
    walk(from, Path::new(""), &mut files);
    files.retain(|(r, _)| !skip.iter().any(|s| r.starts_with(s)) && r.file_name().is_none_or(|n| n != "session.lock"));
    fs::create_dir_all(to).map_err(|e| disk(to, e))?;
    let need: u64 = files.iter().map(|f| f.1).sum();
    if fs4::available_space(to).is_ok_and(|free| free < need + (512 << 20)) {
        return Err(format!("Pas assez de place : il faut {} de libre", size(need + (512 << 20))));
    }
    job.done.store(0, Relaxed);
    job.total.store(need, Relaxed);
    for (r, n) in files {
        job.check()?;
        let (a, b) = (from.join(&r), to.join(&r));
        let d = b.parent().unwrap();
        fs::create_dir_all(d).map_err(|e| disk(d, e))?;
        fs::copy(&a, &b).map_err(|e| format!("Copie impossible de {} ({e})", a.display()))?;
        if let (Ok(f), Ok(t)) = (fs::File::options().write(true).open(&b), fs::metadata(&a).and_then(|m| m.modified())) {
            let _ = f.set_modified(t);
        }
        job.done.fetch_add(n, Relaxed);
    }
    Ok(())
}

pub fn size(b: u64) -> String {
    let g = b as f64 / (1u64 << 30) as f64;
    if g >= 1.0 { format!("{g:.1} Go").replace('.', ",") } else { format!("{} Mo", (b >> 20).max(1)) }
}

/// Copie une icône dans les icônes de Prismeuh et renvoie sa clé.
fn take_icon(src: &Path, dir: &Path) -> Option<String> {
    let img = image::ImageReader::open(src).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let key = format!("prisme-{}", dir.file_name()?.to_string_lossy());
    let d = prism::own_dir().join("icons");
    fs::create_dir_all(&d).ok()?;
    img.thumbnail(256, 256).to_rgba8().save(d.join(format!("{key}.png"))).ok()?;
    Some(key)
}

pub fn migrate(f: &Found, job: &Job) -> R<PathBuf> {
    job.step(&format!("Copie de {}", f.i.name))?;
    let dir = free_dir(if f.app == App::Prism { &f.i.id } else { &f.i.name });
    let r = (|| {
        // instance.cfg arrive en dernier : une copie interrompue n'apparaît jamais dans la liste
        if f.app == App::Prism {
            copy_tree(&f.i.dir, &dir, &["instance.cfg", "natives"], job)?;
            let icon = f.icon.as_ref().and_then(|i| take_icon(i, &dir));
            let t = String::from_utf8_lossy(&fs::read(f.i.dir.join("instance.cfg")).map_err(|e| disk(&f.i.dir, e))?).into_owned();
            let t = match icon {
                Some(k) => prism::edit_cfg(&t, &[("iconKey", prism::quote(&k))]),
                None => t,
            };
            return fs::write(dir.join("instance.cfg"), t).map_err(|e| disk(&dir, e));
        }
        copy_tree(&f.i.game, &dir.join("minecraft"), &[], job)?;
        let icon = f.icon.as_ref().and_then(|i| take_icon(i, &dir)).unwrap_or("default".into());
        write_instance(&dir, &f.i.name, &icon, &f.i.mc, &f.i.loader_uid, &f.i.loader_ver)?;
        let i = Instance { dir: dir.clone(), ..Default::default() };
        let mut ch = vec![("lastLaunchTime", f.i.last_ms.to_string()), ("totalTimePlayed", f.i.played_s.to_string())];
        if let Some(m) = f.i.ram {
            ch.extend([("OverrideMemory", "true".into()), ("MaxMemAlloc", m.to_string())]);
        }
        if let Some((t, p, v)) = &f.pack {
            ch.extend(crate::packs::pack_keys(t, p, v, &f.i.name));
        }
        i.edit(&ch).map_err(|e| disk(&dir, e))
    })();
    if r.is_err() {
        let _ = fs::remove_dir_all(&dir);
    }
    r.map(|_| dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curse_names() {
        let t = |n, mc| {
            let (a, _, v) = curse_loader(n, mc);
            (a, v)
        };
        assert_eq!(t("neoforge-21.1.72", "1.21.1"), ("NeoForge", "21.1.72".into()));
        assert_eq!(t("fabric-0.16.9-1.21.1", "1.21.1"), ("Fabric", "0.16.9".into()));
        assert_eq!(t("neoforge-1.20.1-47.1.106", "1.20.1"), ("NeoForge", "47.1.106".into()));
        assert_eq!(iso_ms("2026-12-31T00:00:00Z"), 1_798_675_200_000);
        assert_eq!(iso_ms("0001-01-01T00:00:00"), 0);
    }
}
