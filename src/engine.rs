//! Installe Minecraft et les loaders, puis lance le jeu.
//! Tout va dans le dossier .minecraft standard, au format officiel : le launcher officiel peut donc aussi s'en servir.
use crate::account::Session;
use crate::net::{self, disk, download_all, safe_join, File, Job, R};
use crate::prism::{write_atomic, Instance};
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const RUNTIMES: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const NEOFORGE: &str = "https://maven.neoforged.net/releases/net/neoforged";
const SEP: &str = if cfg!(windows) { ";" } else { ":" };

pub fn mc_root() -> PathBuf {
    if let Some(p) = std::env::var_os("PRISME_MC_DIR") {
        return p.into();
    }
    if cfg!(target_os = "macos") {
        dirs::data_dir().unwrap_or_default().join("minecraft")
    } else if cfg!(windows) {
        dirs::config_dir().unwrap_or_default().join(".minecraft")
    } else {
        dirs::home_dir().unwrap_or_default().join(".minecraft")
    }
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn version_file(root: &Path, id: &str, ext: &str) -> PathBuf {
    root.join("versions").join(id).join(format!("{id}.{ext}"))
}

// ---------------------------------------------------------------- listes de versions

/// (version, est une version stable), la plus récente d'abord.
pub fn mc_versions() -> R<Vec<(String, bool)>> {
    Ok(net::json(MANIFEST)?["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| (s(v, "id").to_string(), s(v, "type") == "release"))
        .collect())
}

/// NeoForge numérote d'après Minecraft : 1.21.1 → 21.1.x, 26.4.1 → 26.4.1.x
pub fn neoforge_prefix(mc: &str) -> String {
    let p: Vec<&str> = mc.split('.').collect();
    match p.as_slice() {
        ["1", a] => format!("{a}.0."),
        ["1", a, b] => format!("{a}.{b}."),
        [a, b] => format!("{a}.{b}.0."),
        _ => format!("{mc}."),
    }
}

/// Dernière version du loader pour ce Minecraft.
pub fn latest_loader(uid: &str, mc: &str) -> R<String> {
    let none = || format!("Ce loader n'existe pas pour Minecraft {mc}");
    match uid {
        "net.neoforged" => {
            let old = mc == "1.20.1";
            let url = format!("https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/{}", if old { "forge" } else { "neoforge" });
            let v = net::json(&url)?;
            let pre = if old { "1.20.1-".to_string() } else { neoforge_prefix(mc) };
            let mut all: Vec<&str> = v["versions"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).filter(|x| x.starts_with(&pre)).collect();
            all.sort_by_key(|x| (!x.contains('-') || old, x.split(['.', '-']).map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>()));
            all.last().map(|x| x.trim_start_matches("1.20.1-").to_string()).ok_or_else(none)
        }
        "net.minecraftforge" => {
            let v = net::json("https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json")?;
            let p = &v["promos"];
            p[format!("{mc}-recommended")].as_str().or(p[format!("{mc}-latest")].as_str()).map(Into::into).ok_or_else(none)
        }
        "net.fabricmc.fabric-loader" | "org.quiltmc.quilt-loader" => {
            let base = if uid.starts_with("org") { "https://meta.quiltmc.org/v3" } else { "https://meta.fabricmc.net/v2" };
            let v = net::json(&format!("{base}/versions/loader/{}", net::enc(mc))).map_err(|e| if e.contains("erreur 4") { none() } else { e })?;
            let a = v.as_array().ok_or_else(none)?;
            a.iter()
                .find(|x| x["loader"]["stable"].as_bool().unwrap_or(!s(&x["loader"], "version").contains('-')))
                .or(a.first())
                .map(|x| s(&x["loader"], "version").to_string())
                .ok_or_else(none)
        }
        _ => Err(none()),
    }
}

// ---------------------------------------------------------------- description de version

fn vanilla_json(root: &Path, id: &str) -> R<Value> {
    let p = version_file(root, id, "json");
    if let Some(v) = read_json(&p) {
        return Ok(v);
    }
    let m = net::json(MANIFEST)?;
    let e = m["versions"].as_array().into_iter().flatten().find(|v| s(v, "id") == id).ok_or(format!("Mojang ne connaît pas Minecraft {id}"))?;
    let f = File { url: s(e, "url").into(), sha1: s(e, "sha1").into(), path: p.clone(), size: 0 };
    download_all(vec![f], &Job::default(), "")?;
    read_json(&p).ok_or("Description de version illisible".into())
}

/// `groupe:nom[:classifier]`, sans la version : deux versions d'une même lib ne doivent pas cohabiter.
fn lib_key(name: &str) -> String {
    let (n, ext) = name.split_once('@').unwrap_or((name, ""));
    let mut p: Vec<&str> = n.split(':').collect();
    if p.len() > 2 {
        p.remove(2);
    }
    p.join(":") + ext
}

/// Fusionne la chaîne `inheritsFrom`, l'enfant gagne.
fn resolve(root: &Path, id: &str) -> R<Value> {
    let v = match read_json(&version_file(root, id, "json")) {
        Some(v) => v,
        None => vanilla_json(root, id)?,
    };
    let Some(parent) = v["inheritsFrom"].as_str() else { return Ok(v) };
    if parent == id {
        return Err("Description de version en boucle".into());
    }
    let mut out = resolve(root, parent)?;
    merge(&mut out, v);
    Ok(out)
}

fn merge(out: &mut Value, child: Value) {
    let Value::Object(child) = child else { return };
    for (k, val) in child {
        match k.as_str() {
            "libraries" => {
                let mine = val.as_array().cloned().unwrap_or_default();
                let keys: std::collections::HashSet<String> = mine.iter().map(|l| lib_key(s(l, "name"))).collect();
                let old = out["libraries"].as_array().cloned().unwrap_or_default();
                out["libraries"] = mine.into_iter().chain(old.into_iter().filter(|l| !keys.contains(&lib_key(s(l, "name"))))).collect();
            }
            "arguments" => {
                for part in ["jvm", "game"] {
                    let mut a = out["arguments"][part].as_array().cloned().unwrap_or_default();
                    a.extend(val[part].as_array().cloned().unwrap_or_default());
                    out["arguments"][part] = Value::Array(a);
                }
            }
            "inheritsFrom" => {}
            _ => out[k] = val,
        }
    }
}

// ---------------------------------------------------------------- règles et bibliothèques

fn os_name() -> &'static str {
    if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "osx" } else { "linux" }
}

