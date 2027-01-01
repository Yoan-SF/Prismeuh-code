//! Instances sur le disque, au format de Prism Launcher : les siennes sont reprises telles quelles.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Config {
    pub prism_dir: Option<PathBuf>,
    /// identifiant de l'appli Azure validée par Mojang, pour la connexion directe
    pub client_id: String,
    /// pseudo du compte connecté, vide sinon
    pub player: String,
    /// id d'instance -> image choisie comme fond
    pub wallpapers: HashMap<String, PathBuf>,
    /// dossiers déjà copiés depuis un autre launcher : on ne montre plus l'original
    pub migrated: Vec<PathBuf>,
}

/// L'appli s'est appelée Prisme : son dossier est renommé au premier démarrage, ou gardé tel quel si Windows refuse.
fn home(base: PathBuf) -> PathBuf {
    let (new, old) = (base.join("Prismeuh"), base.join("Prisme"));
    if !new.exists() && old.is_dir() && fs::rename(&old, &new).is_err() {
        return old;
    }
    new
}

/// Dossier de Prismeuh : réglages, instances, icônes.
pub fn own_dir() -> PathBuf {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| std::env::var_os("PRISME_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home(dirs::config_dir().unwrap_or_default()))).clone()
}
/// Ce qui peut être retéléchargé (Java, journaux d'installation).
pub fn local_dir() -> PathBuf {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| std::env::var_os("PRISME_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home(dirs::data_local_dir().unwrap_or_default()))).clone()
}

impl Config {
    pub fn load() -> Self {
        let new = own_dir().join("config.json");
        // tout premier nom, Lucarne : on garde les fonds déjà choisis
        let old = own_dir().with_file_name("Lucarne").join("config.json");
        let mut c: Self = fs::read(new)
            .or_else(|_| fs::read(old))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let was = own_dir().with_file_name("Prisme");
        for p in c.wallpapers.values_mut() {
            if let Ok(rest) = p.strip_prefix(&was) {
                *p = own_dir().join(rest);
            }
        }
        c
    }
    pub fn save(&self) -> std::io::Result<()> {
        let p = own_dir().join("config.json");
        fs::create_dir_all(p.parent().unwrap())?;
        write_atomic(&p, &serde_json::to_vec_pretty(self)?)
    }
}

pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".prisme-tmp");
    let tmp = path.with_file_name(name);
    let mut f = fs::File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    // un antivirus peut tenir le fichier une fraction de seconde
    for _ in 0..5 {
        if fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

// ---------------------------------------------------------------- fichiers .cfg (QSettings)

fn unescape(raw: &str) -> String {
    let raw = raw.trim();
    let raw = if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') { &raw[1..raw.len() - 1] } else { raw };
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('x') => {
                let mut v = 0u32;
                while let Some(d) = it.peek().and_then(|c| c.to_digit(16)) {
                    v = v.wrapping_mul(16).wrapping_add(d);
                    it.next();
                }
                out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
            }
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

pub fn pack_json(mc: &str, uid: &str, ver: &str) -> Vec<u8> {
    let mut comp = vec![serde_json::json!({"uid": "net.minecraft", "version": mc, "important": true})];
    if !uid.is_empty() {
        comp.push(serde_json::json!({"uid": uid, "version": ver}));
    }
    serde_json::to_vec_pretty(&serde_json::json!({"components": comp, "formatVersion": 1})).unwrap()
}

pub fn quote(v: &str) -> String {
    let v: String = v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Section [General] (ou lignes sans section, ancien format).
pub fn parse_cfg(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut general = true;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') && l.ends_with(']') {
            general = l.eq_ignore_ascii_case("[general]");
        } else if general && !l.starts_with(['#', ';']) {
            if let Some((k, v)) = l.split_once('=') {
                map.insert(k.trim().to_string(), unescape(v));
            }
        }
    }
    map
}

/// Change des clés (valeurs déjà mises en forme) sans toucher au reste du fichier.
pub fn edit_cfg(text: &str, changes: &[(&str, String)]) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let header = lines.iter().position(|l| l.trim().eq_ignore_ascii_case("[general]"));
    for (key, val) in changes {
        let start = header.map_or(0, |h| h + 1);
        let end = lines[start..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |p| start + p);
        let new = format!("{key}={val}");
        match lines[start..end].iter().position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == *key)) {
            Some(i) => lines[start + i] = new,
            None => lines.insert(start, new),
        }
    }
    lines.join(nl) + nl
}

