// Prismeuh : un launcher Minecraft natif.
// Copyright (C) 2026 Yoan. GPL-3.0-only. Projet indépendant, non affilié à Prism Launcher.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod art;
mod content;
mod engine;
mod migrate;
mod net;
mod packs;
mod prism;
mod run;

use content::{Level, Mod, World};
use net::{Job, R};
use migrate::Found;
use packs::{Hit, Kind, Update};
use prism::{Config, Instance, Store};
use run::{Snapshot, Target};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

slint::include_modules!();

/// Une partie demandée depuis Prismeuh, tant que le jeu n'est pas visible.
enum Launch {
    Preparing,
    Started(Arc<AtomicBool>),
    /// le launcher officiel est ouvert, on attend le clic
    Official(Instant),
}

#[derive(Clone)]
enum ToastAction {
    None,
    Open(PathBuf),
}

struct State {
    cfg: Config,
    store: Store,
    /// tâche en cours et l'instance concernée (vide : aucune)
    job: Option<(Arc<Job>, String)>,
    playing: HashMap<String, Instant>,
    versions: Vec<(String, bool)>,
    hits: Vec<Hit>,
    found: Vec<Found>,
    picked: std::collections::HashSet<usize>,
    updates: Vec<Update>,
    code_url: String,
    all: Vec<Instance>,
    groups: Vec<String>,
    view: Vec<usize>,
    sel: String,
    search: String,
    tiles: Rc<VecModel<Tile>>,
    art: HashMap<String, (Option<PathBuf>, Image, Option<Image>)>,
    wall: Option<PathBuf>,
    worlds_of: String,
    snap: Snapshot,
    launches: HashMap<String, Launch>,
    started: HashMap<String, u64>,
    mods: Vec<(Mod, Option<Image>)>,
    mod_filter: String,
    worlds: Vec<World>,
    shots: Vec<PathBuf>,
    shot_rows: Rc<VecModel<ShotRow>>,
    log: Vec<(Level, String)>,
    log_stamp: u64,
    toast: ToastAction,
    toast_timer: slint::Timer,
}

thread_local! {
    static APP: RefCell<Option<(slint::Weak<App>, State)>> = const { RefCell::new(None) };
}
static HERO_GEN: AtomicU64 = AtomicU64::new(0);
static FIND_GEN: AtomicU64 = AtomicU64::new(0);
static TAB_GEN: AtomicU64 = AtomicU64::new(0);
static SCAN_GEN: AtomicU64 = AtomicU64::new(0);

fn targets() -> &'static Mutex<Vec<Target>> {
    static T: OnceLock<Mutex<Vec<Target>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Emprunte l'état le temps de `f`. Ne jamais appeler `with` depuis `f`.
fn with<R>(f: impl FnOnce(&App, &mut State) -> R) -> Option<R> {
    APP.with(|a| {
        let mut a = a.borrow_mut();
        let (w, s) = a.as_mut()?;
        Some(f(&w.upgrade()?, s))
    })
}
fn post(f: impl FnOnce(&App, &mut State) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with(f);
    });
}

fn rgb(i: &image::RgbImage) -> Image {
    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(i.as_raw(), i.width(), i.height()))
}
fn rgba(i: &image::RgbaImage) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(i.as_raw(), i.width(), i.height()))
}
fn col(c: [u8; 3]) -> slint::Color {
    slint::Color::from_rgb_u8(c[0], c[1], c[2])
}
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}
fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n < 2 { one } else { many })
}

fn ago(ms: i64, now: i64) -> String {
    let m = (now - ms).max(0) / 60_000;
    match m {
        0..=1 => "à l'instant".into(),
        2..=59 => format!("il y a {m} min"),
        60..=1439 => format!("il y a {} h", m / 60),
        1440..=2879 => "hier".into(),
        2880..=43_199 => format!("il y a {} jours", m / 1440),
        43_200..=525_599 => format!("il y a {} mois", m / 43_200),
        _ => format!("il y a {}", plural(m / 525_600, "an", "ans")),
    }
}

fn meta(i: &Instance) -> String {
    let mut v = Vec::new();
    if !i.mc.is_empty() {
        v.push(format!("Minecraft {}", i.mc));
    }
    if !i.loader.is_empty() {
        v.push(i.loader.clone());
    }
    if i.mods > 0 {
        v.push(plural(i.mods as i64, "mod", "mods"));
    }
    v.join(", ")
}

fn played(i: &Instance) -> String {
    if i.last_ms <= 0 {
        return "Jamais lancé".into();
    }
    let t = match i.played_s {
        0..=59 => String::new(),
        60..=5399 => format!("{} min de jeu, ", i.played_s / 60),
        s => format!("{} h de jeu, ", (s + 1800) / 3600),
    };
    let s = format!("{t}dernière partie {}", ago(i.last_ms, now_ms()));
    s[..1].to_uppercase() + &s[1..]
}

impl State {
    fn current(&self) -> Option<&Instance> {
        self.all.iter().find(|i| i.id == self.sel)
    }

    fn run_state(&self, id: &str) -> i32 {
        if self.snap.running.contains(id) {
            2
        } else if self.launches.contains_key(id) {
            1
        } else {
            0
        }
    }

    /// Connexion directe possible, sinon on passe par le launcher officiel.
    fn direct(&self) -> bool {
        !self.cfg.player.is_empty() && account::valid_client_id(&self.cfg.client_id)
    }

    fn status(&self, id: &str) -> String {
        match (self.launches.get(id), &self.job) {
            (Some(Launch::Preparing), Some((j, _))) => j.text(),
            (Some(Launch::Official(_)), _) => "Clique sur Jouer dans le launcher Minecraft".into(),
            _ => "Lancement".into(),
        }
    }

