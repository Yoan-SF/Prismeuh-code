//! Réseau : JSON, téléchargements vérifiés, en parallèle, annulables.
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub type R<T> = Result<T, String>;
pub const CANCELLED: &str = "Annulé";

/// Une tâche longue suivie par l'interface.
#[derive(Default)]
pub struct Job {
    pub cancel: AtomicBool,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub label: Mutex<String>,
    /// fichiers que l'auteur interdit de télécharger hors de CurseForge
    pub blocked: Mutex<Vec<Blocked>>,
    pub skip: AtomicBool,
}

#[derive(Clone, Debug)]
pub struct Blocked {
    pub page: String,
    pub file: File,
    pub done: bool,
}

impl Job {
    pub fn step(&self, label: &str) -> R<()> {
        self.check()?;
        self.total.store(0, Relaxed);
        self.done.store(0, Relaxed);
        *self.label.lock().unwrap() = label.into();
        Ok(())
    }
    pub fn check(&self) -> R<()> {
        if self.cancel.load(Relaxed) { Err(CANCELLED.into()) } else { Ok(()) }
    }
    pub fn text(&self) -> String {
        let (d, t) = (self.done.load(Relaxed), self.total.load(Relaxed));
        let l = self.label.lock().unwrap().clone();
        if t > 0 { format!("{l} {} %", (d * 100 / t).min(100)) } else { l }
    }
}

fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(600)))
            .http_status_as_error(false)
            .max_idle_connections_per_host(16)
            .user_agent(concat!("Prismeuh/", env!("CARGO_PKG_VERSION"), " (launcher Minecraft perso)"))
            .build()
            .into()
    })
}

/// Clé CurseForge de la personne. Elle ne part que vers api.curseforge.com.
static CURSE_KEY: Mutex<String> = Mutex::new(String::new());
const CURSE: &str = "https://api.curseforge.com/v1";

pub fn set_curse_key(k: &str) {
    *CURSE_KEY.lock().unwrap() = k.trim().into();
}
pub fn has_curse_key() -> bool {
    !CURSE_KEY.lock().unwrap().is_empty()
}
pub fn curse(path: &str, body: Option<&Value>) -> R<Value> {
    let key = CURSE_KEY.lock().unwrap().clone();
    if key.is_empty() {
        return Err("Ajoute ta clé CurseForge pour utiliser ce catalogue".into());
    }
    let key = ureq::http::HeaderValue::from_str(&key).map_err(|_| "Cette clé CurseForge contient des caractères invalides")?;
    let url = format!("{CURSE}{path}");
    let r = match body {
        Some(b) => agent().post(route(&url)).header("x-api-key", key).header("Accept", "application/json").send_json(b),
        None => agent().get(route(&url)).header("x-api-key", key).header("Accept", "application/json").call(),
    };
    let (c, b) = read(&url, r.map_err(|e| explain(&url, e))?)?;
    match c {
        200 => serde_json::from_slice::<Value>(&b).map(|mut v| v["data"].take()).map_err(|e| explain(&url, e)),
        401 | 403 => Err("CurseForge refuse ta clé, vérifie-la dans Compte".into()),
        404 => Err("Introuvable sur CurseForge".into()),
        _ => Err(explain(&url, format!("erreur {c}"))),
    }
}

fn route(url: &str) -> String {
    #[cfg(feature = "miroir")]
    if let Ok(m) = std::env::var("PRISME_MIROIR") {
        return format!("{m}/{}", url.trim_start_matches("https://").trim_start_matches("http://"));
    }
    // certains vieux fichiers de Forge pointent encore vers du http ou l'ancien dépôt
    url.replacen("http://files.minecraftforge.net/maven/", "https://maven.minecraftforge.net/", 1)
        .replacen("https://files.minecraftforge.net/maven/", "https://maven.minecraftforge.net/", 1)
        .replacen("http://", "https://", 1)
}

pub fn host(url: &str) -> &str {
    let r = url.split_once("://").map_or(url, |x| x.1);
    r.split(['/', ':', '?']).next().unwrap_or(r)
}

fn explain(url: &str, e: impl std::fmt::Display) -> String {
    format!("{} ne répond pas ({e})", host(url))
}

fn read(url: &str, mut r: ureq::http::Response<ureq::Body>) -> R<(u16, Vec<u8>)> {
    let b = r.body_mut().with_config().limit(128 << 20).read_to_vec().map_err(|e| explain(url, e))?;
    Ok((r.status().as_u16(), b))
}

pub fn get(url: &str) -> R<Vec<u8>> {
    let (code, b) = read(url, agent().get(route(url)).call().map_err(|e| explain(url, e))?)?;
    if code == 200 { Ok(b) } else { Err(explain(url, format!("erreur {code}"))) }
}

pub fn json(url: &str) -> R<Value> {
    serde_json::from_slice(&get(url)?).map_err(|e| explain(url, e))
}

/// Réponse brute : les services de connexion mettent la vraie cause dans le corps des erreurs.
pub fn post_form(url: &str, form: &[(&str, &str)]) -> R<(u16, Value)> {
    let (c, b) = read(url, agent().post(route(url)).send_form(form.iter().copied()).map_err(|e| explain(url, e))?)?;
    Ok((c, serde_json::from_slice(&b).unwrap_or(Value::Null)))
}
pub fn post_json(url: &str, body: &Value) -> R<(u16, Value)> {
    let r = agent().post(route(url)).header("Accept", "application/json").send_json(body).map_err(|e| explain(url, e))?;
    let (c, b) = read(url, r)?;
    Ok((c, serde_json::from_slice(&b).unwrap_or(Value::Null)))
}
pub fn get_auth(url: &str, token: &str) -> R<(u16, Value)> {
    let r = agent().get(route(url)).header("Authorization", format!("Bearer {token}")).call().map_err(|e| explain(url, e))?;
    let (c, b) = read(url, r)?;
    Ok((c, serde_json::from_slice(&b).unwrap_or(Value::Null)))
}

pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct File {
    pub url: String,
    pub path: PathBuf,
    pub sha1: String,
    pub size: u64,
}

pub fn sha1_file(p: &Path) -> Option<String> {
    let mut f = fs::File::open(p).ok()?;
    let mut h = Sha1::new();
    let mut buf = vec![0; 1 << 17];
    loop {
        match f.read(&mut buf).ok()? {
            0 => return Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => h.update(&buf[..n]),
        }
    }
}

impl File {
    /// Contrôle rapide : la taille suffit pour ne pas relire des Go à chaque lancement.
    fn present(&self) -> bool {
        match fs::metadata(&self.path) {
            Ok(m) if self.size > 0 => m.len() == self.size,
            Ok(m) if !self.sha1.is_empty() => m.len() > 0 && sha1_file(&self.path).as_deref() == Some(&self.sha1),
            Ok(m) => m.len() > 0,
            Err(_) => false,
        }
    }

    fn fetch(&self, job: &Job) -> R<()> {
        let dir = self.path.parent().ok_or("chemin invalide")?;
        fs::create_dir_all(dir).map_err(|e| disk(dir, e))?;
        let r = agent().get(route(&self.url)).call().map_err(|e| explain(&self.url, e))?;
        if r.status().as_u16() != 200 {
            return Err(explain(&self.url, format!("erreur {}", r.status().as_u16())));
        }
        let mut name = self.path.file_name().unwrap_or_default().to_os_string();
        name.push(".part");
        let tmp = self.path.with_file_name(name);
        let mut out = fs::File::create(&tmp).map_err(|e| disk(&tmp, e))?;
        let mut body = r.into_body().into_reader();
        let (mut h, mut buf, mut n) = (Sha1::new(), vec![0; 1 << 16], 0u64);
        let res = loop {
            if job.check().is_err() {
                break Err(CANCELLED.to_string());
            }
            match body.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(k) => {
                    h.update(&buf[..k]);
                    if let Err(e) = out.write_all(&buf[..k]) {
                        break Err(disk(&tmp, e));
                    }
                    n += k as u64;
                    if self.size > 0 {
                        job.done.fetch_add(k as u64, Relaxed);
                    }
                }
                Err(e) => break Err(explain(&self.url, e)),
            }
        };
        drop(out);
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let res = res.and_then(|_| {
            if !self.sha1.is_empty() && !got.eq_ignore_ascii_case(&self.sha1) {
                return Err(format!("Fichier abîmé reçu de {}", host(&self.url)));
            }
            fs::rename(&tmp, &self.path).map_err(|e| disk(&self.path, e))
        });
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
            if self.size > 0 {
                job.done.fetch_sub(n, Relaxed);
            }
        }
        res
    }
}

pub fn disk(p: &Path, e: std::io::Error) -> String {
    format!("Écriture impossible dans {} ({e})", p.display())
}

pub fn download_all(files: Vec<File>, job: &Job, label: &str) -> R<()> {
    job.step(label)?;
    let mut seen = std::collections::HashSet::new();
    let todo: Vec<File> = files.into_iter().filter(|f| seen.insert(f.path.clone()) && !f.present()).collect();
    job.total.store(todo.iter().map(|f| f.size).sum(), Relaxed);
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(None::<String>);
    std::thread::scope(|s| {
        for _ in 0..todo.len().min(12) {
            s.spawn(|| {
                while failed.lock().unwrap().is_none() {
                    let Some(f) = todo.get(next.fetch_add(1, Relaxed)) else { break };
                    let mut r = f.fetch(job);
                    for wait in [1, 3] {
                        if r.is_ok() || job.check().is_err() {
                            break;
                        }
                        std::thread::sleep(Duration::from_secs(wait));
                        r = f.fetch(job);
                    }
                    if let Err(e) = r {
                        failed.lock().unwrap().get_or_insert(e);
                    }
                }
            });
        }
    });
    failed.into_inner().unwrap().map_or(Ok(()), Err)
}

/// Joint un chemin venu d'internet sans jamais sortir de `root`.
pub fn safe_join(root: &Path, rel: &str) -> R<PathBuf> {
    let bad = || format!("Chemin suspect refusé : {rel}");
    let mut p = root.to_path_buf();
    let rel = rel.replace('\\', "/");
    if rel.starts_with('/') || rel.contains([':', '\0']) {
        return Err(bad());
    }
    let mut any = false;
    for c in rel.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if c == ".." || (cfg!(windows) && c.ends_with(['.', ' '])) {
            return Err(bad());
        }
        p.push(c);
        any = true;
    }
    if any { Ok(p) } else { Err(bad()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_stay_inside() {
        let r = Path::new("/x");
        assert_eq!(safe_join(r, "mods/a.jar").unwrap(), Path::new("/x/mods/a.jar"));
        for bad in ["../a", "a/../../b", "/etc/x", "C:/x", "..\\a", "", "."] {
            assert!(safe_join(r, bad).is_err(), "{bad}");
        }
    }
}