// ---------------------------------------------------------------- où sont les instances ?

#[derive(Clone, Debug, Default)]
pub struct Store {
    /// données d'un Prism existant, s'il y en a
    pub prism: Option<PathBuf>,
    hidden: Vec<PathBuf>,
}

fn is_prism_dir(p: &Path) -> bool {
    p.join("prismlauncher.cfg").is_file() || p.join("instances").is_dir()
}

pub fn locate(cfg: &Config) -> Store {
    let mut c: Vec<PathBuf> = vec![];
    match std::env::var_os("PRISME_PRISM_DIR") {
        Some(d) => c.push(d.into()),
        None => {
            c.extend(cfg.prism_dir.clone());
            c.extend(dirs::data_dir().map(|d| d.join("PrismLauncher")));
            c.extend(dirs::home_dir().map(|h| h.join("scoop/persist/prismlauncher")));
            #[cfg(target_os = "linux")]
            c.extend(dirs::home_dir().map(|h| h.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher")));
        }
    }
    Store { prism: c.into_iter().find(|p| is_prism_dir(p)), hidden: cfg.migrated.clone() }
}

/// Accepte le dossier de données lui-même, son dossier `instances`, ou le dossier d'une version portable.
pub fn resolve_chosen(dir: &Path) -> Option<PathBuf> {
    if is_prism_dir(dir) {
        return Some(dir.into());
    }
    let user = dir.join("UserData");
    if is_prism_dir(&user) {
        return Some(user);
    }
    dir.parent().filter(|p| p.join("prismlauncher.cfg").is_file()).map(Into::into)
}

// ---------------------------------------------------------------- instances

#[derive(Clone, Debug, Default)]
pub struct Instance {
    pub id: String,
    pub dir: PathBuf,
    pub game: PathBuf,
    pub name: String,
    pub icon_key: String,
    pub group: String,
    pub mc: String,
    pub loader: String,
    pub loader_uid: String,
    pub loader_ver: String,
    /// composants modifiés à la main dans Prism
    pub custom: bool,
    pub jvm_args: Vec<String>,
    pub last_ms: i64,
    pub played_s: i64,
    pub mods: usize,
    /// Mo, None = réglage global de Prism
    pub ram: Option<u32>,
}

fn abs(base: &Path, p: &str) -> PathBuf {
    let p = PathBuf::from(p);
    if p.is_absolute() { p } else { base.join(p) }
}

impl Store {
    fn global(&self) -> HashMap<String, String> {
        self.prism
            .as_ref()
            .and_then(|p| fs::read(p.join("prismlauncher.cfg")).ok())
            .map(|b| parse_cfg(&String::from_utf8_lossy(&b)))
            .unwrap_or_default()
    }

    pub fn global_ram(&self) -> Option<u32> {
        self.global().get("MaxMemAlloc")?.parse().ok()
    }

    pub fn instance_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![own_dir().join("instances")];
        let Some(p) = &self.prism else { return v };
        let g = self.global();
        v.push(abs(p, g.get("InstanceDir").map_or("instances", |s| s)));
        if let Some(extra) = g.get("AdditionalInstanceDirs").and_then(|s| serde_json::from_str::<Vec<String>>(s).ok()) {
            v.extend(extra.iter().map(|s| abs(p, s)));
        }
        v
    }

    fn groups(&self, dirs: &[PathBuf]) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let files = dirs.iter().take(1).map(|d| d.join("instgroups.json")).chain(self.prism.iter().map(|p| p.join("instgroups.json"))).chain(dirs.iter().skip(1).map(|d| d.join("instgroups.json")));
        // le premier fichier qui parle d'une instance l'emporte
        for json in files.filter_map(|p| fs::read(p).ok()).filter_map(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
            for (name, g) in json["groups"].as_object().into_iter().flatten() {
                for id in g["instances"].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
                    out.entry(id.to_string()).or_insert_with(|| name.clone());
                }
            }
        }
        out
    }

    pub fn instances(&self) -> Vec<Instance> {
        let dirs = self.instance_dirs();
        let groups = self.groups(&dirs);
        let mut v: Vec<Instance> = dirs
            .iter()
            .filter_map(|d| fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .filter(|e| !self.hidden.contains(&e.path()))
            .filter_map(|e| load_instance(&e.path(), &groups))
            .collect();
        // l'identifiant est le nom du dossier ; un doublon entre deux emplacements reçoit un suffixe
        let mut seen: HashMap<String, usize> = HashMap::new();
        for i in &mut v {
            let n = seen.entry(i.id.clone()).or_default();
            *n += 1;
            if *n > 1 {
                i.id += &format!("~{n}");
            }
        }
        v.sort_by(|a, b| b.order().cmp(&a.order()).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        v
    }

    /// Icône perso (les packs importés en ont une) ; les icônes intégrées à Prism n'existent pas sur le disque.
    pub fn icon_file(&self, key: &str) -> Option<PathBuf> {
        if key.is_empty() || key.contains(['/', '\\']) {
            return None;
        }
        let mut dirs = vec![own_dir().join("icons")];
        if let Some(p) = &self.prism {
            dirs.push(abs(p, self.global().get("IconsDir").map_or("icons", |s| s)));
        }
        dirs.iter()
            .flat_map(|d| ["", ".png", ".jpg", ".jpeg", ".gif", ".webp"].map(|e| d.join(format!("{key}{e}"))))
            .find(|p| p.is_file())
    }
}

/// Range une instance dans un groupe (vide : aucun), au format de Prism.
pub fn set_group(id: &str, group: &str) -> std::io::Result<()> {
    let p = own_dir().join("instances/instgroups.json");
    let mut v: serde_json::Value = fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(serde_json::json!({"formatVersion": "1", "groups": {}}));
    if let Some(g) = v["groups"].as_object_mut() {
        for x in g.values_mut() {
            if let Some(a) = x["instances"].as_array_mut() {
                a.retain(|i| i != id);
            }
        }
        g.retain(|_, x| x["instances"].as_array().is_some_and(|a| !a.is_empty()));
    }
    if !group.is_empty() {
        let g = &mut v["groups"][group];
        if g["instances"].is_null() {
            *g = serde_json::json!({"hidden": false, "instances": []});
        }
        if let Some(a) = g["instances"].as_array_mut() {
            a.push(id.into());
        }
    }
    fs::create_dir_all(p.parent().unwrap())?;
    write_atomic(&p, &serde_json::to_vec_pretty(&v).unwrap())
}

pub fn is_jar(name: &str) -> bool {
    let n = name.strip_suffix(".disabled").unwrap_or(name);
    n.ends_with(".jar") || n.ends_with(".zip") || n.ends_with(".litemod")
}

pub fn load_instance(dir: &Path, groups: &HashMap<String, String>) -> Option<Instance> {
    let cfg = parse_cfg(&String::from_utf8_lossy(&fs::read(dir.join("instance.cfg")).ok()?));
    let id = dir.file_name()?.to_string_lossy().into_owned();
    let num = |k: &str| cfg.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let (plain, dot) = (dir.join("minecraft"), dir.join(".minecraft"));
    let game = if dot.is_dir() && !plain.is_dir() { dot } else { plain };

    let (mut mc, mut loader, mut loader_uid, mut loader_ver) = (String::new(), String::new(), String::new(), String::new());
    let mut custom = fs::read_dir(dir.join("patches")).is_ok_and(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "json")));
    if let Some(pack) = fs::read(dir.join("mmc-pack.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
        for c in pack["components"].as_array().into_iter().flatten() {
            let ver = c["version"].as_str().or(c["cachedVersion"].as_str()).unwrap_or("");
            let uid = c["uid"].as_str().unwrap_or("");
            let name = match uid {
                "net.minecraft" => {
                    mc = ver.into();
                    continue;
                }
                "net.neoforged" => "NeoForge",
                "net.minecraftforge" => "Forge",
                "net.fabricmc.fabric-loader" => "Fabric",
                "org.quiltmc.quilt-loader" => "Quilt",
                "com.mumfrey.liteloader" => {
                    custom = true;
                    "LiteLoader"
                }
                _ => {
                    custom |= uid.starts_with("org.multimc.") || uid.starts_with("custom.");
                    continue;
                }
            };
            loader = name.into();
            loader_uid = uid.into();
            loader_ver = ver.into();
        }
    }
    let mods = fs::read_dir(game.join("mods"))
        .map(|d| d.flatten().filter(|e| is_jar(&e.file_name().to_string_lossy())).count())
        .unwrap_or(0);
    let ram = (cfg.get("OverrideMemory").map(String::as_str) == Some("true"))
        .then(|| cfg.get("MaxMemAlloc").and_then(|v| v.parse().ok()))
        .flatten();
    let jvm_args = if cfg.get("OverrideJavaArgs").map(String::as_str) == Some("true") {
        cfg.get("JvmArgs").map(|s| s.split_whitespace().map(Into::into).collect()).unwrap_or_default()
    } else {
        vec![]
    };
    Some(Instance {
        name: cfg.get("name").filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| id.clone()),
        icon_key: cfg.get("iconKey").cloned().unwrap_or_default(),
        group: groups.get(&id).cloned().unwrap_or_default(),
        last_ms: num("lastLaunchTime"),
        played_s: num("totalTimePlayed"),
        dir: dir.into(),
        id,
        game,
        mc,
        loader,
        loader_uid,
        loader_ver,
        custom,
        jvm_args,
        mods,
        ram,
    })
}