    /// Lance `f` hors de l'interface ; `done` reçoit le résultat. Une seule tâche à la fois.
    fn run_job<T: Send + 'static>(
        &mut self,
        ui: &App,
        owner: &str,
        f: impl FnOnce(&Job) -> R<T> + Send + 'static,
        done: impl FnOnce(&App, &mut State, R<T>) + Send + 'static,
    ) -> bool {
        if self.job.is_some() {
            self.toast(ui, "Une installation est déjà en cours", "", ToastAction::None);
            return false;
        }
        let job = Arc::new(Job::default());
        self.job = Some((job.clone(), owner.into()));
        ui.set_job("Préparation".into());
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&job))).unwrap_or(Err("Erreur interne".into()));
            post(move |ui, s| {
                s.job = None;
                ui.set_job("".into());
                ui.set_blocked(model(vec![]));
                done(ui, s, r);
            });
        });
        true
    }

    fn fail(&mut self, ui: &App, e: &str) {
        if e != net::CANCELLED {
            self.toast(ui, e, "", ToastAction::None);
        }
    }

    fn toast(&mut self, ui: &App, text: &str, action: &str, a: ToastAction) {
        ui.set_toast(text.into());
        ui.set_toast_action(action.into());
        self.toast = a;
        self.toast_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(if action.is_empty() { 7 } else { 20 }), || {
            with(|ui, _| ui.set_toast("".into()));
        });
    }

    fn rebuild(&mut self, ui: &App) {
        let g = ui.get_group().max(0) as usize;
        let group = if g == 0 { None } else { self.groups.get(g).cloned() };
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(Into::into).collect();
        self.view = (0..self.all.len())
            .filter(|&k| {
                let i = &self.all[k];
                let hay = format!("{} {} {} {}", i.name, i.mc, i.loader, i.group).to_lowercase();
                group.as_ref().is_none_or(|g| *g == i.group) && words.iter().all(|w| hay.contains(w))
            })
            .collect();
        let rows: Vec<Tile> = self.view.iter().map(|&k| self.tile(&self.all[k])).collect();
        self.tiles.set_vec(rows);
        let at = self.view.iter().position(|&k| self.all[k].id == self.sel);
        match (at, self.view.first()) {
            (Some(p), _) => {
                ui.set_selected(p as i32);
                self.show_current(ui);
            }
            (None, Some(_)) => self.select(ui, 0),
            (None, None) => ui.set_selected(-1),
        }
    }

    fn tile(&self, i: &Instance) -> Tile {
        let art = self.art.get(&i.id);
        Tile {
            id: i.id.as_str().into(),
            name: i.name.as_str().into(),
            art: art.map(|a| a.1.clone()).unwrap_or_default(),
            icon: art.and_then(|a| a.2.clone()).unwrap_or_default(),
            has_icon: art.is_some_and(|a| a.2.is_some()),
            running: self.snap.running.contains(&i.id),
        }
    }

    fn refresh_tile(&self, id: &str) {
        if let (Some(row), Some(i)) = (self.tiles.iter().position(|t| t.id == id), self.all.iter().find(|i| i.id == id)) {
            self.tiles.set_row_data(row, self.tile(i));
        }
    }

    fn select(&mut self, ui: &App, row: usize) {
        let Some(&k) = self.view.get(row) else { return };
        ui.set_selected(row as i32);
        if self.sel == self.all[k].id {
            return;
        }
        self.sel = self.all[k].id.clone();
        self.show_current(ui);
        self.load_hero();
    }

    fn show_current(&mut self, ui: &App) {
        let Some(i) = self.current() else {
            ui.set_current(Current::default());
            return;
        };
        let old = ui.get_current();
        let keep = self.worlds_of == i.id;
        ui.set_current(Current {
            id: i.id.as_str().into(),
            name: i.name.as_str().into(),
            meta: meta(i).into(),
            played: played(i).into(),
            world: if keep { old.world } else { SharedString::new() },
            world_folder: if keep { old.world_folder } else { SharedString::new() },
            state: self.run_state(&i.id),
            status: self.status(&i.id).into(),
        });
        ui.set_has_loader(!i.loader_uid.is_empty() && !i.custom);
        ui.set_current_group(i.group.as_str().into());
        ui.set_jvm(i.jvm_args.join(" ").into());
        ui.set_ours(i.ours());
        ui.set_quick_play(i.quick_play() && self.direct());
        ui.set_folder(i.dir.to_string_lossy().as_ref().into());
    }

    /// Fond, couleurs et dernier monde de l'instance choisie, hors du thread de l'interface.
    fn load_hero(&mut self) {
        let Some(i) = self.current().cloned() else { return };
        let gen = HERO_GEN.fetch_add(1, SeqCst) + 1;
        let wall = self.cfg.wallpapers.get(&i.id).cloned();
        std::thread::spawn(move || {
            // laisse passer les flèches maintenues enfoncées
            std::thread::sleep(Duration::from_millis(45));
            let stale = || HERO_GEN.load(SeqCst) != gen;
            if stale() {
                return;
            }
            let src = wall.filter(|p| p.is_file()).or_else(|| i.screenshots().into_iter().next());
            let h = art::hero(src.as_deref(), &i.name);
            if stale() {
                return;
            }
            let id = i.id.clone();
            post(move |ui, s| {
                if HERO_GEN.load(SeqCst) != gen {
                    return;
                }
                s.wall = src;
                let (sharp, blur) = (rgb(&h.sharp), rgb(&h.blur));
                if ui.get_front_b() {
                    ui.set_sharp_a(sharp);
                    ui.set_blur_a(blur);
                    ui.set_front_b(false);
                } else {
                    ui.set_sharp_b(sharp);
                    ui.set_blur_b(blur);
                    ui.set_front_b(true);
                }
                let t = ui.global::<Theme>();
                t.set_base(col(h.palette.base));
                t.set_accent(col(h.palette.accent));
                t.set_ink(col(h.palette.ink));
                t.set_text(col(h.palette.text));
                tint_titlebar(ui, h.palette.base, h.palette.text);
            });
            let world = if i.quick_play() { content::worlds(&i.game).into_iter().next() } else { None };
            post(move |ui, s| {
                if s.sel == id {
                    let mut c = ui.get_current();
                    c.world = world.as_ref().map_or("", |w| &w.name).into();
                    c.world_folder = world.as_ref().map_or("", |w| &w.folder).into();
                    s.worlds_of = id;
                    ui.set_current(c);
                }
            });
        });
    }

    fn load_tiles(&self) {
        let p = self.store.clone();
        for i in self.all.iter().cloned() {
            let (p, wall) = (p.clone(), self.cfg.wallpapers.get(&i.id).cloned());
            let known = self.art.get(&i.id).map(|a| a.0.clone());
            rayon::spawn(move || {
                let src = wall.filter(|p| p.is_file()).or_else(|| i.screenshots().into_iter().next());
                if known.as_ref() == Some(&src) {
                    return;
                }
                let t = art::tile(src.as_deref(), &i.name);
                let icon = p.icon_file(&i.icon_key).and_then(|f| {
                    let r = image::ImageReader::open(f).ok()?.with_guessed_format().ok()?;
                    Some(r.decode().ok()?.thumbnail(96, 96).to_rgba8())
                });
                post(move |_, s| {
                    s.art.insert(i.id.clone(), (src, rgb(&t), icon.as_ref().map(rgba)));
                    s.refresh_tile(&i.id);
                });
            });
        }
    }

    fn scan(&self) {
        let cfg = self.cfg.clone();
        let gen = SCAN_GEN.fetch_add(1, SeqCst) + 1;
        std::thread::spawn(move || {
            let store = prism::locate(&cfg);
            let all = store.instances();
            *targets().lock().unwrap() = all.iter().map(|i| Target { id: i.id.clone(), dir: i.dir.clone() }).collect();
            post(move |ui, s| {
                if SCAN_GEN.load(SeqCst) != gen {
                    return;
                }
                let group = s.groups.get(ui.get_group().max(0) as usize).cloned();
                ui.set_prism_dir(match &store.prism {
                    Some(p) => format!("Tes instances Prism sont lues dans {}. Tu peux désinstaller Prism, mais garde ce dossier.", p.display()),
                    None => "Aucun dossier Prism trouvé.".into(),
                }.into());
                s.store = store;
                s.all = all;
                let mut g: Vec<String> = s.all.iter().map(|i| i.group.clone()).filter(|g| !g.is_empty()).collect();
                g.sort_by_key(|g| g.to_lowercase());
                g.dedup();
                g.insert(0, "Toutes".into());
                ui.set_group(group.and_then(|x| g.iter().position(|y| *y == x)).unwrap_or(0) as i32);
                ui.set_groups(model(g.iter().map(|g| g.as_str().into()).collect()));
                s.groups = g;
                s.rebuild(ui);
                ui.set_loaded(true);
                s.load_tiles();
                s.load_hero_if_needed();
            });
        });
    }

    fn load_hero_if_needed(&mut self) {
        if HERO_GEN.load(SeqCst) == 0 {
            self.load_hero();
        }
    }

    fn launch(&mut self, ui: &App, world: Option<&str>) {
        let Some(i) = self.current().cloned() else { return };
        // recherche sans résultat : Entrée ne doit pas lancer une instance invisible
        let hidden = !self.view.iter().any(|&k| self.all[k].id == i.id);
        if hidden || self.run_state(&i.id) != 0 {
            return;
        }
        let total = run::total_ram_gb();
        let ram = i.ram.or(self.store.global_ram()).unwrap_or_else(|| i.auto_ram(total));
        let (id, owner) = (i.id.clone(), i.id.clone());
        let started = if self.direct() {
            let (client, world) = (self.cfg.client_id.clone(), world.map(String::from));
            self.run_job(
                ui,
                &owner,
                move |job| {
                    job.step("Connexion")?;
                    let who = session(&client)?;
                    let ready = engine::prepare_full(&i, ram, &who, world.as_deref(), job)?;
                    job.check()?;
                    engine::start(&i, ready)
                },
                move |ui, s, r| {
                    match r {
                        Ok(child) => {
                            s.launches.insert(id.clone(), Launch::Started(child));
                        }
                        Err(e) => {
                            s.launches.remove(&id);
                            s.fail(ui, &e);
                        }
                    }
                    s.show_current(ui);
                },
            )
        } else {
            self.run_job(
                ui,
                &owner,
                move |job| {
                    let v = engine::prepare_version(&i, job)?;
                    std::fs::create_dir_all(&i.game).map_err(|e| net::disk(&i.game, e))?;
                    job.check()?;
                    engine::official_profile(&i, &v, ram, now_ms() / 1000, run::official_open_now())?;
                    engine::open_official()
                },
                move |ui, s, r| {
                    match r {
                        Ok(()) => {
                            s.launches.insert(id.clone(), Launch::Official(Instant::now()));
                        }
                        Err(e) => {
                            s.launches.remove(&id);
                            s.fail(ui, &e);
                        }
                    }
                    s.show_current(ui);
                },
            )
        };
        if started {
            self.launches.insert(self.sel.clone(), Launch::Preparing);
            self.started.insert(self.sel.clone(), (now_ms() / 1000) as u64);
            self.show_current(ui);
        }
    }

    fn on_snapshot(&mut self, ui: &App, snap: Snapshot) {
        let ended: Vec<String> = self.snap.running.difference(&snap.running).cloned().collect();
        let changed = snap.running != self.snap.running;
        self.snap = snap;
        let running = self.snap.running.clone();
        let mut gave_up = Vec::new();
        let before = self.launches.len();
        let mut begun = Vec::new();
        self.launches.retain(|id, l| {
            if matches!(l, Launch::Preparing) {
                return true;
            }
            if running.contains(id) {
                begun.push(id.clone());
                return false;
            }
            match l {
                Launch::Started(over) => {
                    let over = over.load(SeqCst);
                    if over {
                        gave_up.push(id.clone());
                    }
                    !over
                }
                Launch::Official(t) => t.elapsed() < Duration::from_secs(900),
                Launch::Preparing => true,
            }
        });
        for id in begun {
            self.playing.insert(id.clone(), Instant::now());
            if let (false, Some(i)) = (self.snap.prism_open, self.all.iter_mut().find(|i| i.id == id)) {
                i.last_ms = now_ms();
                let _ = i.mark_started(i.last_ms);
            }
        }
        for id in &ended {
            let (Some(t), false) = (self.playing.remove(id), self.snap.prism_open) else { continue };
            if let Some(i) = self.all.iter().find(|i| i.id == *id) {
                let _ = i.add_playtime(t.elapsed().as_secs() as i64);
            }
        }
        if changed || self.launches.len() != before {
            for t in self.tiles.iter().map(|t| t.id.to_string()).collect::<Vec<_>>() {
                self.refresh_tile(&t);
            }
            self.show_current(ui);
        }
        for id in ended.iter().chain(&gave_up) {
            let since = self.started.remove(id).unwrap_or(u64::MAX);
            let Some(i) = self.all.iter().find(|i| i.id == *id).cloned() else { continue };
            if let Some(r) = content::crash_since(&i.game, since) {
                self.toast(ui, &format!("{} a planté", i.name), "Voir le rapport", ToastAction::Open(r));
            } else if gave_up.contains(id) {
                self.toast(ui, "Le jeu s'est fermé tout de suite", "Voir pourquoi", ToastAction::Open(engine::output_log(&i)));
            }
        }
        if !ended.is_empty() {
            self.scan();
        }
        if ui.get_tab() == 3 {
            self.load_log(false);
        }
    }

    // ------------------------------------------------------------ onglets

    fn open_tab(&mut self, ui: &App, tab: i32) {
        let gen = TAB_GEN.fetch_add(1, SeqCst) + 1;
        let Some(i) = self.current().cloned() else { return };
        let fresh = move || TAB_GEN.load(SeqCst) == gen;
        ui.set_loading_tab(true);
        match tab {
            0 => {
                self.mods.clear();
                self.mod_filter.clear();
                self.updates.clear();
                ui.set_updates(0);
                self.show_mods(ui);
                ui.set_mods_count("Lecture".into());
                let kind = ui.get_kind().clamp(0, 2) as usize;
                std::thread::spawn(move || {
                    let m = content::items(&i.game, kind);
                    post(move |ui, s| {
                        if fresh() {
                            s.mods = m.into_iter().map(|mut m| { let ic = m.icon.take().as_ref().map(rgba); (m, ic) }).collect();
                            ui.set_loading_tab(false);
                            s.show_mods(ui);
                        }
                    });
                });
            }
            1 => {
                ui.set_worlds(model(vec![]));
                std::thread::spawn(move || {
                    let w = content::worlds(&i.game);
                    post(move |ui, s| {
                        if !fresh() {
                            return;
                        }
                        let now = now_ms();
                        ui.set_worlds(model(
                            w.iter()
                                .enumerate()
                                .map(|(k, w)| WorldRow {
                                    index: k as i32,
                                    name: w.name.as_str().into(),
                                    detail: [w.mode.clone(), format!("joué {}", ago(w.last_ms, now))]
                                        .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ").into(),
                                    icon: w.icon.as_ref().map(rgba).unwrap_or_default(),
                                    has_icon: w.icon.is_some(),
                                })
                                .collect(),
                        ));
                        ui.set_loading_tab(false);
                        s.worlds = w;
                    });
                });
            }
            2 => {
                self.shots = i.screenshots();
                self.shots.truncate(300);
                self.show_shots(ui);
                ui.set_loading_tab(false);
                for (k, p) in self.shots.iter().cloned().enumerate() {
                    rayon::spawn(move || {
                        if !fresh() {
                            return;
                        }
                        let Some(img) = art::load_scaled(&p, 480, 270) else { return };
                        post(move |_, s| {
                            if !fresh() {
                                return;
                            }
                            if let Some(mut r) = s.shot_rows.row_data(k / 3) {
                                let c = match k % 3 { 0 => &mut r.a, 1 => &mut r.b, _ => &mut r.c };
                                c.art = rgb(&img);
                                c.ready = true;
                                s.shot_rows.set_row_data(k / 3, r);
                            }
                        });
                    });
                }
            }
            3 => {
                self.log.clear();
                self.show_log(ui);
                self.load_log(true);
            }
            4 => {
                ui.set_loading_tab(false);
                let g = self.store.global_ram();
                let auto = i.auto_ram(run::total_ram_gb());
                let gb = |m: u32| (m as f32 / 102.4).round() / 10.0;
                ui.set_ram_own(i.ram.is_some());
                ui.set_ram(gb(i.ram.or(g).unwrap_or(auto)).max(2.0));
                ui.set_ram_global(match g {
                    Some(m) => format!("{} Go, repris de tes réglages Prism.", gb(m).to_string().replace('.', ",")).into(),
                    None => format!("{} Go, choisis selon tes mods et ton PC.", gb(auto)).into(),
                });
            }
            12 => {
                ui.set_loading_tab(false);
                self.detect(ui, None);
            }
            10 => {
                ui.set_loading_tab(false);
                if self.versions.is_empty() {
                    ui.set_versions_error("".into());
                    std::thread::spawn(|| {
                        let r = engine::mc_versions();
                        post(|ui, s| match r {
                            Ok(v) => {
                                s.versions = v;
                                s.show_versions(ui, "");
                                if let (true, Some(v)) = (ui.get_new_mc().is_empty(), ui.get_versions().row_data(0)) {
                                    ui.set_new_mc(v);
                                }
                            }
                            Err(e) => ui.set_versions_error(e.into()),
                        });
                    });
                } else {
                    self.show_versions(ui, "");
                }
            }
            _ => ui.set_loading_tab(false),
        }
    }

    /// Versions stables ; les snapshots n'apparaissent que si on les cherche.
    fn show_versions(&self, ui: &App, q: &str) {
        let q = q.trim().to_lowercase();
        ui.set_versions(model(self.versions.iter().filter(|(v, stable)| if q.is_empty() { *stable } else { v.contains(&q) }).map(|(v, _)| v.as_str().into()).collect()));
    }

    /// Cherche les instances des autres launchers.
    fn detect(&mut self, ui: &App, extra: Option<PathBuf>) {
        ui.set_found(model(vec![]));
        ui.set_detecting(true);
        let (store, done) = (self.store.clone(), self.cfg.migrated.clone());
        std::thread::spawn(move || {
            let (mut f, errors) = migrate::detect(&store, extra.as_deref());
            f.retain(|f| !done.contains(&f.i.dir));
            post(move |ui, s| {
                ui.set_detecting(false);
                s.picked = (0..f.len()).collect();
                s.found = f;
                s.show_found(ui);
                if let Some(e) = errors.first() {
                    s.fail(ui, e);
                }
            });
        });
    }

    fn show_found(&self, ui: &App) {
        ui.set_found(model(self.found.iter().enumerate().map(|(k, f)| FoundRow {
            index: k as i32,
            name: f.i.name.as_str().into(),
            detail: [f.app.name().to_string(), if f.i.mc.is_empty() { String::new() } else { format!("Minecraft {}", f.i.mc) }, f.i.loader.clone(), migrate::size(f.size)]
                .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ").into(),
            picked: self.picked.contains(&k),
        }).collect()));
        self.count_found(ui);
    }

    fn count_found(&self, ui: &App) {
        let total: u64 = self.picked.iter().filter_map(|k| self.found.get(*k)).map(|f| f.size).sum();
        ui.set_found_count(self.picked.len() as i32);
        ui.set_found_size(migrate::size(total).into());
    }

    /// Recherche dans un catalogue, avec un petit délai pour ne pas partir à chaque lettre.
    fn find(&mut self, ui: &App, q: String) {
        let mods = ui.get_tab() == 0;
        let kind = if mods { Kind::of(ui.get_kind()) } else { Kind::Pack };
        let curse = ui.get_source() == 1;
        let gen = FIND_GEN.fetch_add(1, SeqCst) + 1;
        let fresh = move || FIND_GEN.load(SeqCst) == gen;
        if curse && !net::has_curse_key() {
            ui.set_hits(model(vec![]));
            ui.set_searching(false);
            return;
        }
        ui.set_searching(true);
        if q.is_empty() {
            ui.set_hits(model(vec![]));
        }
        let with = self.current().filter(|_| mods).map(|i| (packs::LOADERS.iter().find(|l| l.1 == i.loader_uid).map_or("", |l| l.2), i.mc.clone()));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(if q.is_empty() { 0 } else { 300 }));
            if !fresh() {
                return;
            }
            let r = packs::search(curse, kind, q.trim(), with.as_ref().map(|(l, m)| (*l, m.as_str())));
            let urls: Vec<String> = r.iter().flatten().map(|h| h.icon_url.clone()).collect();
            post(move |ui, s| {
                if !fresh() {
                    return;
                }
                ui.set_searching(false);
                match r {
                    Ok(h) => {
                        ui.set_hits(model(h.iter().enumerate().map(|(k, h)| HitRow {
                            index: k as i32,
                            title: h.title.as_str().into(),
                            about: h.about.as_str().into(),
                            downloads: format!("{} téléchargements", short(h.downloads)).into(),
                            ..Default::default()
                        }).collect()));
                        s.hits = h;
                    }
                    Err(e) => s.fail(ui, &e),
                }
            });
            for (k, u) in urls.into_iter().enumerate() {
                rayon::spawn(move || {
                    if !fresh() {
                        return;
                    }
                    let Some(i) = packs::icon(&u) else { return };
                    post(move |ui, _| {
                        let m = ui.get_hits();
                        if let (true, Some(mut r)) = (fresh(), m.row_data(k)) {
                            r.icon = rgba(&i);
                            r.has_icon = true;
                            m.set_row_data(k, r);
                        }
                    });
                });
            }
        });
    }

    fn show_mods(&self, ui: &App) {
        let f = self.mod_filter.to_lowercase();
        ui.set_mods(model(
            self.mods
                .iter()
                .enumerate()
                .filter(|(_, (m, _))| f.is_empty() || m.name.to_lowercase().contains(&f) || m.about.to_lowercase().contains(&f))
                .map(|(k, (m, icon))| mod_row(k, m, icon))
                .collect(),
        ));
        self.count_mods(ui);
    }

    fn count_mods(&self, ui: &App) {
        let off = self.mods.iter().filter(|m| !m.0.enabled).count();
        let (one, many) = [("mod", "mods"), ("pack de textures", "packs de textures"), ("shader", "shaders")][ui.get_kind().clamp(0, 2) as usize];
        let mut t = plural(self.mods.len() as i64, one, many);
        if off > 0 {
            t += &format!(", {}", plural(off as i64, "désactivé", "désactivés"));
        }
        ui.set_mods_count(t.into());
    }

    fn show_shots(&mut self, ui: &App) {
        let shot = |k: usize| Shot {
            index: k as i32,
            chosen: self.shots.get(k).is_some_and(|p| Some(p) == self.wall.as_ref()),
            ..Default::default()
        };
        let n = self.shots.len();
        self.shot_rows = Rc::new(VecModel::from(
            (0..n.div_ceil(3)).map(|r| ShotRow { a: shot(r * 3), b: shot(r * 3 + 1), c: shot(r * 3 + 2), n: (n - r * 3).min(3) as i32 }).collect::<Vec<_>>(),
        ));
        ui.set_shots(self.shot_rows.clone().into());
    }

    fn mark_wall(&self) {
        for k in 0..self.shot_rows.row_count() {
            let Some(mut r) = self.shot_rows.row_data(k) else { continue };
            for c in [&mut r.a, &mut r.b, &mut r.c] {
                c.chosen = self.shots.get(c.index as usize).is_some_and(|p| Some(p) == self.wall.as_ref());
            }
            self.shot_rows.set_row_data(k, r);
        }
    }

    fn load_log(&mut self, force: bool) {
        let Some(i) = self.current().cloned() else { return };
        let gen = TAB_GEN.load(SeqCst);
        let last = self.log_stamp;
        std::thread::spawn(move || {
            let p = content::log_path(&i.game);
            let len = std::fs::metadata(&p).map_or(0, |m| m.len());
            let stamp = len ^ (prism::mtime(&p) << 24);
            if !force && stamp == last {
                return;
            }
            let l = content::read_log(&i.game);
            post(move |ui, s| {
                if TAB_GEN.load(SeqCst) == gen {
                    s.log = l;
                    s.log_stamp = stamp;
                    ui.set_loading_tab(false);
                    s.show_log(ui);
                }
            });
        });
    }

    fn show_log(&self, ui: &App) {
        let only = ui.get_log_errors();
        let rows: Vec<LogRow> = self
            .log
            .iter()
            .filter(|(l, _)| !only || *l != Level::Info)
            .map(|(l, t)| LogRow { text: t.as_str().into(), level: *l as i32 })
            .collect();
        ui.set_log(model(rows));
        // après la mise en page, sinon la hauteur du contenu n'est pas encore connue
        slint::Timer::single_shot(Duration::from_millis(30), || {
            if let Some(ui) = APP.with(|a| a.borrow().as_ref().and_then(|a| a.0.upgrade())) {
                ui.invoke_log_to_end();
            }
        });
    }
}