fn allowed(rules: &Value, quick_world: bool) -> bool {
    let Some(rules) = rules.as_array() else { return true };
    let mut ok = false;
    for r in rules {
        let os = &r["os"];
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" };
        let hit = os["name"].as_str().is_none_or(|n| n == os_name())
            && os["arch"].as_str().is_none_or(|a| a == arch)
            // seule règle de version utilisée par Mojang : « ^10\. », vraie sur Windows 10 et 11
            && os["version"].as_str().is_none_or(|v| cfg!(windows) && v.contains("10"))
            && r["features"].as_object().is_none_or(|f| {
                f.iter().all(|(k, v)| v.as_bool() == Some(quick_world && k == "is_quick_play_singleplayer"))
            });
        if hit {
            ok = s(r, "action") == "allow";
        }
    }
    ok
}

pub fn maven_path(name: &str) -> Option<String> {
    let (n, ext) = name.split_once('@').unwrap_or((name, "jar"));
    let p: Vec<&str> = n.split(':').collect();
    let [g, a, v, rest @ ..] = p.as_slice() else { return None };
    let c = rest.first().map(|c| format!("-{c}")).unwrap_or_default();
    Some(format!("{}/{a}/{v}/{a}-{v}{c}.{ext}", g.replace('.', "/")))
}

fn artifact(root: &Path, a: &Value, path: &str) -> R<File> {
    Ok(File { url: s(a, "url").into(), path: safe_join(&root.join("libraries"), path)?, sha1: s(a, "sha1").into(), size: a["size"].as_u64().unwrap_or(0) })
}

/// (classpath, natives à extraire)
fn libraries(root: &Path, v: &Value) -> R<(Vec<File>, Vec<File>)> {
    let (mut cp, mut nat) = (vec![], vec![]);
    for l in v["libraries"].as_array().into_iter().flatten() {
        if !allowed(&l["rules"], false) || l["clientreq"].as_bool() == Some(false) {
            continue;
        }
        let name = s(l, "name");
        let d = &l["downloads"];
        if let Some(n) = l["natives"][os_name()].as_str() {
            let c = &d["classifiers"][n.replace("${arch}", "64")];
            let path = c["path"].as_str().map(Into::into).or_else(|| maven_path(&format!("{name}:{n}")));
            if let (Some(p), true) = (path, c.is_object()) {
                nat.push(artifact(root, c, &p)?);
            }
        }
        if d["artifact"].is_object() {
            let a = &d["artifact"];
            let p = a["path"].as_str().map(Into::into).or_else(|| maven_path(name)).ok_or("Bibliothèque sans nom")?;
            cp.push(artifact(root, a, &p)?);
        } else if d.is_null() && l["natives"].is_null() {
            let p = maven_path(name).ok_or(format!("Bibliothèque illisible : {name}"))?;
            let base = l["url"].as_str().unwrap_or("https://libraries.minecraft.net/").trim_end_matches('/').to_string();
            cp.push(File { url: format!("{base}/{p}"), path: safe_join(&root.join("libraries"), &p)?, sha1: s(l, "sha1").into(), size: l["size"].as_u64().unwrap_or(0) });
        }
    }
    Ok((cp, nat))
}