impl Instance {
    /// Dernière partie ; une instance neuve de Prismeuh passe devant plutôt qu'au bout.
    fn order(&self) -> i64 {
        if self.last_ms == 0 && self.dir.starts_with(own_dir()) { mtime(&self.dir.join("instance.cfg")) as i64 * 1000 } else { self.last_ms }
    }

    /// Le raccourci « rejoindre un monde » existe depuis Minecraft 1.20.
    pub fn quick_play(&self) -> bool {
        let mut p = self.mc.split(['.', '-', ' ']).map(|s| s.parse::<u32>().unwrap_or(0));
        let (a, b) = (p.next().unwrap_or(0), p.next().unwrap_or(0));
        a > 1 || (a == 1 && b >= 20)
    }

    fn cfg_text(&self) -> std::io::Result<String> {
        String::from_utf8(fs::read(self.dir.join("instance.cfg"))?).map_err(|_| std::io::ErrorKind::InvalidData.into())
    }
    pub fn edit(&self, ch: &[(&str, String)]) -> std::io::Result<()> {
        write_atomic(&self.dir.join("instance.cfg"), edit_cfg(&self.cfg_text()?, ch).as_bytes())
    }

    pub fn set_ram(&self, mb: Option<u32>) -> std::io::Result<()> {
        match mb {
            Some(m) => {
                let min = parse_cfg(&self.cfg_text()?).get("MinMemAlloc").and_then(|v| v.parse::<u32>().ok()).unwrap_or(512).min(m);
                self.edit(&[("OverrideMemory", "true".into()), ("MaxMemAlloc", m.to_string()), ("MinMemAlloc", min.to_string())])
            }
            None => self.edit(&[("OverrideMemory", "false".into())]),
        }
    }

