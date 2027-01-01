//! Création d'instances, catalogues Modrinth et CurseForge, mises à jour, import et export.
use crate::content::FOLDERS;
use crate::migrate::copy_tree;
use crate::net::{self, disk, download_all, safe_join, Blocked, File, Job, R};
use crate::prism::{self, Instance};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

const API: &str = "https://api.modrinth.com/v2";

pub const LOADERS: [(&str, &str, &str); 5] = [
    ("Sans mods", "", ""),
    ("NeoForge", "net.neoforged", "neoforge"),
    ("Fabric", "net.fabricmc.fabric-loader", "fabric"),
    ("Forge", "net.minecraftforge", "forge"),
    ("Quilt", "org.quiltmc.quilt-loader", "quilt"),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Mod = 0,
    Textures = 1,
    Shader = 2,
    Pack = 3,
}
impl Kind {
    pub fn of(i: i32) -> Kind {
        [Kind::Mod, Kind::Textures, Kind::Shader, Kind::Pack][i.clamp(0, 3) as usize]
    }
    fn rinth(self) -> &'static str {
        ["mod", "resourcepack", "shader", "modpack"][self as usize]
    }
    fn curse(self) -> i64 {
        [6, 12, 6552, 4471][self as usize]
    }
}

fn slug(uid: &str) -> &'static str {
    LOADERS.iter().find(|l| l.1 == uid).map_or("", |l| l.2)
}
fn curse_loader_id(slug: &str) -> i32 {
    match slug {
        "forge" => 1,
        "fabric" => 4,
        "quilt" => 5,
        "neoforge" => 6,
        _ => 0,
    }
}

// ---------------------------------------------------------------- instances

fn folder_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    let n: String = n.trim().trim_matches('.').trim().chars().take(60).collect();
    let n = n.trim_end_matches(['.', ' ']).to_string();
    let up = n.to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&up.as_str()) || (up.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")));
    if n.is_empty() || reserved { format!("Instance {n}").trim().into() } else { n }
}

pub fn free_dir(name: &str) -> PathBuf {
    let base = prism::own_dir().join("instances");
    let n = folder_name(name);
    (1..).map(|k| base.join(if k == 1 { n.clone() } else { format!("{n} ({k})") })).find(|p| !p.exists()).unwrap()
}

/// Écrit une instance au même format que Prism : on peut passer de l'un à l'autre.
pub fn write_instance(dir: &Path, name: &str, icon: &str, mc: &str, uid: &str, ver: &str) -> R<()> {
    fs::create_dir_all(dir.join("minecraft/mods")).map_err(|e| disk(dir, e))?;
    fs::write(dir.join("mmc-pack.json"), prism::pack_json(mc, uid, ver)).map_err(|e| disk(dir, e))?;
    let cfg = format!("[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname={}\niconKey={}\n", prism::quote(name), prism::quote(icon));
    fs::write(dir.join("instance.cfg"), cfg).map_err(|e| disk(dir, e))
}

/// Provenance d'un modpack, avec les clés que Prism utilise aussi.
pub fn pack_keys(kind: &str, project: &str, version: &str, name: &str) -> Vec<(&'static str, String)> {
    vec![
        ("ManagedPack", "true".into()),
        ("ManagedPackType", kind.into()),
        ("ManagedPackID", prism::quote(project)),
        ("ManagedPackVersionID", prism::quote(version)),
        ("ManagedPackName", prism::quote(name)),
    ]
}

fn pick_loader(uid: &str, mc: &str) -> R<String> {
    if uid.is_empty() { Ok(String::new()) } else { crate::engine::latest_loader(uid, mc) }
}

pub fn create(name: &str, mc: &str, uid: &str, job: &Job) -> R<PathBuf> {
    job.step("Création")?;
    let ver = pick_loader(uid, mc)?;
    let dir = free_dir(name);
    write_instance(&dir, name, "default", mc, uid, &ver)?;
    Ok(dir)
}

pub fn change_version(i: &Instance, mc: &str, uid: &str, job: &Job) -> R<()> {
    job.step("Changement de version")?;
    let ver = pick_loader(uid, mc)?;
    i.set_versions(mc, uid, &ver).map_err(|e| disk(&i.dir, e))
}

pub fn duplicate(i: &Instance, job: &Job) -> R<PathBuf> {
    job.step("Copie")?;
    let name = format!("{} (copie)", i.name);
    let dir = free_dir(&name);
    let r = copy_tree(&i.dir, &dir, &["instance.cfg", "natives"], job).and_then(|_| {
        fs::copy(i.dir.join("instance.cfg"), dir.join("instance.cfg")).map_err(|e| disk(&dir, e))?;
        let c = Instance { dir: dir.clone(), ..Default::default() };
        c.edit(&[("name", prism::quote(&name)), ("totalTimePlayed", "0".into()), ("lastLaunchTime", "0".into())]).map_err(|e| disk(&dir, e))
    });
    if r.is_err() {
        let _ = fs::remove_dir_all(&dir);
    }
    r.map(|_| dir)
}