// ---------------------------------------------------------------- Java

fn runtime_platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "aarch64") => "windows-arm64",
        ("windows", _) => "windows-x64",
        ("macos", "aarch64") => "mac-os-arm64",
        ("macos", _) => "mac-os",
        _ => "linux",
    }
}

fn java_bin(dir: &Path, console: bool) -> PathBuf {
    if cfg!(target_os = "macos") {
        dir.join("jre.bundle/Contents/Home/bin/java")
    } else if cfg!(windows) {
        dir.join("bin").join(if console { "java.exe" } else { "javaw.exe" })
    } else {
        dir.join("bin/java")
    }
}

/// Le Java fourni par Mojang pour cette version. Pas besoin d'en installer un.
fn ensure_java(component: &str, job: &Job) -> R<PathBuf> {
    let dir = safe_join(&crate::prism::local_dir().join("java"), component)?;
    let done = dir.join(".prisme");
    if done.is_file() && java_bin(&dir, true).is_file() {
        return Ok(dir);
    }
    job.step("Java")?;
    let all = net::json(RUNTIMES)?;
    let e = &all[runtime_platform()][component][0];
    let url = e["manifest"]["url"].as_str().ok_or(format!("Mojang ne fournit pas « {component} » pour ce système"))?;
    let m = net::json(url)?;
    let (mut files, mut exec, mut links) = (vec![], vec![], vec![]);
    for (p, f) in m["files"].as_object().into_iter().flatten() {
        let path = safe_join(&dir, p)?;
        match s(f, "type") {
            "file" => {
                let r = &f["downloads"]["raw"];
                if f["executable"].as_bool() == Some(true) {
                    exec.push(path.clone());
                }
                files.push(File { url: s(r, "url").into(), sha1: s(r, "sha1").into(), size: r["size"].as_u64().unwrap_or(0), path });
            }
            "link" => links.push((path, s(f, "target").to_string())),
            _ => fs::create_dir_all(&path).map_err(|e| disk(&path, e))?,
        }
    }
    let empty: Vec<PathBuf> = files.iter().filter(|f| f.size == 0).map(|f| f.path.clone()).collect();
    for p in &empty {
        let _ = p.parent().map(fs::create_dir_all);
        fs::write(p, b"").map_err(|e| disk(p, e))?;
    }
    files.retain(|f| f.size > 0);
    download_all(files, job, "Java")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in exec {
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).map_err(|e| disk(&p, e))?;
        }
        for (p, t) in links {
            if !t.starts_with('/') && !p.exists() {
                let _ = std::os::unix::fs::symlink(t, p);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (exec, links);
    fs::write(&done, s(&e["version"], "name")).map_err(|e| disk(&done, e))?;
    Ok(dir)
}

fn component(v: &Value) -> &str {
    v["javaVersion"]["component"].as_str().unwrap_or("jre-legacy")
}

fn quiet(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

// ---------------------------------------------------------------- loaders

type Zip = zip::ZipArchive<fs::File>;
fn zip_bytes(z: &mut Zip, name: &str) -> Option<Vec<u8>> {
    let mut v = vec![];
    z.by_name(name.trim_start_matches('/')).ok()?.read_to_end(&mut v).ok()?;
    Some(v)
}

/// Installe le loader et renvoie l'identifiant de version à lancer.
fn ensure_loader(root: &Path, mc: &str, uid: &str, ver: &str, job: &Job) -> R<String> {
    if uid.starts_with("net.fabricmc") || uid.starts_with("org.quiltmc") {
        let (base, pre) = if uid.starts_with("org") { ("https://meta.quiltmc.org/v3", "quilt") } else { ("https://meta.fabricmc.net/v2", "fabric") };
        let id = format!("{pre}-loader-{ver}-{mc}");
        let p = version_file(root, &id, "json");
        if read_json(&p).is_none() {
            job.step("Loader")?;
            let mut v = net::json(&format!("{base}/versions/loader/{}/{}/profile/json", net::enc(mc), net::enc(ver)))?;
            v["id"] = json!(id);
            save_json(&p, &v)?;
        }
        return Ok(id);
    }

    let neo = uid == "net.neoforged";
    let url = if neo && mc == "1.20.1" {
        let v = format!("1.20.1-{}", ver.trim_start_matches("1.20.1-"));
        format!("{NEOFORGE}/forge/{v}/forge-{v}-installer.jar")
    } else if neo {
        format!("{NEOFORGE}/neoforge/{ver}/neoforge-{ver}-installer.jar")
    } else {
        // 1.7.10 et ses voisines répètent la version de Minecraft à la fin
        let tail = if ["1.7.10", "1.8.9"].contains(&mc) { format!("-{mc}") } else { String::new() };
        let v = format!("{mc}-{ver}{tail}");
        format!("https://maven.minecraftforge.net/net/minecraftforge/forge/{v}/forge-{v}-installer.jar")
    };
    let marker = root.join("versions").join(format!(".prisme-{}-{mc}-{ver}", if neo { "neoforge" } else { "forge" }));
    if let Ok(id) = fs::read_to_string(&marker) {
        if version_file(root, &id, "json").is_file() {
            return Ok(id);
        }
    }
    let name = if neo { "NeoForge" } else { "Forge" };
    let jar = std::env::temp_dir().join(format!("prisme-{}-{}", std::process::id(), url.rsplit('/').next().unwrap_or("installer.jar")));
    let sha = net::get(&format!("{url}.sha1")).ok().map(|b| String::from_utf8_lossy(&b).trim().to_string()).filter(|h| h.len() == 40).unwrap_or_default();
    download_all(vec![File { url, path: jar.clone(), sha1: sha, size: 0 }], job, name)?;
    let r = run_installer(root, mc, &jar, name, job);
    let _ = fs::remove_file(&jar);
    let id = r?;
    fs::write(&marker, &id).map_err(|e| disk(&marker, e))?;
    Ok(id)
}

fn save_json(p: &Path, v: &Value) -> R<()> {
    let d = p.parent().unwrap();
    fs::create_dir_all(d).map_err(|e| disk(d, e))?;
    write_atomic(p, &serde_json::to_vec_pretty(v).unwrap()).map_err(|e| disk(p, e))
}

fn run_installer(root: &Path, mc: &str, jar: &Path, name: &str, job: &Job) -> R<String> {
    let broken = || format!("L'installeur {name} est illisible");
    let mut z = Zip::new(fs::File::open(jar).map_err(|_| broken())?).map_err(|_| broken())?;
    let prof: Value = zip_bytes(&mut z, "install_profile.json").and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(broken)?;

    // Forge d'avant 1.12.2 : la description est dans le profil, avec un seul jar à copier
    if prof["versionInfo"].is_object() {
        let mut v = prof["versionInfo"].clone();
        let id = s(&v, "id").to_string();
        if v["inheritsFrom"].is_null() {
            v["inheritsFrom"] = json!(mc);
        }
        let dst = safe_join(&root.join("libraries"), &maven_path(s(&prof["install"], "path")).ok_or_else(broken)?)?;
        let data = zip_bytes(&mut z, s(&prof["install"], "filePath")).ok_or_else(broken)?;
        fs::create_dir_all(dst.parent().unwrap()).map_err(|e| disk(&dst, e))?;
        write_atomic(&dst, &data).map_err(|e| disk(&dst, e))?;
        save_json(&safe_join(&root.join("versions"), &format!("{id}/{id}.json"))?, &v)?;
        return Ok(id);
    }

    let vpath = prof["json"].as_str().unwrap_or("version.json").to_string();
    let v: Value = zip_bytes(&mut z, &vpath).and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(broken)?;
    let id = s(&v, "id").to_string();
    let out = safe_join(&root.join("versions"), &format!("{id}/{id}.json"))?;

    // rien à fabriquer : on copie simplement ce que contient l'installeur
    if prof["processors"].as_array().is_none_or(|p| p.is_empty()) {
        let names: Vec<String> = z.file_names().filter(|n| n.starts_with("maven/") && !n.ends_with('/')).map(Into::into).collect();
        for n in names {
            let dst = safe_join(&root.join("libraries"), &n["maven/".len()..])?;
            let data = zip_bytes(&mut z, &n).ok_or_else(broken)?;
            fs::create_dir_all(dst.parent().unwrap()).map_err(|e| disk(&dst, e))?;
            write_atomic(&dst, &data).map_err(|e| disk(&dst, e))?;
        }
        save_json(&out, &v)?;
        return Ok(id);
    }

    // l'installeur officiel sait se lancer sans fenêtre ; il veut juste voir un profil de launcher
    let base = vanilla_json(root, mc)?;
    let java = java_bin(&ensure_java(component(&base), job)?, true);
    let profiles = root.join("launcher_profiles.json");
    if !profiles.exists() {
        save_json(&profiles, &json!({"profiles": {}}))?;
    }
    job.step(&format!("Installation de {name}"))?;
    let log = crate::prism::local_dir().join("installeur.log");
    let f = fs::File::create(&log).map_err(|e| disk(&log, e))?;
    let mut c = Command::new(java);
    c.arg("-jar").arg(jar).arg("--installClient").arg(root).current_dir(std::env::temp_dir());
    c.stdin(Stdio::null()).stderr(f.try_clone().map_err(|e| disk(&log, e))?).stdout(f);
    quiet(&mut c);
    let mut child = c.spawn().map_err(|e| format!("Java n'a pas démarré ({e})"))?;
    let ok = loop {
        if job.check().is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(net::CANCELLED.into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(150)),
            Err(_) => break false,
        }
    };
    if ok && out.is_file() { Ok(id) } else { Err(format!("L'installation de {name} a échoué, détails dans {}", log.display())) }
}

// ---------------------------------------------------------------- préparation

/// Version prête à être lancée par le launcher officiel (il téléchargera le reste lui-même).
pub fn prepare_version(i: &Instance, job: &Job) -> R<String> {
    if i.mc.is_empty() {
        return Err("Cette instance n'indique pas sa version de Minecraft".into());
    }
    if i.custom {
        return Err("Cette instance a des composants bricolés (jar mod ou patch), je ne sais pas les lancer".into());
    }
    let root = mc_root();
    job.step("Préparation")?;
    vanilla_json(&root, &i.mc)?;
    if i.loader_uid.is_empty() { Ok(i.mc.clone()) } else { ensure_loader(&root, &i.mc, &i.loader_uid, &i.loader_ver, job) }
}

pub fn jvm_memory(mb: u32) -> Vec<String> {
    vec![format!("-Xmx{mb}M"), "-Xms512M".into(), "-XX:+UseG1GC".into(), "-XX:MaxGCPauseMillis=50".into()]
}

pub struct Ready {
    java: PathBuf,
    args: Vec<String>,
    secret: usize,
}

/// Télécharge tout ce qui manque et construit la ligne de commande.
pub fn prepare_full(i: &Instance, ram: u32, who: &Session, world: Option<&str>, job: &Job) -> R<Ready> {
    let id = prepare_version(i, job)?;
    let root = mc_root();
    let v = resolve(&root, &id)?;
    let java = ensure_java(component(&v), job)?;

    let (libs, natives) = libraries(&root, &v)?;
    if let Some(l) = libs.iter().find(|l| l.url.is_empty() && !l.path.is_file()) {
        // fichier que seul l'installeur sait produire : on le relancera au prochain essai
        for m in fs::read_dir(root.join("versions")).into_iter().flatten().flatten() {
            if fs::read_to_string(m.path()).is_ok_and(|x| x == id) {
                let _ = fs::remove_file(m.path());
            }
        }
        return Err(format!("Il manque {}, relance pour réinstaller le loader", l.path.file_name().unwrap_or_default().to_string_lossy()));
    }
    let base_jar = version_file(&root, &i.mc, "jar");
    let c = &v["downloads"]["client"];
    let mut files: Vec<File> = libs.iter().chain(&natives).filter(|f| !f.url.is_empty()).cloned().collect();
    files.push(File { url: s(c, "url").into(), sha1: s(c, "sha1").into(), size: c["size"].as_u64().unwrap_or(0), path: base_jar.clone() });
    let l4j = &v["logging"]["client"];
    let log_file = l4j["file"]["id"].as_str().map(|n| safe_join(&root.join("assets/log_configs"), n)).transpose()?;
    if let Some(p) = &log_file {
        let f = &l4j["file"];
        files.push(File { url: s(f, "url").into(), sha1: s(f, "sha1").into(), size: f["size"].as_u64().unwrap_or(0), path: p.clone() });
    }
    download_all(files, job, "Minecraft")?;

    // le launcher officiel copie aussi le jar sous le nom de la version : NeoForge s'y fie
    let jar = version_file(&root, &id, "jar");
    if id != i.mc && fs::metadata(&jar).map(|m| m.len()).ok() != fs::metadata(&base_jar).map(|m| m.len()).ok() {
        fs::copy(&base_jar, &jar).map_err(|e| disk(&jar, e))?;
    }

    let assets = assets(&root, &v, &i.game, job)?;
    let nat_dir = i.dir.join("natives");
    let _ = fs::remove_dir_all(&nat_dir);
    fs::create_dir_all(&nat_dir).map_err(|e| disk(&nat_dir, e))?;
    fs::create_dir_all(&i.game).map_err(|e| disk(&i.game, e))?;
    for n in &natives {
        extract_natives(&n.path, &nat_dir)?;
    }
    job.check()?;

    let p = |x: &Path| x.to_string_lossy().into_owned();
    let mut seen = std::collections::HashSet::new();
    let cp: Vec<String> = libs.iter().map(|l| p(&l.path)).chain([p(&jar)]).filter(|x| seen.insert(x.clone())).collect();
    let mut vars: Vec<(&str, String)> = vec![
        ("natives_directory", p(&nat_dir)),
        ("launcher_name", "Prismeuh".into()),
        ("launcher_version", env!("CARGO_PKG_VERSION").into()),
        ("classpath_separator", SEP.into()),
        ("classpath", cp.join(SEP)),
        ("library_directory", p(&root.join("libraries"))),
        ("auth_player_name", who.name.clone()),
        ("auth_uuid", who.uuid.clone()),
        ("auth_access_token", who.token.clone()),
        ("auth_session", format!("token:{}:{}", who.token, who.uuid)),
        ("auth_xuid", who.xuid.clone()),
        ("clientid", String::new()),
        ("user_type", "msa".into()),
        ("user_properties", "{}".into()),
        ("version_name", id.clone()),
        ("version_type", s(&v, "type").into()),
        ("game_directory", p(&i.game)),
        ("assets_root", p(&root.join("assets"))),
        ("game_assets", p(&assets)),
        ("assets_index_name", s(&v["assetIndex"], "id").into()),
        ("quickPlayPath", "quickPlay/prisme.json".into()),
    ];
    vars.push(("quickPlaySingleplayer", world.unwrap_or("").into()));
    let fill = |t: &str| vars.iter().fold(t.to_string(), |t, (k, x)| if t.contains("${") { t.replace(&format!("${{{k}}}"), x) } else { t });

    let mut args = jvm_memory(ram);
    args.extend(i.jvm_args.iter().cloned());
    if let (Some(f), Some(a)) = (&log_file, l4j["argument"].as_str()) {
        args.push(a.replace("${path}", &p(f)));
    }
    if v["arguments"]["jvm"].as_array().is_some_and(|a| !a.is_empty()) {
        flatten(&v["arguments"]["jvm"], world.is_some(), &fill, &mut args);
    } else {
        args.extend([format!("-Djava.library.path={}", p(&nat_dir)), "-cp".into(), cp.join(SEP)]);
    }
    args.push(v["mainClass"].as_str().ok_or("Pas de classe à lancer")?.into());
    if v["arguments"]["game"].as_array().is_some_and(|a| !a.is_empty()) {
        flatten(&v["arguments"]["game"], world.is_some(), &fill, &mut args);
    } else {
        args.extend(s(&v, "minecraftArguments").split_whitespace().map(fill));
    }
    let secret = args.iter().map(|a| a.len() + 3).sum();
    Ok(Ready { java: java_bin(&java, false), args, secret })
}

fn flatten(list: &Value, quick: bool, fill: &impl Fn(&str) -> String, out: &mut Vec<String>) {
    for a in list.as_array().into_iter().flatten() {
        match a {
            Value::String(x) => out.push(fill(x)),
            Value::Object(o) if allowed(o.get("rules").unwrap_or(&Value::Null), quick) => match o.get("value") {
                Some(Value::String(x)) => out.push(fill(x)),
                Some(Value::Array(l)) => out.extend(l.iter().filter_map(|x| x.as_str()).map(fill)),
                _ => {}
            },
            _ => {}
        }
    }
}

fn extract_natives(jar: &Path, to: &Path) -> R<()> {
    let bad = |_| format!("{} est abîmé", jar.display());
    let mut z = Zip::new(fs::File::open(jar).map_err(|e| disk(jar, e))?).map_err(|e| bad(e.to_string()))?;
    let names: Vec<String> = z.file_names().filter(|n| !n.starts_with("META-INF/") && !n.ends_with('/')).map(Into::into).collect();
    for n in names {
        let dst = safe_join(to, &n)?;
        let _ = dst.parent().map(fs::create_dir_all);
        let data = zip_bytes(&mut z, &n).ok_or_else(|| bad(String::new()))?;
        fs::write(&dst, data).map_err(|e| disk(&dst, e))?;
    }
    Ok(())
}

fn assets(root: &Path, v: &Value, game: &Path, job: &Job) -> R<PathBuf> {
    let a = &v["assetIndex"];
    let id = s(a, "id");
    let dir = root.join("assets");
    let idx = safe_join(&dir.join("indexes"), &format!("{id}.json"))?;
    download_all(vec![File { url: s(a, "url").into(), sha1: s(a, "sha1").into(), size: a["size"].as_u64().unwrap_or(0), path: idx.clone() }], job, "Sons et textures")?;
    let index = read_json(&idx).ok_or("Liste des sons et textures illisible")?;
    let mut files = vec![];
    for (name, o) in index["objects"].as_object().into_iter().flatten() {
        let h = s(o, "hash");
        if h.len() != 40 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Liste des sons et textures abîmée".into());
        }
        let f = File {
            url: format!("https://resources.download.minecraft.net/{}/{h}", &h[..2]),
            path: dir.join("objects").join(&h[..2]).join(h),
            sha1: h.into(),
            size: o["size"].as_u64().unwrap_or(0),
        };
        files.push((name.clone(), f));
    }
    download_all(files.iter().map(|f| f.1.clone()).filter(|f| f.size > 0).collect(), job, "Sons et textures")?;
    // très vieilles versions : elles veulent les fichiers sous leur vrai nom
    let real = if index["map_to_resources"].as_bool() == Some(true) {
        Some(game.join("resources"))
    } else if index["virtual"].as_bool() == Some(true) {
        Some(dir.join("virtual").join(id))
    } else {
        None
    };
    let Some(real) = real else { return Ok(dir) };
    for (name, f) in files {
        let dst = safe_join(&real, &name)?;
        if fs::metadata(&dst).map(|m| m.len()).ok() != Some(f.size) && f.size > 0 {
            let _ = dst.parent().map(fs::create_dir_all);
            fs::copy(&f.path, &dst).map_err(|e| disk(&dst, e))?;
        }
    }
    Ok(real)
}