/// Ouvre la nouvelle instance une fois créée.
fn created(ui: &App, s: &mut State, r: R<PathBuf>) {
    match r {
        Ok(d) => {
            s.sel = d.file_name().unwrap_or_default().to_string_lossy().into_owned();
            s.search.clear();
            ui.set_group(0);
            ui.set_new_name("".into());
            ui.set_tab(-1);
            s.scan();
            HERO_GEN.store(0, SeqCst);
            s.wall = None;
        }
        Err(e) => s.fail(ui, &e),
    }
}

fn short(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1000..=999_999 => format!("{} k", n / 1000),
        _ => format!("{:.1} M", n as f64 / 1e6).replace('.', ","),
    }
}

/// Le jeton Minecraft dure 24 h : inutile de refaire toute la connexion à chaque partie.
fn session_cache() -> &'static Mutex<Option<(Instant, account::Session)>> {
    static C: OnceLock<Mutex<Option<(Instant, account::Session)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}
fn session(client: &str) -> R<account::Session> {
    if let Some((t, s)) = &*session_cache().lock().unwrap() {
        if t.elapsed() < Duration::from_secs(12 * 3600) {
            return Ok(s.clone());
        }
    }
    let s = account::resume(client)?;
    *session_cache().lock().unwrap() = Some((Instant::now(), s.clone()));
    Ok(s)
}