// ---------------------------------------------------------------- recherche

#[derive(Clone, Default)]
pub struct Hit {
    pub id: String,
    pub curse: bool,
    pub title: String,
    pub about: String,
    pub downloads: u64,
    pub icon_url: String,
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

/// `with` : (loader, version de Minecraft) pour ne montrer que ce qui est compatible.
pub fn search(curse: bool, kind: Kind, q: &str, with: Option<(&str, &str)>) -> R<Vec<Hit>> {
    if curse {
        let mut u = format!("/mods/search?gameId=432&classId={}&pageSize=40&sortField=2&sortOrder=desc&searchFilter={}", kind.curse(), net::enc(q));
        if let Some((l, mc)) = with {
            u += &format!("&gameVersion={}", net::enc(mc));
            if kind == Kind::Mod {
                u += &format!("&modLoaderType={}", curse_loader_id(l));
            }
        }
        return Ok(net::curse(&u, None)?
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| Hit {
                id: h["id"].to_string(),
                curse: true,
                title: text(h, "name"),
                about: text(h, "summary"),
                downloads: h["downloadCount"].as_f64().unwrap_or(0.0) as u64,
                icon_url: text(&h["logo"], "thumbnailUrl"),
            })
            .collect());
    }
    let mut facets = vec![json!([format!("project_type:{}", kind.rinth())])];
    if let Some((l, mc)) = with {
        if kind == Kind::Mod {
            // les mods Fabric marchent sur Quilt
            facets.push(if l == "quilt" { json!(["categories:quilt", "categories:fabric"]) } else { json!([format!("categories:{l}")]) });
        }
        facets.push(json!([format!("versions:{mc}")]));
    }
    if matches!(kind, Kind::Mod | Kind::Pack) {
        facets.push(json!(["client_side:required", "client_side:optional", "client_side:unknown"]));
    }
    let v = net::json(&format!("{API}/search?limit=40&index={}&query={}&facets={}", if q.is_empty() { "downloads" } else { "relevance" }, net::enc(q), net::enc(&json!(facets).to_string())))?;
    Ok(v["hits"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| Hit { id: text(h, "project_id"), curse: false, title: text(h, "title"), about: text(h, "description"), downloads: h["downloads"].as_u64().unwrap_or(0), icon_url: text(h, "icon_url") })
        .collect())
}

pub fn icon(url: &str) -> Option<image::RgbaImage> {
    if url.is_empty() {
        return None;
    }
    Some(image::load_from_memory(&net::get(url).ok()?).ok()?.thumbnail(96, 96).to_rgba8())
}

// ---------------------------------------------------------------- fichiers

fn primary(v: &Value) -> Option<&Value> {
    let f = v["files"].as_array()?;
    f.iter().find(|f| f["primary"].as_bool() == Some(true)).or(f.first())
}

/// Version stable la plus récente, sinon la plus récente tout court.
fn best(list: &Value) -> Option<&Value> {
    let a = list.as_array()?;
    a.iter().find(|v| v["version_type"] == "release").or(a.first())
}

fn rinth_file(v: &Value, dir: &Path) -> R<File> {
    let f = primary(v).ok_or("Ce projet n'a pas de fichier")?;
    Ok(File { url: text(f, "url"), path: safe_join(dir, f["filename"].as_str().unwrap_or(""))?, sha1: text(&f["hashes"], "sha1"), size: f["size"].as_u64().unwrap_or(0) })
}

fn curse_file(f: &Value, dir: &Path) -> R<File> {
    let sha = f["hashes"].as_array().into_iter().flatten().find(|h| h["algo"] == 1).map(|h| text(h, "value")).unwrap_or_default();
    Ok(File { url: text(f, "downloadUrl"), path: safe_join(dir, f["fileName"].as_str().unwrap_or(""))?, sha1: sha, size: f["fileLength"].as_u64().unwrap_or(0) })
}