    pub fn set_name(&self, name: &str) -> std::io::Result<()> {
        self.edit(&[("name", quote(name))])
    }

    /// Vrai si Prismeuh en est propriétaire (et pas un Prism installé à côté).
    pub fn ours(&self) -> bool {
        self.dir.starts_with(own_dir())
    }

    pub fn set_jvm_args(&self, a: &str) -> std::io::Result<()> {
        self.edit(&[("OverrideJavaArgs", (!a.trim().is_empty()).to_string()), ("JvmArgs", quote(a.trim()))])
    }

    /// Change Minecraft et/ou le loader.
    pub fn set_versions(&self, mc: &str, uid: &str, ver: &str) -> std::io::Result<()> {
        write_atomic(&self.dir.join("mmc-pack.json"), &pack_json(mc, uid, ver))
    }

    pub fn mark_started(&self, now_ms: i64) -> std::io::Result<()> {
        self.edit(&[("lastLaunchTime", now_ms.to_string())])
    }

    pub fn add_playtime(&self, secs: i64) -> std::io::Result<()> {
        let old = parse_cfg(&self.cfg_text()?).get("totalTimePlayed").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        self.edit(&[("totalTimePlayed", (old + secs).to_string()), ("lastTimePlayed", secs.to_string())])
    }

    /// RAM conseillée quand rien n'est réglé : selon le nombre de mods, sans prendre plus de la moitié du PC.
    pub fn auto_ram(&self, total_gb: u32) -> u32 {
        let want = match self.mods {
            0 => 3,
            1..=60 => 4,
            61..=180 => 6,
            _ => 8,
        };
        want.min((total_gb / 2).max(2)) * 1024
    }