fn mod_row(k: usize, m: &Mod, icon: &Option<Image>) -> ModRow {
    ModRow {
        index: k as i32,
        name: m.name.as_str().into(),
        version: m.version.as_str().into(),
        about: m.about.as_str().into(),
        enabled: m.enabled,
        update: false,
        icon: icon.clone().unwrap_or_default(),
        has_icon: icon.is_some(),
    }
}

fn open_path(p: &Path) {
    if let Err(e) = open::that_detached(p) {
        eprintln!("ouverture de {} : {e}", p.display());
    }
}

#[cfg(windows)]
fn tint_titlebar(ui: &App, base: [u8; 3], text: [u8; 3]) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let h = ui.window().window_handle();
    let Ok(h) = h.window_handle() else { return };
    if let RawWindowHandle::Win32(w) = h.as_raw() {
        let set = |attr: u32, v: u32| unsafe {
            // DWM ignore les attributs qu'il ne connaît pas (Windows 10).
            DwmSetWindowAttribute(w.hwnd.get() as _, attr as _, (&raw const v).cast(), 4);
        };
        let bgr = |c: [u8; 3]| c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16;
        set(20, 1); // barre sombre
        set(35, bgr(base)); // couleur de la barre
        set(36, bgr(text)); // couleur du titre
    }
}
#[cfg(not(windows))]
fn tint_titlebar(_: &App, _: [u8; 3], _: [u8; 3]) {}

