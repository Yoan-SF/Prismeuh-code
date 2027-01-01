//! Quels jeux tournent en ce moment ? Java est lancé avec le dossier de l'instance.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone)]
pub struct Target {
    pub id: String,
    pub dir: PathBuf,
}

#[derive(Default, Clone, PartialEq)]
pub struct Snapshot {
    pub running: HashSet<String>,
    pub prism_open: bool,
    /// launcher officiel ouvert
    pub official_open: bool,
}

pub fn norm(p: &str) -> String {
    let s = p.replace('\\', "/");
    let s = s.strip_prefix("//?/").unwrap_or(&s).trim_end_matches('/').to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

fn matches(dir: &Path, cwd: Option<&Path>, cmd: &[String]) -> bool {
    let d = norm(&dir.to_string_lossy()) + "/";
    cwd.is_some_and(|c| (norm(&c.to_string_lossy()) + "/").starts_with(&d)) || cmd.iter().any(|a| norm(a).contains(&d))
}

fn refresh(sys: &mut System) {
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet).with_cwd(UpdateKind::OnlyIfNotSet).without_tasks(),
    );
}

fn games<'a>(sys: &'a System, targets: &'a [Target]) -> impl Iterator<Item = (&'a Target, &'a sysinfo::Process)> + 'a {
    sys.processes().values().filter(|p| {
        // Mojang renomme parfois son java en MinecraftJava.exe
        let n = p.name().to_string_lossy().to_lowercase();
        n.starts_with("java") || n.starts_with("minecraft")
    }).filter_map(move |p| {
        let cmd: Vec<String> = p.cmd().iter().map(|s| s.to_string_lossy().into_owned()).collect();
        targets.iter().find(|t| matches(&t.dir, p.cwd(), &cmd)).map(|t| (t, p))
    })
}

pub fn snapshot(sys: &mut System, targets: &[Target]) -> Snapshot {
    refresh(sys);
    Snapshot {
        running: games(sys, targets).map(|(t, _)| t.id.clone()).collect(),
        prism_open: open(sys, &["prismlauncher"]),
        official_open: official_open(sys),
    }
}

fn open(sys: &System, names: &[&str]) -> bool {
    sys.processes().values().any(|p| {
        let n = p.name().to_string_lossy().to_lowercase();
        names.iter().any(|x| n.starts_with(x))
    })
}
/// « Minecraft.exe » est le launcher ; Bedrock s'appelle « Minecraft.Windows.exe ».
fn official_open(sys: &System) -> bool {
    open(sys, &["minecraftlauncher", "minecraft-launcher"]) || (cfg!(windows) && sys.processes().values().any(|p| p.name().eq_ignore_ascii_case("minecraft.exe")))
}
pub fn official_open_now() -> bool {
    let mut s = System::new();
    refresh(&mut s);
    official_open(&s)
}

/// Ferme uniquement le jeu de cette instance.
pub fn kill(target: Target) -> bool {
    let mut sys = System::new();
    refresh(&mut sys);
    let t = [target];
    let killed: Vec<bool> = games(&sys, &t).map(|(_, p)| p.kill()).collect();
    !killed.is_empty() && killed.iter().all(|k| *k)
}

pub fn total_ram_gb() -> u32 {
    let mut s = System::new();
    s.refresh_memory();
    (s.total_memory() as f64 / (1u64 << 30) as f64).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_only_its_own_instance() {
        let d = Path::new("/p/instances/Pack");
        assert!(matches(d, None, &["-Djava.library.path=/p/instances/Pack/natives".into()]));
        assert!(matches(d, Some(Path::new("/p/instances/Pack/minecraft")), &[]));
        assert!(!matches(d, Some(Path::new("/p/instances/Pack 2/minecraft")), &["-Djava.library.path=/p/instances/Pack 2/natives".into()]));
    }
}