    /// Captures d'écran, la plus récente d'abord.
    pub fn screenshots(&self) -> Vec<PathBuf> {
        let mut v: Vec<(u64, PathBuf)> = fs::read_dir(self.game.join("screenshots"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_lowercase();
                n.ends_with(".png") || n.ends_with(".jpg") || n.ends_with(".jpeg")
            })
            .map(|e| (mtime(&e.path()), e.path()))
            .collect();
        v.sort_by(|a, b| b.cmp(a));
        v.into_iter().map(|x| x.1).collect()
    }
}

pub fn mtime(p: &Path) -> u64 {
    fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg_roundtrip() {
        let t = "[General]\r\nConfigVersion=1.3\r\nname=\"Caf\\xe9; test\"\r\nMaxMemAlloc=4096\r\n\r\n[UI]\r\nMaxMemAlloc=1\r\n";
        let m = parse_cfg(t);
        assert_eq!(m["name"], "Café; test");
        assert_eq!(m["MaxMemAlloc"], "4096");
        let e = edit_cfg(t, &[("MaxMemAlloc", "8192".into()), ("OverrideMemory", "true".into())]);
        let m = parse_cfg(&e);
        assert_eq!((m["MaxMemAlloc"].as_str(), m["OverrideMemory"].as_str()), ("8192", "true"));
        assert!(e.contains("[UI]\r\nMaxMemAlloc=1\r\n"));
        assert!(e.contains("Caf\\xe9; test"));
        for n in ["Mon \"pack\"", "a\\b", "Île; x=1"] {
            assert_eq!(parse_cfg(&edit_cfg(t, &[("name", quote(n))]))["name"], n);
        }
    }

    #[test]
    fn old_cfg_and_json_list() {
        assert_eq!(parse_cfg("InstanceType=OneSix\nname=Vieux pack\n")["name"], "Vieux pack");
        let m = parse_cfg("[General]\nAdditionalInstanceDirs=\"[\\\"D:/Jeux\\\"]\"\n");
        assert_eq!(serde_json::from_str::<Vec<String>>(&m["AdditionalInstanceDirs"]).unwrap(), ["D:/Jeux"]);
        assert_eq!(parse_cfg("a=C:\\\\Jeux\\\\x")["a"], "C:\\Jeux\\x");
    }

    #[test]
    fn quick_play_versions() {
        let q = |v: &str| Instance { mc: v.into(), ..Default::default() }.quick_play();
        assert!(q("1.21.1") && q("1.20") && q("26.1.2"));
        assert!(!q("1.19.4") && !q("1.7.10") && !q(""));
    }
}