#[cfg(any(windows, target_os = "macos"))]
fn pick(folder: bool) -> Option<PathBuf> {
    let d = rfd::FileDialog::new();
    if folder {
        d.set_title("Dossier du launcher ou de ses instances").pick_folder()
    } else {
        d.set_title("Choisis un modpack").add_filter("Modpack", &["mrpack", "zip"]).pick_file()
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn pick(folder: bool) -> Option<PathBuf> {
    std::env::var_os(if folder { "PRISME_DOSSIER" } else { "PRISME_FICHIER" }).map(Into::into)
}

/// La boîte de dialogue tourne hors de tout emprunt de l'état.
fn choose_dir() {
    std::thread::spawn(|| {
        let Some(p) = pick(true) else { return };
        post(move |ui, s| {
            let Some(d) = prism::resolve_chosen(&p) else {
                s.toast(ui, "Ce dossier ne contient pas d'instances Prism", "", ToastAction::None);
                return;
            };
            s.cfg.prism_dir = Some(d);
            let _ = s.cfg.save();
            s.scan();
        });
    });
}

fn wire(ui: &App) {
    ui.on_search(|t| { with(|ui, s| { s.search = t.into(); s.rebuild(ui); }); });
    ui.on_pick_group(|g| { with(|ui, s| { ui.set_group(g); s.rebuild(ui); }); });
    ui.on_select(|r| { with(|ui, s| s.select(ui, r.max(0) as usize)); });
    ui.on_play(|| { with(|ui, s| s.launch(ui, None)); });
    ui.on_play_world(|w| { with(|ui, s| s.launch(ui, Some(&w))); });
    ui.on_play_world_row(|k| {
        with(|ui, s| {
            if let Some(f) = s.worlds.get(k as usize).map(|w| w.folder.clone()) {
                s.launch(ui, Some(&f));
            }
        });
    });
    ui.on_stop(|| {
        with(|_, s| {
            let Some(i) = s.current() else { return };
            let t = Target { id: i.id.clone(), dir: i.dir.clone() };
            std::thread::spawn(move || {
                if !run::kill(t) {
                    post(|ui, s| s.toast(ui, "Impossible de fermer le jeu, passe par le gestionnaire des tâches", "", ToastAction::None));
                }
            });
        });
    });
    ui.on_open_tab(|t| { with(|ui, s| s.open_tab(ui, t)); });
    ui.on_filter_mods(|t| { with(|ui, s| { s.mod_filter = t.into(); s.show_mods(ui); }); });
    ui.on_toggle_mod(|k| {
        with(|ui, s| {
            let Some((m, _)) = s.mods.get_mut(k as usize) else { return };
            match content::toggle_mod(&m.path) {
                Ok(p) => {
                    m.path = p;
                    m.enabled = !m.enabled;
                    let (m, ic) = &s.mods[k as usize];
                    let rows = ui.get_mods();
                    if let Some(r) = rows.iter().position(|r| r.index == k) {
                        rows.set_row_data(r, mod_row(k as usize, m, ic));
                    }
                    s.count_mods(ui);
                }
                Err(e) => s.toast(ui, &format!("Impossible de renommer ce mod : {e}"), "", ToastAction::None),
            }
        });
    });
    ui.on_open_world(|k| { with(|_, s| s.worlds.get(k as usize).map(|w| open_path(&w.path))); });
    ui.on_open_shot(|k| { with(|_, s| s.shots.get(k as usize).map(|p| open_path(p))); });
    ui.on_choose_shot(|k| {
        with(|ui, s| {
            let Some(p) = s.shots.get(k as usize).cloned() else { return };
            s.wall = Some(p.clone());
            s.cfg.wallpapers.insert(s.sel.clone(), p);
            if let Err(e) = s.cfg.save() {
                s.toast(ui, &format!("Le choix du fond n'a pas pu être enregistré : {e}"), "", ToastAction::None);
            }
            s.mark_wall();
            s.load_hero();
            s.load_tiles();
        });
    });
    ui.on_filter_log(|| { with(|ui, s| s.show_log(ui)); });
    ui.on_open_log(|| { with(|_, s| s.current().map(|i| open_path(&content::log_path(&i.game)))); });
    ui.on_open_folder(|| { with(|_, s| s.current().map(|i| open_path(&i.dir))); });
    ui.on_open_mods(|| {
        with(|ui, s| {
            s.current().map(|i| {
                let d = i.game.join(content::FOLDERS[ui.get_kind().clamp(0, 2) as usize]);
                let _ = std::fs::create_dir_all(&d);
                open_path(&d)
            })
        });
    });
    ui.on_cancel_job(|| {
        with(|ui, s| {
            if let Some((j, _)) = &s.job {
                j.cancel.store(true, SeqCst);
            }
            if matches!(s.launches.get(&s.sel), Some(Launch::Official(_))) {
                s.launches.remove(&s.sel.clone());
                s.show_current(ui);
            }
        });
    });
    ui.on_filter_versions(|q| { with(|ui, s| s.show_versions(ui, &q)); });
    ui.on_create(|| {
        with(|ui, s| {
            let mc = ui.get_new_mc().to_string();
            if mc.is_empty() || s.job.is_some() {
                return;
            }
            let typed = ui.get_new_name().trim().to_string();
            let name = if typed.is_empty() { format!("Minecraft {mc}") } else { typed };
            let uid = packs::LOADERS[ui.get_new_loader().clamp(0, 4) as usize].1;
            s.run_job(ui, "", move |j| packs::create(&name, &mc, uid, j), created);
        });
    });
    ui.on_find(|q| { with(|ui, s| s.find(ui, q.into())); });
    ui.on_install_pack(|k| {
        with(|ui, s| {
            if let Some(h) = s.hits.get(k as usize).cloned() {
                s.run_job(ui, "", move |j| packs::install_pack(&h, j), created);
            }
        });
    });
    ui.on_import_pack(|| {
        std::thread::spawn(|| {
            let Some(p) = pick(false) else { return };
            post(move |ui, s| {
                s.run_job(ui, "", move |j| packs::import(&p, None, None, j), created);
            });
        });
    });
    ui.on_add_mod(|k| {
        with(|ui, s| {
            let (Some(h), Some(i)) = (s.hits.get(k as usize).cloned(), s.current().cloned()) else { return };
            let title = h.title.clone();
            let kind = Kind::of(ui.get_kind());
            let gen = FIND_GEN.load(SeqCst);
            s.run_job(ui, "", move |j| packs::add(&i, &h, kind, j), move |ui, s, r| {
                if matches!(&r, Ok(_)) || matches!(&r, Err(e) if e.contains("déjà installé")) {
                    let m = ui.get_hits();
                    if let (true, Some(mut row)) = (FIND_GEN.load(SeqCst) == gen, m.row_data(k as usize)) {
                        row.done = true;
                        m.set_row_data(k as usize, row);
                    }
                }
                match r {
                    Ok(n) => {
                        let more = if n > 1 { format!(", avec {}", plural(n as i64 - 1, "mod requis", "mods requis")) } else { String::new() };
                        s.toast(ui, &format!("{title} ajouté{more}"), "", ToastAction::None);
                        s.scan();
                    }
                    Err(e) => s.fail(ui, &e),
                }
            });
        });
    });
    ui.on_check_updates(|| {
        with(|ui, s| {
            let Some(i) = s.current().cloned() else { return };
            let kind = Kind::of(ui.get_kind());
            let id = i.id.clone();
            s.run_job(ui, "", move |j| packs::check_updates(&i, kind, j), move |ui, s, r| match r {
                Ok(u) if s.sel != id => drop(u),
                Ok(u) => {
                    ui.set_updates(u.len() as i32);
                    let rows = ui.get_mods();
                    for (k, r) in rows.iter().enumerate().collect::<Vec<_>>() {
                        if s.mods.get(r.index as usize).is_some_and(|m| u.iter().any(|u| u.old == m.0.path)) {
                            rows.set_row_data(k, ModRow { update: true, ..r });
                        }
                    }
                    if u.is_empty() {
                        s.toast(ui, if net::has_curse_key() { "Tout est à jour" } else { "Tout est à jour côté Modrinth (CurseForge demande ta clé)" }, "", ToastAction::None);
                    }
                    s.updates = u;
                }
                Err(e) => s.fail(ui, &e),
            });
        });
    });
    ui.on_apply_updates(|| {
        with(|ui, s| {
            if s.run_state(&s.sel) != 0 {
                s.toast(ui, "Ferme le jeu avant de mettre à jour", "", ToastAction::None);
                return;
            }
            let list = s.updates.clone();
            s.run_job(ui, "", move |j| packs::apply_updates(list, j), |ui, s, r| {
                match r {
                    Ok(n) => s.toast(ui, &format!("{}, anciens fichiers dans la corbeille", plural(n as i64, "mise à jour faite", "mises à jour faites")), "", ToastAction::None),
                    Err(e) => s.fail(ui, &e),
                }
                if ui.get_tab() == 0 && !ui.get_adding() {
                    s.open_tab(ui, 0);
                }
            });
        });
    });
    ui.on_remove_mod(|k| {
        with(|ui, s| {
            let Some(p) = s.mods.get(k as usize).map(|m| m.0.path.clone()) else { return };
            std::thread::spawn(move || {
                let ok = trash::delete(&p).is_ok();
                post(move |ui, s| {
                    if ok {
                        s.toast(ui, &format!("{} est dans la corbeille", p.file_name().unwrap_or_default().to_string_lossy()), "", ToastAction::None);
                    } else {
                        s.toast(ui, "Suppression impossible, le fichier est utilisé", "", ToastAction::None);
                    }
                    if ui.get_tab() == 0 && !ui.get_adding() {
                        s.open_tab(ui, 0);
                    }
                    s.scan();
                });
            });
            let _ = ui;
        });
    });
    ui.on_save_curse_key(|k| {
        with(|ui, s| {
            if let Err(e) = account::save_curse_key(&k) {
                s.fail(ui, &e);
            }
            ui.set_has_key(net::has_curse_key());
            s.find(ui, String::new());
        });
    });
    ui.on_ask_curse_key(|| {
        let _ = open::that_detached("https://support.curseforge.com/support/solutions/articles/9000208346-about-the-curseforge-api-and-how-to-apply-for-a-key");
    });
    ui.on_skip_blocked(|| { with(|_, s| { if let Some((j, _)) = &s.job { j.skip.store(true, SeqCst); } }); });
    ui.on_open_blocked(|k| {
        with(|_, s| {
            let Some((j, _)) = &s.job else { return };
            if let Some(b) = j.blocked.lock().unwrap().get(k as usize) {
                let _ = open::that_detached(&b.page);
            }
        });
    });
    ui.on_pick_found(|k| {
        with(|ui, s| {
            let k = k as usize;
            if !s.picked.remove(&k) {
                s.picked.insert(k);
            }
            let m = ui.get_found();
            if let Some(r) = m.row_data(k) {
                m.set_row_data(k, FoundRow { picked: !r.picked, ..r });
            }
            s.count_found(ui);
        });
    });
    ui.on_choose_found(|| {
        std::thread::spawn(|| {
            let Some(d) = pick(true) else { return };
            post(move |ui, s| s.detect(ui, Some(d)));
        });
    });
    ui.on_migrate(|| {
        with(|ui, s| {
            let list: Vec<Found> = s.found.iter().enumerate().filter(|(k, _)| s.picked.contains(k)).map(|(_, f)| f.clone()).collect();
            if list.is_empty() {
                return;
            }
            s.run_job(
                ui,
                "",
                move |j| {
                    let mut targets: Vec<Target> = list.iter().map(|f| Target { id: f.i.dir.to_string_lossy().into(), dir: f.i.dir.clone() }).collect();
                    let busy = run::snapshot(&mut sysinfo::System::new(), &targets).running;
                    targets.clear();
                    let (mut done, mut err) = (0usize, None);
                    for f in list {
                        if busy.contains(f.i.dir.to_string_lossy().as_ref()) {
                            err = Some(format!("{} est en cours de partie, ferme le jeu d'abord", f.i.name));
                            continue;
                        }
                        match migrate::migrate(&f, j) {
                            Ok(new) => {
                                done += 1;
                                post(move |_, s| {
                                    let id = new.file_name().unwrap_or_default().to_string_lossy().into_owned();
                                    if !f.i.group.is_empty() {
                                        let _ = prism::set_group(&id, &f.i.group);
                                    }
                                    // le fond choisi suit, vers la copie
                                    if let Some(w) = s.cfg.wallpapers.get(&f.i.id).filter(|_| f.app == migrate::App::Prism).cloned() {
                                        let w = w.strip_prefix(&f.i.dir).map(|r| new.join(r)).unwrap_or(w);
                                        s.cfg.wallpapers.insert(id, w);
                                    }
                                    s.cfg.migrated.push(f.i.dir);
                                    let _ = s.cfg.save();
                                });
                            }
                            Err(e) if e == net::CANCELLED => break,
                            Err(e) => err = Some(format!("{} : {e}", f.i.name)),
                        }
                    }
                    Ok((done, err))
                },
                |ui, s, r| {
                    if let Ok((n, err)) = r {
                        let ok = plural(n as i64, "instance migrée", "instances migrées");
                        match err {
                            Some(e) => s.toast(ui, &format!("{ok}. {e}"), "", ToastAction::None),
                            None => s.toast(ui, &format!("{ok}, les originaux n'ont pas bougé"), "", ToastAction::None),
                        }
                    }
                    s.scan();
                    if ui.get_tab() == 12 {
                        s.detect(ui, None);
                    }
                },
            );
        });
    });
    ui.on_duplicate(|| {
        with(|ui, s| {
            let Some(i) = s.current().cloned() else { return };
            s.run_job(ui, "", move |j| packs::duplicate(&i, j), created);
        });
    });
    ui.on_export(|| {
        with(|ui, s| {
            let Some(i) = s.current().cloned() else { return };
            s.run_job(ui, "", move |j| packs::export(&i, j), |ui, s, r| match r {
                Ok(p) => {
                    let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let d = p.parent().unwrap_or(&p).to_path_buf();
                    s.toast(ui, &format!("{n} est dans Téléchargements"), "Ouvrir le dossier", ToastAction::Open(d));
                }
                Err(e) => s.fail(ui, &e),
            });
        });
    });
    ui.on_change_version(|| {
        with(|ui, s| {
            let Some(i) = s.current().cloned() else { return };
            let mc = ui.get_new_mc().to_string();
            let uid = packs::LOADERS[ui.get_new_loader().clamp(0, 4) as usize].1;
            s.run_job(ui, "", move |j| packs::change_version(&i, &mc, uid, j), |ui, s, r| match r {
                Ok(()) => {
                    ui.set_editing(false);
                    ui.set_tab(-1);
                    s.toast(ui, "Version changée. Pense à mettre à jour les mods", "", ToastAction::None);
                    s.scan();
                }
                Err(e) => s.fail(ui, &e),
            });
        });
    });
    ui.on_edit_version(|| {
        with(|ui, s| {
            let Some(i) = s.current() else { return };
            ui.set_new_mc(i.mc.as_str().into());
            ui.set_new_loader(packs::LOADERS.iter().position(|l| l.1 == i.loader_uid).unwrap_or(0) as i32);
        });
    });
    ui.on_set_group(|g| {
        with(|ui, s| {
            if let Err(e) = prism::set_group(&s.sel, g.trim()) {
                s.toast(ui, &format!("Le groupe n'a pas pu être enregistré : {e}"), "", ToastAction::None);
            }
            s.scan();
        });
    });
    ui.on_set_jvm_args(|a| {
        with(|ui, s| {
            let Some(i) = s.current() else { return };
            match i.set_jvm_args(&a) {
                Ok(()) => {
                    s.toast(ui, "Arguments Java enregistrés", "", ToastAction::None);
                    s.scan();
                }
                Err(e) => s.toast(ui, &format!("Le réglage n'a pas pu être enregistré : {e}"), "", ToastAction::None),
            }
        });
    });
    ui.on_backup_world(|k| {
        with(|ui, s| {
            let (Some(w), Some(i)) = (s.worlds.get(k as usize).cloned(), s.current().cloned()) else { return };
            let t = engine::iso(now_ms() / 1000);
            let stamp = format!("{}_{}-{}-{}", &t[..10], &t[11..13], &t[14..16], &t[17..19]);
            s.run_job(ui, "", move |j| { j.step("Sauvegarde du monde")?; content::backup_world(&w, &i.game, &stamp) }, |ui, s, r| match r {
                Ok(p) => s.toast(ui, "Monde sauvegardé", "Ouvrir le dossier", ToastAction::Open(p.parent().unwrap_or(&p).into())),
                Err(e) => s.toast(ui, &format!("Sauvegarde impossible : {e}"), "", ToastAction::None),
            });
        });
    });
    ui.on_delete_world(|k| {
        with(|_, s| {
            let Some(w) = s.worlds.get(k as usize).cloned() else { return };
            std::thread::spawn(move || {
                let ok = trash::delete(&w.path).is_ok();
                post(move |ui, s| {
                    let t = if ok { format!("{} est dans la corbeille", w.name) } else { "Suppression impossible, le monde est peut-être ouvert".into() };
                    s.toast(ui, &t, "", ToastAction::None);
                    if ui.get_tab() == 1 {
                        s.open_tab(ui, 1);
                    }
                });
            });
        });
    });
    ui.on_rename(|n| {
        with(|ui, s| {
            let n = n.trim().to_string();
            let Some(i) = s.current().filter(|_| !n.is_empty()) else { return };
            match i.set_name(&n) {
                Ok(()) => s.scan(),
                Err(e) => s.toast(ui, &format!("Le nom n'a pas pu être enregistré : {e}"), "", ToastAction::None),
            }
        });
    });
    ui.on_delete(|| {
        with(|_, s| {
            let Some(i) = s.current().cloned() else { return };
            std::thread::spawn(move || {
                let r = trash::delete(&i.dir);
                if r.is_ok() {
                    engine::forget_profile(&i.id);
                }
                post(move |ui, s| match r {
                    Ok(()) => {
                        ui.set_tab(-1);
                        s.toast(ui, &format!("{} est dans la corbeille", i.name), "", ToastAction::None);
                        s.scan();
                    }
                    Err(_) => s.toast(ui, "Suppression impossible, un fichier est peut-être ouvert", "", ToastAction::None),
                });
            });
        });
    });
    ui.on_login(|| {
        with(|ui, s| {
            let id = ui.get_client_id().trim().to_lowercase();
            if !account::valid_client_id(&id) {
                s.toast(ui, "Cet identifiant doit ressembler à 01234567-89ab-cdef-0123-456789abcdef", "", ToastAction::None);
                return;
            }
            s.cfg.client_id = id.clone();
            let _ = s.cfg.save();
            s.run_job(
                ui,
                "",
                move |j| {
                    j.step("Connexion")?;
                    let c = account::ask_code(&id)?;
                    let (code, url) = (c.user_code.clone(), c.url.clone());
                    post(move |ui, s| {
                        ui.set_login_code(code.as_str().into());
                        let _ = open::that_detached(&url);
                        s.code_url = url;
                    });
                    account::finish(&id, c, j)
                },
                |ui, s, r| {
                    ui.set_login_code("".into());
                    match r {
                        Ok(w) => {
                            s.cfg.player = w.name.clone();
                            let _ = s.cfg.save();
                            ui.set_player(w.name.as_str().into());
                            *session_cache().lock().unwrap() = Some((Instant::now(), w));
                            s.show_current(ui);
                        }
                        Err(e) => s.fail(ui, &e),
                    }
                },
            );
        });
    });
    ui.on_open_code(|| { with(|_, s| open::that_detached(&s.code_url)); });
    ui.on_logout(|| {
        with(|ui, s| {
            account::forget();
            *session_cache().lock().unwrap() = None;
            s.cfg.player.clear();
            let _ = s.cfg.save();
            ui.set_player("".into());
            s.show_current(ui);
        });
    });
    ui.on_help_id(|| { let _ = open::that_detached("https://aka.ms/mce-reviewappid"); });
    ui.on_save_ram(|| {
        with(|ui, s| {
            let Some(i) = s.current().cloned() else { return };
            let revert = |ui: &App| {
                ui.set_ram_own(i.ram.is_some());
                if let Some(m) = i.ram {
                    ui.set_ram((m as f32 / 102.4).round() / 10.0);
                }
            };
            // Prism garde ses réglages en mémoire et réécrirait le fichier par-dessus.
            if s.snap.prism_open {
                revert(ui);
                s.toast(ui, "Ferme Prism avant de changer la RAM", "", ToastAction::None);
                return;
            }
            let ram = ui.get_ram_own().then(|| (ui.get_ram() * 1024.0).round() as u32);
            match i.set_ram(ram) {
                Ok(()) => {
                    if let Some(x) = s.all.iter_mut().find(|x| x.id == i.id) {
                        x.ram = ram;
                    }
                }
                Err(e) => {
                    revert(ui);
                    s.toast(ui, &format!("Le réglage n'a pas pu être enregistré : {e}"), "", ToastAction::None);
                }
            }
        });
    });
    ui.on_refresh(|| { with(|_, s| s.scan()); });
    ui.on_choose_dir(choose_dir);
    ui.on_toast_clicked(|| {
        let a = with(|ui, s| { ui.set_toast("".into()); s.toast.clone() });
        match a {
            Some(ToastAction::Open(p)) => open_path(&p),
            _ => {}
        }
    });
    ui.on_toast_closed(|| { with(|ui, _| ui.set_toast("".into())); });
}

fn error_log() -> PathBuf {
    std::env::temp_dir().join("prismeuh-erreur.txt")
}

fn start() -> Result<(), slint::PlatformError> {
    let ui = App::new()?;
    let tiles = Rc::new(VecModel::default());
    ui.set_tiles(tiles.clone().into());
    ui.set_ram_max(run::total_ram_gb().saturating_sub(2).max(4) as f32);
    if cfg!(target_os = "linux") {
        ui.global::<Theme>().set_mono("DejaVu Sans Mono".into());
    } else if cfg!(target_os = "macos") {
        ui.global::<Theme>().set_mono("Menlo".into());
    }
    let state = State {
        cfg: Config::load(),
        store: Store::default(),
        job: None,
        playing: HashMap::new(),
        versions: vec![],
        hits: vec![],
        found: vec![],
        picked: Default::default(),
        updates: vec![],
        code_url: String::new(),
        all: vec![],
        groups: vec![],
        view: vec![],
        sel: String::new(),
        search: String::new(),
        tiles,
        art: HashMap::new(),
        wall: None,
        worlds_of: String::new(),
        snap: Snapshot::default(),
        launches: HashMap::new(),
        started: HashMap::new(),
        mods: vec![],
        mod_filter: String::new(),
        worlds: vec![],
        shots: vec![],
        shot_rows: Default::default(),
        log: vec![],
        log_stamp: 0,
        toast: ToastAction::None,
        toast_timer: Default::default(),
    };
    account::load_curse_key();
    ui.set_has_key(net::has_curse_key());
    ui.set_player(state.cfg.player.as_str().into());
    ui.set_client_id(state.cfg.client_id.as_str().into());
    state.scan();
    APP.with(|a| *a.borrow_mut() = Some((ui.as_weak(), state)));
    wire(&ui);
    let ticker = slint::Timer::default();
    ticker.start(slint::TimerMode::Repeated, Duration::from_millis(200), || {
        with(|ui, s| {
            let Some((j, owner)) = &s.job else { return };
            let t = j.text();
            if *owner == s.sel && ui.get_current().status != t.as_str() {
                let mut c = ui.get_current();
                c.status = t.as_str().into();
                ui.set_current(c);
            }
            let b = j.blocked.lock().unwrap().clone();
            let m = ui.get_blocked();
            if m.row_count() != b.len() || m.iter().zip(&b).any(|(r, b)| r.done != b.done) {
                ui.set_blocked(model(b.iter().enumerate().map(|(k, b)| BlockedRow {
                    index: k as i32,
                    name: b.file.path.file_name().unwrap_or_default().to_string_lossy().as_ref().into(),
                    done: b.done,
                }).collect()));
            }
            if ui.get_job() != t.as_str() {
                ui.set_job(t.into());
            }
        });
    });

    std::thread::spawn(|| {
        let mut sys = sysinfo::System::new();
        let mut dirs_stamp = None;
        let mut tick = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(1500));
            let t = targets().lock().unwrap().clone();
            let snap = run::snapshot(&mut sys, &t);
            post(move |ui, s| s.on_snapshot(ui, snap));
            // instance ajoutée ou supprimée dans Prism
            let stamp = Some(t.iter().filter_map(|t| t.dir.parent()).map(prism::mtime).max().unwrap_or(0));
            if dirs_stamp.is_some() && stamp != dirs_stamp {
                post(|_, s| s.scan());
            }
            dirs_stamp = stamp;
            tick += 1;
            if tick == 20 {
                art::prune_cache();
            }
        }
    });
    ui.run()
}

fn main() {
    std::panic::set_hook(Box::new(|i| {
        let _ = std::fs::write(error_log(), format!("Prismeuh {}\n{i}\n", env!("CARGO_PKG_VERSION")));
        eprintln!("{i}");
    }));
    if let Err(e) = start() {
        let _ = std::fs::write(error_log(), format!("Prismeuh {}\n{e}\n", env!("CARGO_PKG_VERSION")));
        eprintln!("{e}");
        // Pas d'OpenGL utilisable : on repart une fois en rendu logiciel.
        if std::env::var_os("SLINT_BACKEND").is_none() {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).env("SLINT_BACKEND", "winit-software").spawn();
            }
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        let d = 86_400_000;
        assert_eq!(ago(0, 30_000), "à l'instant");
        assert_eq!(ago(0, d + 1), "hier");
        assert_eq!(ago(0, 5 * d), "il y a 5 jours");
        assert_eq!(ago(0, 400 * d), "il y a 1 an");
        assert_eq!(ago(0, 800 * d), "il y a 2 ans");
    }
}
