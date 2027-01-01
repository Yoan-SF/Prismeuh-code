//! Connexion Microsoft. Le mot de passe se tape sur le site de Microsoft, jamais ici.
use crate::net::{self, Job, R};
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const OAUTH: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const SCOPE: &str = "XboxLive.signin offline_access";

#[derive(Clone, Default)]
pub struct Session {
    pub name: String,
    pub uuid: String,
    pub token: String,
    pub xuid: String,
}

pub struct Code {
    pub user_code: String,
    pub url: String,
    device: String,
    every: u64,
    until: Instant,
}

pub fn valid_client_id(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() })
}

pub fn ask_code(client: &str) -> R<Code> {
    let (c, v) = net::post_form(&format!("{OAUTH}/devicecode"), &[("client_id", client), ("scope", SCOPE)])?;
    if c != 200 {
        return Err(match v["error"].as_str() {
            Some("unauthorized_client" | "invalid_client") => "Microsoft refuse cet identifiant : active les comptes personnels et « Autoriser les flux clients publics » dans l'appli Azure".into(),
            e => format!("Microsoft refuse la connexion ({})", e.unwrap_or("raison inconnue")),
        });
    }
    let t = |k: &str| v[k].as_str().unwrap_or("").to_string();
    // on n'ouvre que la vraie page de Microsoft
    let url = Some(t("verification_uri")).filter(|u| u.starts_with("https://") && ["www.microsoft.com", "microsoft.com", "login.live.com", "login.microsoftonline.com"].contains(&net::host(u)));
    Ok(Code {
        user_code: t("user_code"),
        url: url.unwrap_or("https://www.microsoft.com/link".into()),
        device: t("device_code"),
        every: v["interval"].as_u64().unwrap_or(5),
        until: Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(900)),
    })
}

/// Attend que la personne ait validé dans son navigateur, puis enregistre la session.
pub fn finish(client: &str, code: Code, job: &Job) -> R<Session> {
    let mut wait = code.every;
    loop {
        for _ in 0..wait * 5 {
            job.check()?;
            std::thread::sleep(Duration::from_millis(200));
        }
        if Instant::now() > code.until {
            return Err("Le code a expiré, recommence".into());
        }
        let (c, v) = net::post_form(
            &format!("{OAUTH}/token"),
            &[("client_id", client), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", &code.device)],
        )?;
        if c == 200 {
            return minecraft(client, &v);
        }
        match v["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => wait += 5,
            Some("authorization_declined" | "access_denied") => return Err("Connexion refusée dans le navigateur".into()),
            e => return Err(format!("Connexion impossible ({})", e.unwrap_or("raison inconnue"))),
        }
    }
}

/// Session fraîche à partir de ce qui est enregistré.
pub fn resume(client: &str) -> R<Session> {
    let refresh = load().ok_or("Reconnecte-toi dans les réglages")?;
    let (c, v) = net::post_form(&format!("{OAUTH}/token"), &[("client_id", client), ("grant_type", "refresh_token"), ("refresh_token", &refresh), ("scope", SCOPE)])?;
    if c != 200 {
        return Err("Ta connexion a expiré, reconnecte-toi dans les réglages".into());
    }
    minecraft(client, &v)
}

fn minecraft(_client: &str, ms: &serde_json::Value) -> R<Session> {
    let odd = |who: &str, c: u16| format!("{who} a refusé la connexion (erreur {c})");
    let access = ms["access_token"].as_str().ok_or("Réponse de Microsoft incomplète")?;
    let (c, xbl) = net::post_json(
        "https://user.auth.xboxlive.com/user/authenticate",
        &json!({"Properties": {"AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={access}")},
            "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT"}),
    )?;
    if c != 200 {
        return Err(odd("Xbox", c));
    }
    let (c, xsts) = net::post_json(
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        &json!({"Properties": {"SandboxId": "RETAIL", "UserTokens": [xbl["Token"]]}, "RelyingParty": "rp://api.minecraftservices.com/", "TokenType": "JWT"}),
    )?;
    if c != 200 {
        return Err(match xsts["XErr"].as_u64() {
            Some(2148916233) => "Ce compte Microsoft n'a pas de profil Xbox, crées-en un sur xbox.com".into(),
            Some(2148916235) => "Xbox Live n'est pas disponible dans ce pays".into(),
            Some(2148916236..=2148916238) => "Ce compte doit être validé par un adulte sur account.microsoft.com".into(),
            _ => odd("Xbox", c),
        });
    }
    let claims = &xsts["DisplayClaims"]["xui"][0];
    let id = format!("XBL3.0 x={};{}", claims["uhs"].as_str().unwrap_or(""), xsts["Token"].as_str().unwrap_or(""));
    let (c, mc) = net::post_json("https://api.minecraftservices.com/authentication/login_with_xbox", &json!({"identityToken": id}))?;
    match c {
        200 => {}
        403 => return Err("Mojang n'a pas encore validé cet identifiant d'appli".into()),
        429 => return Err("Trop de connexions d'affilée, attends quelques minutes".into()),
        _ => return Err(odd("Minecraft", c)),
    }
    let token = mc["access_token"].as_str().ok_or("Réponse de Minecraft incomplète")?.to_string();
    let (c, p) = net::get_auth("https://api.minecraftservices.com/minecraft/profile", &token)?;
    match c {
        200 => {}
        404 => return Err("Ce compte ne possède pas Minecraft Java".into()),
        _ => return Err(odd("Minecraft", c)),
    }
    if let Some(r) = ms["refresh_token"].as_str() {
        store(r)?;
    }
    Ok(Session {
        name: p["name"].as_str().unwrap_or("").into(),
        uuid: p["id"].as_str().unwrap_or("").into(),
        token,
        xuid: claims["xid"].as_str().unwrap_or("").into(),
    })
}