pub fn output_log(i: &Instance) -> PathBuf {
    i.dir.join("prisme-sortie.log")
}

/// Démarre le jeu ; le drapeau passe à vrai quand il se ferme.
pub fn start(i: &Instance, r: Ready) -> R<Arc<AtomicBool>> {
    if cfg!(windows) && r.secret > 32_000 {
        return Err("Le chemin de .minecraft est trop long pour Windows".into());
    }
    let log = output_log(i);
    let f = fs::File::create(&log).map_err(|e| disk(&log, e))?;
    let mut c = Command::new(r.java);
    c.args(r.args).env_remove("JAVA_TOOL_OPTIONS").env_remove("_JAVA_OPTIONS").current_dir(&i.game).stdin(Stdio::null()).stderr(f.try_clone().map_err(|e| disk(&log, e))?).stdout(f);
    quiet(&mut c);
    let mut child = c.spawn().map_err(|e| format!("Java n'a pas démarré ({e})"))?;
    let over = Arc::new(AtomicBool::new(false));
    let flag = over.clone();
    std::thread::spawn(move || {
        let _ = child.wait();
        flag.store(true, SeqCst);
    });
    Ok(over)
}

// ---------------------------------------------------------------- launcher officiel

pub fn iso(secs: i64) -> String {
    let (d, t) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = d + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}.000Z", t / 3600, t / 60 % 60, t % 60)
}