/// Télécharge, puis attend les fichiers que leur auteur réserve au site de CurseForge.
fn fetch(files: Vec<File>, pages: &HashMap<PathBuf, String>, job: &Job, label: &str) -> R<()> {
    let (ok, no): (Vec<File>, Vec<File>) = files.into_iter().partition(|f| !f.url.is_empty());
    download_all(ok, job, label)?;
    let no: Vec<File> = no.into_iter().filter(|f| !f.path.is_file()).collect();
    if no.is_empty() {
        return Ok(());
    }
    job.step("En attente de tes téléchargements")?;
    *job.blocked.lock().unwrap() = no.into_iter().map(|f| Blocked { page: pages.get(&f.path).cloned().unwrap_or_default(), file: f, done: false }).collect();
    let dir = downloads();
    let mut seen: HashMap<PathBuf, (u64, u64)> = HashMap::new();
    let r = loop {
        if let Err(e) = job.check() {
            break Err(e);
        }
        if job.skip.load(Relaxed) || job.blocked.lock().unwrap().iter().all(|b| b.done) {
            break Ok(());
        }
        for p in fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()) {
            let key = (fs::metadata(&p).map_or(0, |m| m.len()), prism::mtime(&p));
            let want = job.blocked.lock().unwrap().iter().position(|b| !b.done && b.file.size == key.0);
            let Some(k) = want else { continue };
            if seen.insert(p.clone(), key) == Some(key) {
                continue;
            }
            let f = job.blocked.lock().unwrap()[k].file.clone();
            if !f.sha1.is_empty() && net::sha1_file(&p).is_some_and(|h| h.eq_ignore_ascii_case(&f.sha1)) {
                let d = f.path.parent().unwrap();
                fs::create_dir_all(d).map_err(|e| disk(d, e))?;
                fs::copy(&p, &f.path).map_err(|e| disk(&f.path, e))?;
                job.blocked.lock().unwrap()[k].done = true;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
    };
    job.blocked.lock().unwrap().clear();
    job.skip.store(false, Relaxed);
    r
}

pub fn downloads() -> PathBuf {
    #[cfg(feature = "miroir")]
    if let Some(d) = std::env::var_os("PRISME_TELECHARGEMENTS") {
        return d.into();
    }
    dirs::download_dir().or_else(|| dirs::home_dir().map(|h| h.join("Downloads"))).unwrap_or_default()
}

fn curse_page(m: &Value, file: &Value) -> String {
    let u = text(&m["links"], "websiteUrl");
    if u.starts_with("https://www.curseforge.com/") { format!("{u}/download/{}", file["id"]) } else { "https://www.curseforge.com/minecraft".into() }
}

/// Infos de projets CurseForge par identifiant.
fn curse_mods(ids: &[i64]) -> R<HashMap<i64, Value>> {
    let mut out = HashMap::new();
    for c in ids.chunks(500) {
        for m in net::curse("/mods", Some(&json!({"modIds": c})))?.as_array().into_iter().flatten() {
            out.insert(m["id"].as_i64().unwrap_or(0), m.clone());
        }
    }
    Ok(out)
}

fn curse_latest(id: &str, kind: Kind, loader: &str, mc: &str) -> R<Option<Value>> {
    let get = |q: String| net::curse(&format!("/mods/{}/files?pageSize=50{q}", net::enc(id)), None);
    let mut l = match kind {
        Kind::Mod => get(format!("&gameVersion={}&modLoaderType={}", net::enc(mc), curse_loader_id(loader)))?,
        Kind::Pack => get(String::new())?,
        _ => get(format!("&gameVersion={}", net::enc(mc)))?,
    };
    if l.as_array().is_none_or(|a| a.is_empty()) && matches!(kind, Kind::Textures | Kind::Shader) {
        l = get(String::new())?;
    }
    let mut a: Vec<Value> = l.as_array().cloned().unwrap_or_default();
    a.retain(|f| f["isServerPack"].as_bool() != Some(true));
    a.sort_by(|x, y| y["fileDate"].as_str().cmp(&x["fileDate"].as_str()));
    let r = a.iter().position(|f| f["releaseType"] == 1).unwrap_or(0);
    Ok(a.into_iter().nth(r))
}

// ---------------------------------------------------------------- ce qui est déjà installé

fn files_in(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && p.file_name().is_some_and(|n| prism::is_jar(&n.to_string_lossy()))).collect()
}

fn hashes(files: &[PathBuf]) -> HashMap<String, PathBuf> {
    use rayon::prelude::*;
    files.par_iter().filter_map(|p| Some((net::sha1_file(p)?, p.clone()))).collect()
}

/// Empreinte → version Modrinth.
fn rinth_known(hashes: &[&String]) -> R<HashMap<String, Value>> {
    if hashes.is_empty() {
        return Ok(HashMap::new());
    }
    let (c, v) = net::post_json(&format!("{API}/version_files"), &json!({"hashes": hashes, "algorithm": "sha1"}))?;
    if c != 200 {
        return Err(format!("Modrinth ne répond pas (erreur {c})"));
    }
    Ok(v.as_object().cloned().unwrap_or_default().into_iter().collect())
}