// ---------------------------------------------------------------- jeton enregistré

fn path() -> PathBuf {
    crate::prism::own_dir().join("session.bin")
}

pub fn forget() {
    let _ = std::fs::remove_file(path());
}

fn store(t: &str) -> R<()> {
    keep(&path(), t)
}

fn load() -> Option<String> {
    recall(&path())
}

fn curse_path() -> PathBuf {
    crate::prism::own_dir().join("curseforge.bin")
}
pub fn save_curse_key(k: &str) -> R<()> {
    net::set_curse_key(k);
    if k.trim().is_empty() {
        let _ = std::fs::remove_file(curse_path());
        return Ok(());
    }
    keep(&curse_path(), k.trim())
}
pub fn load_curse_key() {
    net::set_curse_key(&recall(&curse_path()).unwrap_or_default());
}

fn keep(path: &std::path::Path, t: &str) -> R<()> {
    let data = seal(t.as_bytes(), true).ok_or("Windows n'a pas pu chiffrer ce secret")?;
    let _ = path.parent().map(std::fs::create_dir_all);
    crate::prism::write_atomic(path, &data).map_err(|e| net::disk(path, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn recall(path: &std::path::Path) -> Option<String> {
    String::from_utf8(seal(&std::fs::read(path).ok()?, false)?).ok()
}

/// Windows : chiffré avec la session de l'utilisateur (DPAPI), inutilisable copié ailleurs.
#[cfg(windows)]
fn seal(data: &[u8], lock: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::*;
    unsafe {
        let i = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut o = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let (n, z) = (std::ptr::null(), std::ptr::null_mut());
        let ok = if lock {
            CryptProtectData(&i, n, std::ptr::null(), n as _, std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o)
        } else {
            CryptUnprotectData(&i, z, std::ptr::null(), n as _, std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o)
        };
        if ok == 0 {
            return None;
        }
        let v = std::slice::from_raw_parts(o.pbData, o.cbData as usize).to_vec();
        LocalFree(o.pbData as _);
        Some(v)
    }
}
#[cfg(not(windows))]
fn seal(data: &[u8], _: bool) -> Option<Vec<u8>> {
    Some(data.to_vec())
}