/// Ajoute (ou met à jour) l'installation de cette instance dans le launcher officiel.
/// `launcher_open` : il garde ses profils en mémoire et écraserait notre changement.
pub fn official_profile(i: &Instance, version: &str, ram: u32, now: i64, launcher_open: bool) -> R<()> {
    let root = mc_root();
    let main = root.join("launcher_profiles.json");
    let store = root.join("launcher_profiles_microsoft_store.json");
    let path = if !main.exists() && store.exists() { store } else { main };
    let mut v = match fs::read(&path) {
        Ok(b) => serde_json::from_slice::<Value>(&b).ok().filter(Value::is_object).ok_or(format!("{} est illisible, je n'y touche pas", path.display()))?,
        Err(_) => json!({}),
    };
    let key = format!("prisme-{}", i.id);
    let mut args = jvm_memory(ram);
    args.extend(i.jvm_args.iter().cloned());
    let wanted = [
        ("name", json!(i.name)),
        ("type", json!("custom")),
        ("lastVersionId", json!(version)),
        ("gameDir", json!(i.game.to_string_lossy())),
        ("javaArgs", json!(args.join(" "))),
    ];
    if !v["profiles"].is_object() {
        v["profiles"] = json!({});
    }
    let old = v["profiles"][&key].as_object().cloned().unwrap_or_default();
    let same = wanted.iter().all(|(k, x)| old.get(*k) == Some(x));
    if launcher_open {
        return if same { Ok(()) } else { Err("Ferme le launcher Minecraft, puis reclique sur Jouer".into()) };
    }
    let mut p: Map<String, Value> = old;
    p.entry("created").or_insert(json!(iso(now)));
    p.entry("icon").or_insert(json!("Grass"));
    p.insert("lastUsed".into(), json!(iso(now)));
    p.extend(wanted.into_iter().map(|(k, x)| (k.to_string(), x)));
    v["profiles"][&key] = Value::Object(p);
    let bak = path.with_extension("json.avant-prisme");
    if path.exists() && !bak.exists() {
        fs::copy(&path, &bak).map_err(|e| disk(&bak, e))?;
    }
    save_json(&path, &v)
}