/// Empreinte CurseForge : murmur2, graine 1, sans les blancs.
pub fn murmur(data: &[u8]) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let d: Vec<u8> = data.iter().copied().filter(|b| ![9, 10, 13, 32].contains(b)).collect();
    let mut h = 1 ^ d.len() as u32;
    let mut c = d.chunks_exact(4);
    for w in &mut c {
        let mut k = u32::from_le_bytes([w[0], w[1], w[2], w[3]]).wrapping_mul(M);
        k ^= k >> 24;
        h = h.wrapping_mul(M) ^ k.wrapping_mul(M);
    }
    let r = c.remainder();
    if !r.is_empty() {
        for (i, b) in r.iter().enumerate() {
            h ^= (*b as u32) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

/// Fichier → (projet, fichier) reconnus par CurseForge.
fn curse_known(files: &[PathBuf]) -> R<Vec<(PathBuf, Value)>> {
    use rayon::prelude::*;
    if files.is_empty() || !net::has_curse_key() {
        return Ok(vec![]);
    }
    let prints: HashMap<u32, PathBuf> = files.par_iter().filter_map(|p| Some((murmur(&fs::read(p).ok()?), p.clone()))).collect();
    let v = net::curse("/fingerprints/432", Some(&json!({"fingerprints": prints.keys().collect::<Vec<_>>()})))?;
    Ok(v["exactMatches"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| Some((prints.get(&(m["file"]["fileFingerprint"].as_u64()? as u32))?.clone(), m["file"].clone())))
        .collect())
}

// ---------------------------------------------------------------- ajout

/// Ajoute un contenu et ce dont il a besoin. Renvoie le nombre de fichiers ajoutés.
pub fn add(i: &Instance, hit: &Hit, kind: Kind, job: &Job) -> R<usize> {
    job.step("Recherche")?;
    let loader = slug(&i.loader_uid);
    if kind == Kind::Mod && loader.is_empty() {
        return Err("Cette instance n'a pas de loader de mods".into());
    }
    let dir = i.game.join(FOLDERS[kind as usize]);
    let old = files_in(&dir);
    let missing = |first: bool| if first { format!("Rien de compatible avec {} {}", i.loader, i.mc) } else { format!("Un mod requis n'existe pas pour {} {}", i.loader, i.mc) };
    let mut files = vec![];
    let mut pages = HashMap::new();

    if hit.curse {
        let mut have: HashSet<String> = curse_known(&old)?.iter().map(|(_, f)| f["modId"].to_string()).collect();
        if have.contains(&hit.id) {
            return Err("C'est déjà installé".into());
        }
        let mut queue = vec![hit.id.clone()];
        let mut got = vec![];
        while let Some(id) = queue.pop() {
            job.check()?;
            if !have.insert(id.clone()) {
                continue;
            }
            let f = curse_latest(&id, kind, loader, &i.mc)?.ok_or_else(|| missing(got.is_empty()))?;
            if kind == Kind::Mod {
                queue.extend(f["dependencies"].as_array().into_iter().flatten().filter(|d| d["relationType"] == 3).map(|d| d["modId"].to_string()));
            }
            got.push(f);
            if got.len() > 60 {
                return Err("Ce mod demande trop de dépendances".into());
            }
        }
        let info = if got.iter().any(|f| f["downloadUrl"].is_null()) { curse_mods(&got.iter().filter_map(|f| f["modId"].as_i64()).collect::<Vec<_>>())? } else { HashMap::new() };
        for f in &got {
            let x = curse_file(f, &dir)?;
            if let Some(m) = info.get(&f["modId"].as_i64().unwrap_or(0)) {
                pages.insert(x.path.clone(), curse_page(m, f));
            }
            files.push(x);
        }
    } else {
        let h = hashes(&old);
        let mut have: HashSet<String> = rinth_known(&h.keys().collect::<Vec<_>>()).unwrap_or_default().values().map(|v| text(v, "project_id")).collect();
        if have.contains(&hit.id) {
            return Err("C'est déjà installé".into());
        }
        let list = |p: &str, l: &str, mc: bool| {
            let mut q = vec![];
            if kind == Kind::Mod {
                q.push(format!("loaders={}", net::enc(&json!([l]).to_string())));
            }
            if mc {
                q.push(format!("game_versions={}", net::enc(&json!([i.mc]).to_string())));
            }
            net::json(&format!("{API}/project/{}/version?{}", net::enc(p), q.join("&")))
        };
        let mut queue = vec![(hit.id.clone(), String::new())];
        while let Some((p, pinned)) = queue.pop() {
            job.check()?;
            let v = if pinned.is_empty() {
                let mut l = list(&p, loader, true)?;
                if best(&l).is_none() && loader == "quilt" {
                    l = list(&p, "fabric", true)?;
                }
                if best(&l).is_none() && kind != Kind::Mod {
                    l = list(&p, loader, false)?;
                }
                best(&l).cloned()
            } else {
                Some(net::json(&format!("{API}/version/{}", net::enc(&pinned)))?)
            };
            let v = v.ok_or_else(|| missing(files.is_empty()))?;
            if !have.insert(v["project_id"].as_str().unwrap_or(&p).to_string()) {
                continue;
            }
            files.push(rinth_file(&v, &dir)?);
            for d in v["dependencies"].as_array().into_iter().flatten().filter(|d| kind == Kind::Mod && d["dependency_type"] == "required") {
                match (d["project_id"].as_str(), d["version_id"].as_str()) {
                    (Some(p), _) if have.contains(p) => {}
                    (Some(p), _) => queue.push((p.into(), String::new())),
                    (None, Some(v)) => queue.push((String::new(), v.into())),
                    _ => {}
                }
            }
            if files.len() > 60 {
                return Err("Ce mod demande trop de dépendances".into());
            }
        }
    }
    let n = files.len();
    fetch(files, &pages, job, "Téléchargement")?;
    Ok(n)
}

// ---------------------------------------------------------------- mises à jour

#[derive(Clone, Debug)]
pub struct Update {
    pub old: PathBuf,
    pub file: File,
    pub page: String,
}

pub fn check_updates(i: &Instance, kind: Kind, job: &Job) -> R<Vec<Update>> {
    job.step("Recherche de mises à jour")?;
    let loader = slug(&i.loader_uid);
    let dir = i.game.join(FOLDERS[kind as usize]);
    let h = hashes(&files_in(&dir));
    let known = rinth_known(&h.keys().collect::<Vec<_>>())?;
    let mut out = vec![];
    if !known.is_empty() {
        let mut body = json!({"hashes": known.keys().collect::<Vec<_>>(), "algorithm": "sha1", "game_versions": [i.mc]});
        if kind == Kind::Mod {
            body["loaders"] = if loader == "quilt" { json!(["quilt", "fabric"]) } else { json!([loader]) };
        }
        let (c, v) = net::post_json(&format!("{API}/version_files/update"), &body)?;
        if c != 200 {
            return Err(format!("Modrinth ne répond pas (erreur {c})"));
        }
        for (sha, new) in v.as_object().into_iter().flatten() {
            let (Some(cur), Some(old)) = (known.get(sha), h.get(sha)) else { continue };
            // jamais de retour en arrière, ni de bêta à la place d'une version stable
            let newer = new["date_published"].as_str() > cur["date_published"].as_str();
            let stable = new["version_type"] == "release" || cur["version_type"] != "release";
            let f = rinth_file(new, &dir)?;
            if newer && stable && f.sha1 != *sha {
                out.push(Update { old: old.clone(), file: f, page: String::new() });
            }
        }
    }
    job.check()?;
    // le reste vient peut-être de CurseForge
    let rest: Vec<PathBuf> = h.iter().filter(|(k, _)| !known.contains_key(*k)).map(|(_, p)| p.clone()).collect();
    let cur = curse_known(&rest)?;
    if !cur.is_empty() {
        let info = curse_mods(&cur.iter().filter_map(|(_, f)| f["modId"].as_i64()).collect::<Vec<_>>())?;
        let want = curse_loader_id(loader) as i64;
        let mut ids: HashMap<i64, (PathBuf, i64)> = HashMap::new();
        for (p, f) in &cur {
            let Some(m) = info.get(&f["modId"].as_i64().unwrap_or(0)) else { continue };
            let (fid, rel) = (f["id"].as_i64().unwrap_or(0), f["releaseType"].as_i64().unwrap_or(1));
            let new = m["latestFilesIndexes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|x| x["gameVersion"] == i.mc.as_str() && (kind != Kind::Mod || x["modLoader"] == want) && x["releaseType"].as_i64().unwrap_or(9) <= rel)
                .filter_map(|x| x["fileId"].as_i64())
                .max();
            if let Some(n) = new.filter(|n| *n > fid) {
                ids.insert(n, (p.clone(), f["modId"].as_i64().unwrap_or(0)));
            }
        }
        if !ids.is_empty() {
            for f in net::curse("/mods/files", Some(&json!({"fileIds": ids.keys().collect::<Vec<_>>()})))?.as_array().into_iter().flatten() {
                if let Some((old, m)) = f["id"].as_i64().and_then(|n| ids.get(&n)) {
                    out.push(Update { old: old.clone(), file: curse_file(f, &dir)?, page: curse_page(&info[m], f) });
                }
            }
        }
    }
    Ok(out)
}

/// Télécharge tout d'abord à part, puis remplace : une coupure ne laisse jamais un pack à moitié à jour.
pub fn apply_updates(list: Vec<Update>, job: &Job) -> R<usize> {
    let Some(dir) = list.first().and_then(|u| u.old.parent()).map(Path::to_path_buf) else { return Ok(0) };
    let tmp = dir.with_file_name(".prisme-maj");
    let staged = |f: &File| tmp.join(f.path.file_name().unwrap_or_default());
    let pages = list.iter().map(|u| (staged(&u.file), u.page.clone())).collect();
    let files = list.iter().map(|u| File { path: staged(&u.file), ..u.file.clone() }).collect();
    let r = fetch(files, &pages, job, "Mise à jour").and_then(|_| {
        let mut n = 0;
        for u in &list {
            let new = staged(&u.file);
            if !new.is_file() {
                continue; // fichier à télécharger à la main, ignoré
            }
            let mut dst = u.file.path.clone().into_os_string();
            if u.old.extension().is_some_and(|e| e == "disabled") {
                dst.push(".disabled");
            }
            let dst = PathBuf::from(dst);
            if dst != u.old {
                trash::delete(&u.old).map_err(|_| format!("{} est utilisé par un autre programme", u.old.display()))?;
            }
            fs::rename(&new, &dst).map_err(|e| disk(&dst, e))?;
            n += 1;
        }
        Ok(n)
    });
    let _ = fs::remove_dir_all(&tmp);
    r
}

// ---------------------------------------------------------------- modpacks

pub fn install_pack(hit: &Hit, job: &Job) -> R<PathBuf> {
    job.step("Modpack")?;
    let tmp = std::env::temp_dir().join(format!("prismeuh-{}", std::process::id()));
    let (f, kind, ver, page) = if hit.curse {
        let f = curse_latest(&hit.id, Kind::Pack, "", "")?.ok_or("Ce modpack n'a pas de version")?;
        let page = if f["downloadUrl"].is_null() {
            let id: i64 = hit.id.parse().unwrap_or(0);
            curse_mods(&[id])?.get(&id).map(|m| curse_page(m, &f)).unwrap_or_default()
        } else {
            String::new()
        };
        (curse_file(&f, &tmp)?, "flame", f["id"].to_string(), page)
    } else {
        let l = net::json(&format!("{API}/project/{}/version", net::enc(&hit.id)))?;
        let v = best(&l).ok_or("Ce modpack n'a pas de version")?;
        (rinth_file(v, &tmp)?, "modrinth", text(v, "id"), String::new())
    };
    let path = f.path.clone();
    let pages = HashMap::from([(path.clone(), page)]);
    let r = fetch(vec![f], &pages, job, "Modpack").and_then(|_| {
        if !path.is_file() {
            return Err(net::CANCELLED.into());
        }
        let d = import(&path, icon(&hit.icon_url), Some(&hit.title), job)?;
        let i = Instance { dir: d.clone(), ..Default::default() };
        i.edit(&pack_keys(kind, &hit.id, &ver, &hit.title)).map_err(|e| disk(&d, e))?;
        Ok(d)
    });
    let _ = fs::remove_dir_all(&tmp);
    r
}

/// Hébergeurs autorisés par le format mrpack.
const HOSTS: [&str; 4] = ["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

type Zip = zip::ZipArchive<fs::File>;

fn zip_json(z: &mut Zip, name: &str) -> Option<Value> {
    let mut b = vec![];
    z.by_name(name).ok()?.take(64 << 20).read_to_end(&mut b).ok()?;
    serde_json::from_slice(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b)).ok()
}

/// Extrait tout ce qui commence par `prefix`, sauf `skip`.
fn unpack(z: &mut Zip, prefix: &str, to: &Path, skip: &[&str], job: &Job) -> R<()> {
    let names: Vec<String> = z.file_names().filter(|n| n.starts_with(prefix) && !n.ends_with('/')).map(Into::into).collect();
    for n in names {
        job.check()?;
        let rel = &n[prefix.len()..];
        if skip.contains(&rel) {
            continue;
        }
        let dst = safe_join(to, rel)?;
        fs::create_dir_all(dst.parent().unwrap()).map_err(|e| disk(&dst, e))?;
        let mut out = fs::File::create(&dst).map_err(|e| disk(&dst, e))?;
        std::io::copy(&mut z.by_name(&n).map_err(|_| "Archive abîmée")?, &mut out).map_err(|e| disk(&dst, e))?;
    }
    Ok(())
}

/// Modpack Modrinth (.mrpack), CurseForge (.zip) ou instance exportée de Prism (.zip).
pub fn import(pack: &Path, icon: Option<image::RgbaImage>, title: Option<&str>, job: &Job) -> R<PathBuf> {
    job.step("Lecture du modpack")?;
    let mut z = Zip::new(fs::File::open(pack).map_err(|e| disk(pack, e))?).map_err(|_| "Ce fichier n'est pas un modpack")?;
    let rinth = zip_json(&mut z, "modrinth.index.json");
    let curse = zip_json(&mut z, "manifest.json").filter(|m| m["manifestType"] == "minecraftModpack");
    let prism_root = z.file_names().filter_map(|n| n.strip_suffix("instance.cfg")).filter(|p| p.is_empty() || p.ends_with('/')).min_by_key(|p| p.len()).map(String::from);
    let stem = pack.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let meta = rinth.as_ref().or(curse.as_ref());
    let name = title.or(meta.and_then(|m| m["name"].as_str())).filter(|n| !n.trim().is_empty()).unwrap_or(&stem).to_string();
    let dir = free_dir(&name);
    let game = dir.join("minecraft");

    let build = || -> R<()> {
        // instance.cfg est écrit en dernier : un import interrompu n'apparaît jamais dans la liste
        let (mc, uid, ver) = if let Some(ix) = &rinth {
            let d = &ix["dependencies"];
            let l = [("neoforge", LOADERS[1].1), ("forge", LOADERS[3].1), ("fabric-loader", LOADERS[2].1), ("quilt-loader", LOADERS[4].1)];
            let l = l.iter().find_map(|(k, u)| d[*k].as_str().map(|v| (*u, v.to_string()))).unwrap_or_default();
            let mut files = vec![];
            for f in ix["files"].as_array().into_iter().flatten().filter(|f| f["env"]["client"] != "unsupported") {
                let url = f["downloads"].as_array().into_iter().flatten().filter_map(|u| u.as_str()).find(|u| u.starts_with("https://") && HOSTS.contains(&net::host(u)));
                files.push(File {
                    url: url.ok_or("Ce modpack contient un lien vers un site non autorisé")?.into(),
                    path: safe_join(&game, f["path"].as_str().unwrap_or(""))?,
                    sha1: f["hashes"]["sha1"].as_str().filter(|h| h.len() == 40).ok_or("Ce modpack ne donne pas l'empreinte de ses fichiers")?.into(),
                    size: f["fileSize"].as_u64().unwrap_or(0),
                });
            }
            download_all(files, job, "Mods")?;
            job.step("Configuration")?;
            unpack(&mut z, "overrides/", &game, &[], job)?;
            unpack(&mut z, "client-overrides/", &game, &[], job)?;
            (d["minecraft"].as_str().ok_or("Ce modpack n'indique pas sa version de Minecraft")?.to_string(), l.0, l.1)
        } else if let Some(m) = &curse {
            let mc = m["minecraft"]["version"].as_str().ok_or("Ce modpack n'indique pas sa version de Minecraft")?.to_string();
            let ls = m["minecraft"]["modLoaders"].as_array().cloned().unwrap_or_default();
            let l = ls.iter().find(|l| l["primary"].as_bool() == Some(true)).or(ls.first()).and_then(|l| l["id"].as_str()).unwrap_or("");
            let (_, uid, ver) = crate::migrate::curse_loader(l, &mc);
            curse_pack_files(m, &game, job)?;
            job.step("Configuration")?;
            let o = m["overrides"].as_str().unwrap_or("overrides").trim_end_matches('/').to_string() + "/";
            unpack(&mut z, &o, &game, &[], job)?;
            (mc, uid, ver)
        } else if let Some(root) = &prism_root {
            unpack(&mut z, root, &dir, &["instance.cfg"], job)?;
            let mut t = String::new();
            z.by_name(&format!("{root}instance.cfg")).map_err(|_| "Archive abîmée")?.read_to_string(&mut t).map_err(|_| "Archive abîmée")?;
            return fs::write(dir.join("instance.cfg"), t).map_err(|e| disk(&dir, e));
        } else {
            return Err("Je ne reconnais pas ce modpack (il faut un .mrpack, un zip CurseForge ou un export Prism)".into());
        };
        let mut key = "default".to_string();
        if let Some(i) = icon {
            let icons = prism::own_dir().join("icons");
            let k = format!("prisme-{}", dir.file_name().unwrap_or_default().to_string_lossy());
            if fs::create_dir_all(&icons).is_ok() && i.save(icons.join(format!("{k}.png"))).is_ok() {
                key = k;
            }
        }
        write_instance(&dir, &name, &key, &mc, uid, &ver)
    };
    let r = build();
    if r.is_err() {
        let _ = fs::remove_dir_all(&dir);
    }
    r.map(|_| dir)
}

fn curse_pack_files(m: &Value, game: &Path, job: &Job) -> R<()> {
    let ids: Vec<i64> = m["files"].as_array().into_iter().flatten().filter_map(|f| f["fileID"].as_i64()).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let mut got = vec![];
    for c in ids.chunks(500) {
        got.extend(net::curse("/mods/files", Some(&json!({"fileIds": c})))?.as_array().cloned().unwrap_or_default());
    }
    if got.len() < ids.iter().collect::<HashSet<_>>().len() {
        return Err("CurseForge ne connaît plus certains fichiers de ce modpack".into());
    }
    let info = curse_mods(&got.iter().filter_map(|f| f["modId"].as_i64()).collect::<Vec<_>>())?;
    let (mut files, mut pages) = (vec![], HashMap::new());
    for f in &got {
        let m = info.get(&f["modId"].as_i64().unwrap_or(0)).unwrap_or(&Value::Null);
        let folder = match m["classId"].as_i64() {
            Some(12) => "resourcepacks",
            Some(6552) => "shaderpacks",
            Some(6945) => "datapacks",
            _ => "mods",
        };
        let x = curse_file(f, &game.join(folder))?;
        pages.insert(x.path.clone(), curse_page(m, f));
        files.push(x);
    }
    fetch(files, &pages, job, "Mods")
}

// ---------------------------------------------------------------- export

fn sha512(p: &Path) -> Option<String> {
    use sha2::{Digest, Sha512};
    Some(Sha512::digest(fs::read(p).ok()?).iter().map(|b| format!("{b:02x}")).collect())
}

/// Exporte en .mrpack dans Téléchargements. Les mondes, captures et journaux restent ici.
pub fn export(i: &Instance, job: &Job) -> R<PathBuf> {
    job.step("Export")?;
    let mut all: Vec<(PathBuf, String)> = vec![];
    for f in FOLDERS {
        for p in files_in(&i.game.join(f)).into_iter().filter(|p| p.extension().is_none_or(|e| e != "disabled")) {
            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            all.push((p, format!("{f}/{n}")));
        }
    }
    let h = hashes(&all.iter().map(|x| x.0.clone()).collect::<Vec<_>>());
    let known = rinth_known(&h.keys().collect::<Vec<_>>())?;
    let by_path: HashMap<&PathBuf, &String> = h.iter().map(|(k, p)| (p, k)).collect();
    let (mut index, mut extra) = (vec![], vec![]);
    for (p, rel) in all {
        let sha = by_path.get(&p).copied();
        let url = sha.and_then(|s| known.get(s)?["files"].as_array()?.iter().find(|f| f["hashes"]["sha1"] == s.as_str())?["url"].as_str());
        match (sha, url, sha512(&p)) {
            (Some(s), Some(u), Some(s5)) => index.push(json!({"path": rel, "hashes": {"sha1": s, "sha512": s5}, "downloads": [u], "fileSize": fs::metadata(&p).map_or(0, |m| m.len())})),
            _ => extra.push((p, rel)),
        }
    }
    for d in ["config", "kubejs", "defaultconfigs", "scripts"] {
        let mut todo = vec![i.game.join(d)];
        while let Some(x) = todo.pop() {
            for e in fs::read_dir(&x).into_iter().flatten().flatten() {
                match e.file_type() {
                    Ok(t) if t.is_dir() => todo.push(e.path()),
                    Ok(t) if t.is_file() => {
                        let rel = e.path().strip_prefix(&i.game).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                        extra.push((e.path(), rel));
                    }
                    _ => {}
                }
            }
        }
    }
    let mut deps = json!({"minecraft": i.mc});
    if let k @ ("neoforge" | "forge") = slug(&i.loader_uid) {
        deps[k] = json!(i.loader_ver);
    } else if !i.loader_uid.is_empty() {
        deps[format!("{}-loader", slug(&i.loader_uid))] = json!(i.loader_ver);
    }
    let ix = json!({"formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": i.name, "files": index, "dependencies": deps});
    let base = folder_name(&i.name);
    let dir = downloads();
    fs::create_dir_all(&dir).map_err(|e| disk(&dir, e))?;
    let out = (1..).map(|k| dir.join(if k == 1 { format!("{base}.mrpack") } else { format!("{base} ({k}).mrpack") })).find(|p| !p.exists()).unwrap();
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        let mut z = zip::ZipWriter::new(std::io::BufWriter::new(fs::File::create(&out)?));
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("modrinth.index.json", o)?;
        z.write_all(&serde_json::to_vec_pretty(&ix)?)?;
        for (p, rel) in &extra {
            job.check()?;
            z.start_file(format!("overrides/{rel}"), o)?;
            std::io::copy(&mut fs::File::open(p)?, &mut z)?;
        }
        z.finish()?;
        Ok(())
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&out);
        return Err(if job.check().is_err() { net::CANCELLED.into() } else { format!("L'export a échoué ({e})") });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_names() {
        assert_eq!(folder_name("Mon / Pack: 2"), "Mon   Pack  2");
        assert_eq!(folder_name("..."), "Instance");
        assert_eq!(folder_name("con"), "Instance con");
    }
    #[test]
    fn fingerprints_ignore_blanks() {
        assert_eq!(murmur(b"a b\tc\r\nd"), murmur(b"abcd"));
        // valeurs de référence : MurmurHash2 32 bits, graine 1
        assert_eq!(murmur(b"abcd"), reference(b"abcd"));
        assert_eq!(murmur(b"abcdefg"), reference(b"abcdefg"));
    }
    /// Transcription directe du code C d'Austin Appleby.
    fn reference(d: &[u8]) -> u32 {
        let m: u32 = 0x5bd1e995;
        let (mut h, mut len, mut i) = (1u32 ^ d.len() as u32, d.len(), 0);
        while len >= 4 {
            let mut k = d[i] as u32 | (d[i + 1] as u32) << 8 | (d[i + 2] as u32) << 16 | (d[i + 3] as u32) << 24;
            k = k.wrapping_mul(m);
            k ^= k >> 24;
            k = k.wrapping_mul(m);
            h = h.wrapping_mul(m);
            h ^= k;
            i += 4;
            len -= 4;
        }
        if len >= 3 { h ^= (d[i + 2] as u32) << 16 }
        if len >= 2 { h ^= (d[i + 1] as u32) << 8 }
        if len >= 1 { h ^= d[i] as u32; h = h.wrapping_mul(m) }
        h ^= h >> 13;
        h = h.wrapping_mul(m);
        h ^ (h >> 15)
    }
}