pub fn forget_profile(id: &str) {
    let path = mc_root().join("launcher_profiles.json");
    if let Some(mut v) = read_json(&path) {
        if v["profiles"].as_object_mut().is_some_and(|p| p.remove(&format!("prisme-{id}")).is_some()) {
            let _ = save_json(&path, &v);
        }
    }
}

pub fn open_official() -> R<()> {
    let missing = "Je ne trouve pas le launcher Minecraft officiel";
    #[cfg(windows)]
    {
        const FAMILY: &str = "Microsoft.4297127D64EC6_8wekyb3d8bbwe";
        if dirs::data_local_dir().is_some_and(|d| d.join("Packages").join(FAMILY).is_dir()) {
            // version Microsoft Store : on demande son identifiant exact à Windows
            let mut ps = Command::new("powershell");
            ps.args(["-NoProfile", "-Command", "(Get-StartApps | Where-Object { $_.AppID -like 'Microsoft.4297127D64EC6*' } | Select-Object -First 1).AppID"]);
            quiet(&mut ps);
            let id = ps.output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|x| x.contains('!')).unwrap_or(format!("{FAMILY}!Minecraft"));
            return Command::new("explorer.exe").arg(format!("shell:AppsFolder\\{id}")).spawn().map(|_| ()).map_err(|e| format!("{missing} ({e})"));
        }
        for v in ["ProgramFiles(x86)", "ProgramFiles"] {
            let p = PathBuf::from(std::env::var_os(v).unwrap_or_default()).join("Minecraft Launcher\\MinecraftLauncher.exe");
            if p.is_file() {
                return Command::new(p).spawn().map(|_| ()).map_err(|e| format!("{missing} ({e})"));
            }
        }
    }
    #[cfg(target_os = "macos")]
    if Command::new("open").args(["-a", "Minecraft"]).status().is_ok_and(|s| s.success()) {
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if Command::new("minecraft-launcher").spawn().is_ok() {
        return Ok(());
    }
    Err(missing.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(neoforge_prefix("1.21.1"), "21.1.");
        assert_eq!(neoforge_prefix("1.21"), "21.0.");
        assert_eq!(neoforge_prefix("26.4.1"), "26.4.1.");
        assert_eq!(maven_path("a.b:c:1:x@zip").unwrap(), "a/b/c/1/c-1-x.zip");
        assert_eq!(lib_key("org.ow2.asm:asm:9.8"), lib_key("org.ow2.asm:asm:9.3"));
        assert_ne!(lib_key("org.lwjgl:lwjgl:3.3.3:natives-windows"), lib_key("org.lwjgl:lwjgl:3.3.3"));
        assert_eq!(iso(1_798_675_200), "2026-12-31T00:00:00.000Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn child_library_wins() {
        let mut p = json!({"mainClass":"a","libraries":[{"name":"g:x:1"},{"name":"g:y:1"}],"arguments":{"game":["--a"],"jvm":["-cp"]}});
        merge(&mut p, json!({"id":"c","mainClass":"b","inheritsFrom":"p","libraries":[{"name":"g:x:2"}],"arguments":{"game":["--b"]}}));
        assert_eq!(p["libraries"], json!([{"name":"g:x:2"},{"name":"g:y:1"}]));
        assert_eq!(p["arguments"], json!({"game":["--a","--b"],"jvm":["-cp"]}));
        assert_eq!(p["mainClass"], "b");
    }

    #[test]
    fn rules() {
        let me = os_name();
        assert!(allowed(&Value::Null, false));
        assert!(allowed(&json!([{"action":"allow","os":{"name":me}}]), false));
        assert!(!allowed(&json!([{"action":"allow","os":{"name":"autre"}}]), false));
        assert!(!allowed(&json!([{"action":"allow"},{"action":"disallow","os":{"name":me}}]), false));
        let q = json!([{"action":"allow","features":{"is_quick_play_singleplayer":true}}]);
        assert!(allowed(&q, true) && !allowed(&q, false));
        assert!(!allowed(&json!([{"action":"allow","features":{"is_demo_user":true}}]), true));
    }
}
