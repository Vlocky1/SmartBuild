//! SmartBuild : prolonge une structure en continuant son motif.
//!
//! Avec un bâton de blaze en main, la zone visée s'affiche en hologramme : son contour et un cube
//! translucide sur chaque bloc qui sera posé. Clic droit : la zone, collée à la face visée, est
//! remplie en prolongeant le motif de la structure derrière la face (`predictor`). `/sb` règle la
//! zone et annule.

mod predictor;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use mod_api::{
    BlockState, BlockUpdateFlags, ClientHost, Command, CommandArgumentValue, CommandSource,
    CrosshairTarget, Flow, Hand, Hooks, Host, HostSide, InteractionResult, LevelRef, PlayerRef,
    RegisterCommandsEvent, RenderLevelStage, RenderLevelStageEvent, RightClickBlockEvent,
    RunModCommandEvent, ServerHost, Text, WorldDepth, WorldLine, WorldQuad,
};

use predictor::{AIR, Params, predict};

/// L'outil : un objet vanilla sans action propre sur un bloc.
const WAND: &str = "minecraft:blaze_rod";
/// Blocs vus comme vides.
const AIR_IDS: [&str; 3] = ["minecraft:air", "minecraft:cave_air", "minecraft:void_air"];
/// Blocs que la zone peut recouvrir comme s'ils étaient de l'air (herbes, neige fine, lianes...).
const REPLACEABLE: [&str; 9] = [
    "minecraft:short_grass",
    "minecraft:tall_grass",
    "minecraft:fern",
    "minecraft:large_fern",
    "minecraft:dead_bush",
    "minecraft:snow",
    "minecraft:vine",
    "minecraft:glow_lichen",
    "minecraft:seagrass",
];
/// Nombre d'actions gardées pour `/sb undo`, par joueur.
const UNDO_DEPTH: usize = 20;
const PREFIX: &str = "[SmartBuild] ";

/// Hologramme : contour de la zone, cubes des blocs prévus, fréquence du recalcul.
const OUTLINE: u32 = 0xFF33_CCFF;
const CUBE_FACE: u32 = 0x4433_CCFF;
const CUBE_EDGE: u32 = 0xAA33_CCFF;
const PREVIEW_REFRESH: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Config {
    /// Largeur et hauteur de la section, longueur de la zone.
    u: usize,
    v: usize,
    len: usize,
    /// Profondeur analysée derrière la face.
    depth: usize,
    overwrite: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { u: 7, v: 9, len: 12, depth: 32, overwrite: false }
    }
}

/// Les blocs remplacés par une construction : de quoi la défaire.
struct Change {
    level: LevelRef,
    blocks: Vec<([i32; 3], BlockState)>,
}

#[derive(Default)]
struct PlayerState {
    cfg: Config,
    undo: Vec<Change>,
}

/// Réglages et historiques par joueur. Global au processus : en solo, le client (hologramme) et le
/// serveur intégré (construction) voient les mêmes réglages.
static PLAYERS: LazyLock<Mutex<HashMap<u128, PlayerState>>> = LazyLock::new(Default::default);

fn with_player<R>(uuid: u128, f: impl FnOnce(&mut PlayerState) -> R) -> R {
    let mut players = PLAYERS.lock().unwrap_or_else(|e| e.into_inner());
    f(players.entry(uuid).or_default())
}

/// Repère local collé à la face visée : `n` sort de la face, `ua` et `va` couvrent la section.
struct Frame {
    origin: [i32; 3],
    n: [i32; 3],
    ua: [i32; 3],
    va: [i32; 3],
    half_u: i32,
    half_v: i32,
}

impl Frame {
    fn new(origin: [i32; 3], n: [i32; 3], cfg: &Config) -> Self {
        Self {
            origin,
            n,
            ua: if n[0] != 0 { [0, 0, 1] } else { [1, 0, 0] },
            va: if n[1] != 0 { [0, 0, 1] } else { [0, 1, 0] },
            half_u: (cfg.u / 2) as i32,
            half_v: (cfg.v / 2) as i32,
        }
    }

    /// `w >= 1` : dans la zone à construire ; `w <= 0` : dans la structure existante.
    fn at(&self, u: usize, v: usize, w: i32) -> [i32; 3] {
        let (du, dv) = (u as i32 - self.half_u, v as i32 - self.half_v);
        std::array::from_fn(|i| self.origin[i] + self.n[i] * w + self.ua[i] * du + self.va[i] * dv)
    }

    /// Les coins min et max (exclusif) de la zone, en coordonnées monde.
    fn zone(&self, cfg: &Config) -> ([f64; 3], [f64; 3]) {
        let a = self.at(0, 0, 1);
        let b = self.at(cfg.u - 1, cfg.v - 1, cfg.len as i32);
        (
            std::array::from_fn(|i| f64::from(a[i].min(b[i]))),
            std::array::from_fn(|i| f64::from(a[i].max(b[i]) + 1)),
        )
    }
}

/// Associe chaque état de bloc rencontré à un entier pour le prédicteur (0 = air).
#[derive(Default)]
struct Palette {
    states: Vec<BlockState>,
    air: Option<BlockState>,
}

impl Palette {
    fn index(&mut self, host: &dyn Host, state: Option<BlockState>, target: bool) -> i32 {
        let Some(state) = state else { return AIR };
        let id = state.block().id(host);
        if AIR_IDS.contains(&id.as_str()) {
            self.air.get_or_insert(state);
            return AIR;
        }
        if target && REPLACEABLE.contains(&id.as_str()) {
            return AIR;
        }
        let i = match self.states.iter().position(|s| *s == state) {
            Some(i) => i,
            None => {
                self.states.push(state);
                self.states.len() - 1
            }
        };
        i as i32 + 1
    }

    fn state(&self, index: i32) -> Option<BlockState> {
        if index == AIR { self.air } else { self.states.get(index as usize - 1).copied() }
    }
}

/// Ce que la prédiction ferait : les blocs à poser, sans rien modifier.
struct Plan {
    period: usize,
    confidence: f32,
    placements: Vec<([i32; 3], BlockState)>,
}

/// Lit le contexte derrière la face et la zone devant, et prédit leur suite.
fn plan(host: &dyn Host, level: LevelRef, pos: [i32; 3], face: [i32; 3], cfg: &Config) -> Option<Plan> {
    let frame = Frame::new(pos, face, cfg);
    let mut palette = Palette::default();
    let mut read = |w: i32, target: bool| -> Vec<i32> {
        let mut out = Vec::with_capacity(cfg.u * cfg.v);
        for v in 0..cfg.v {
            for u in 0..cfg.u {
                let state = level.block_state(host, frame.at(u, v, w));
                out.push(palette.index(host, state, target));
            }
        }
        out
    };
    let context: Vec<i32> = (0..cfg.depth as i32).flat_map(|d| read(-d, false)).collect();
    let target: Vec<i32> = (1..=cfg.len as i32).flat_map(|k| read(k, true)).collect();

    let params = Params { u: cfg.u, v: cfg.v, depth: cfg.depth, length: cfg.len, overwrite: cfg.overwrite };
    let prediction = predict(&context, &target, &params)?;

    let mut placements = Vec::new();
    let mut i = 0;
    for k in 1..=cfg.len as i32 {
        for v in 0..cfg.v {
            for u in 0..cfg.u {
                let (new, old) = (prediction.cells[i], target[i]);
                i += 1;
                if new != old
                    && let Some(state) = palette.state(new)
                {
                    placements.push((frame.at(u, v, k), state));
                }
            }
        }
    }
    Some(Plan { period: prediction.period, confidence: prediction.confidence, placements })
}

/// Pose le plan. Renvoie le message pour le joueur et de quoi annuler.
fn build(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], face: [i32; 3], cfg: Config) -> (String, Option<Change>) {
    let Some(plan) = plan(&*host, level, pos, face, &cfg) else {
        return ("aucune structure à prolonger ici".into(), None);
    };
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    let mut change = Change { level, blocks: Vec::new() };
    for (p, state) in plan.placements {
        let Some(before) = level.block_state(&*host, p) else { continue };
        if before != state && matches!(level.set_block(host, p, state, flags), Ok(true)) {
            change.blocks.push((p, before));
        }
    }
    let message = format!(
        "{} blocs posés (motif de période {}, confiance {} %)",
        change.blocks.len(),
        plan.period,
        (plan.confidence * 100.0).round() as i32
    );
    (message, (!change.blocks.is_empty()).then_some(change))
}

fn undo(host: &mut dyn ServerHost, change: Change) -> usize {
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    let mut restored = 0;
    for (p, state) in change.blocks.into_iter().rev() {
        if matches!(change.level.set_block(host, p, state, flags), Ok(true)) {
            restored += 1;
        }
    }
    restored
}

fn tell(host: &mut dyn ServerHost, player: PlayerRef, line: impl Into<String>) {
    let _ = player.tell(host, Text::literal(format!("{PREFIX}{}", line.into())));
}

fn holds_wand(host: &dyn Host, event: &RightClickBlockEvent<'_>) -> bool {
    matches!(event.click.hand, Hand::Main)
        && event.click.stack.is_some_and(|stack| stack.item().id(host) == WAND)
}

// ---------- Hologramme (client) ----------

/// La dernière prédiction affichée, et pour quelle cible.
struct Preview {
    key: ([i32; 3], [i32; 3], Config),
    at: Instant,
    zone: ([f64; 3], [f64; 3]),
    cubes: Vec<[i32; 3]>,
}

static PREVIEW: Mutex<Option<Preview>> = Mutex::new(None);

/// Le bloc visé et sa face, quand le joueur local tient la baguette.
fn wand_target(host: &dyn ClientHost) -> Option<(PlayerRef, LevelRef, [i32; 3], [i32; 3])> {
    let player = host.local_player()?;
    let held = host.living(player.entity())?.hand_item(host, Hand::Main)?;
    if held.item().id(host) != WAND {
        return None;
    }
    let CrosshairTarget::Block { pos, state, hit } = host.crosshair_target()? else { return None };
    if AIR_IDS.contains(&state.block().id(host).as_str()) {
        return None;
    }
    let level = player.level(host)?;
    Some((player, level, [pos.x, pos.y, pos.z], hit.face))
}

/// Les 12 arêtes d'une boîte.
fn box_edges(min: [f64; 3], max: [f64; 3], color: u32, width: f32, depth: WorldDepth, out: &mut Vec<WorldLine>) {
    let c = |i: usize| [if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }];
    for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
        out.push(WorldLine::new(c(a), c(b), color, width, depth));
    }
}

/// Les 6 faces d'une boîte.
fn box_faces(min: [f64; 3], max: [f64; 3], color: u32, out: &mut Vec<WorldQuad>) {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    let faces = [
        [[x0, y1, z0], [x0, y0, z0], [x1, y0, z0], [x1, y1, z0]],
        [[x1, y1, z1], [x1, y0, z1], [x0, y0, z1], [x0, y1, z1]],
        [[x0, y1, z1], [x0, y0, z1], [x0, y0, z0], [x0, y1, z0]],
        [[x1, y1, z0], [x1, y0, z0], [x1, y0, z1], [x1, y1, z1]],
        [[x0, y1, z1], [x0, y1, z0], [x1, y1, z0], [x1, y1, z1]],
        [[x0, y0, z0], [x0, y0, z1], [x1, y0, z1], [x1, y0, z0]],
    ];
    out.extend(faces.map(|corners| WorldQuad::new(corners, color, WorldDepth::Tested)));
}

fn draw_preview(host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
    let mut cache = PREVIEW.lock().unwrap_or_else(|e| e.into_inner());
    let Some((player, level, pos, face)) = wand_target(host) else {
        *cache = None;
        return;
    };
    let cfg = with_player(player.uuid(), |p| p.cfg);
    let key = (pos, face, cfg);
    let stale = cache.as_ref().is_none_or(|p| p.key != key || p.at.elapsed() >= PREVIEW_REFRESH);
    if stale {
        let zone = Frame::new(pos, face, &cfg).zone(&cfg);
        let cubes = plan(host, level, pos, face, &cfg)
            .map(|plan| plan.placements.into_iter().map(|(p, _)| p).collect())
            .unwrap_or_default();
        *cache = Some(Preview { key, at: Instant::now(), zone, cubes });
    }
    let Some(preview) = cache.as_ref() else { return };

    // Contour de la zone, visible à travers les blocs.
    let mut lines = Vec::new();
    box_edges(preview.zone.0, preview.zone.1, OUTLINE, 2.5, WorldDepth::ThroughWalls, &mut lines);

    // Un cube translucide par bloc prévu, dans la limite de ce que la vue peut encore dessiner.
    let usage = event.draw.usage();
    let free_quads = usage.quad_capacity.saturating_sub(usage.quads) as usize / 6;
    let free_lines = usage.line_capacity.saturating_sub(usage.lines + 12) as usize / 12;
    let mut quads = Vec::new();
    const INSET: f64 = 0.06;
    for (i, p) in preview.cubes.iter().enumerate() {
        let min = p.map(|c| f64::from(c) + INSET);
        let max = p.map(|c| f64::from(c) + 1.0 - INSET);
        if i < free_quads {
            box_faces(min, max, CUBE_FACE, &mut quads);
        }
        if i < free_lines {
            box_edges(min, max, CUBE_EDGE, 1.0, WorldDepth::Tested, &mut lines);
        }
    }
    let _ = event.draw.quads(&quads);
    let _ = event.draw.lines(&lines);
}

// ---------- Commandes ----------

fn int_arg(event: &RunModCommandEvent<'_>, name: &str, lo: i32, hi: i32) -> Option<usize> {
    match event.command.argument(name)? {
        CommandArgumentValue::Integer(x) => Some((*x).clamp(lo, hi) as usize),
        _ => None,
    }
}

const USAGES: [&str; 6] = [
    "sb",
    "sb aide",
    "sb taille <largeur:integer> <hauteur:integer> <longueur:integer>",
    "sb contexte <profondeur:integer>",
    "sb ecraser",
    "sb undo",
];
const HELP: &str = "/sb taille <largeur> <hauteur> <longueur> | /sb contexte <n> | /sb ecraser | /sb undo — bâton de blaze en main : l'hologramme montre la zone, clic droit pour construire";

#[derive(Default)]
struct SmartBuild;

#[mod_api::horizon_mod]
impl Hooks for SmartBuild {
    fn right_click_block(&self, host: HostSide, event: &mut RightClickBlockEvent<'_>) -> Flow {
        // Le serveur fait tout ; le client laisse passer le clic pour qu'il lui parvienne.
        let HostSide::Server(host) = host else { return Flow::Continue };
        if !holds_wand(&*host, event) {
            return Flow::Continue;
        }
        let click = event.click;
        *event.cancellation_result = InteractionResult::Success;

        let Some(player) = host.player(click.player) else { return Flow::Cancel };
        let Some(level) = player.level(&*host) else { return Flow::Cancel };
        let cfg = with_player(click.player, |p| p.cfg);

        let (message, change) = build(&mut *host, level, click.pos, click.hit.face, cfg);
        if let Some(change) = change {
            with_player(click.player, |p| {
                p.undo.push(change);
                if p.undo.len() > UNDO_DEPTH {
                    p.undo.remove(0);
                }
            });
        }
        // La zone vient de changer : l'hologramme se recalcule tout de suite.
        *PREVIEW.lock().unwrap_or_else(|e| e.into_inner()) = None;
        tell(host, player, message);
        Flow::Cancel
    }

    fn render_level_stage(&self, host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
        if event.stage == RenderLevelStage::AfterTranslucentBlocks {
            draw_preview(host, event);
        }
    }

    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        event.commands.extend(USAGES.into_iter().map(Command::new));
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
        let literals = &event.command.literals;
        if literals.first().map(String::as_str) != Some("sb") {
            return Flow::Continue;
        }
        let CommandSource::Player { player, .. } = *event.source else {
            return Flow::Cancel; // la console n'a ni zone ni historique
        };
        let uuid = player.uuid();
        let line = match literals.get(1).map(String::as_str) {
            Some("taille") => with_player(uuid, |p| {
                let c = &mut p.cfg;
                c.u = int_arg(event, "largeur", 1, 32).unwrap_or(c.u);
                c.v = int_arg(event, "hauteur", 1, 32).unwrap_or(c.v);
                c.len = int_arg(event, "longueur", 1, 64).unwrap_or(c.len);
                format!("zone : {} x {} x {}", c.u, c.v, c.len)
            }),
            Some("contexte") => with_player(uuid, |p| {
                p.cfg.depth = int_arg(event, "profondeur", 2, 64).unwrap_or(p.cfg.depth);
                format!("profondeur analysée : {}", p.cfg.depth)
            }),
            Some("ecraser") => with_player(uuid, |p| {
                p.cfg.overwrite = !p.cfg.overwrite;
                format!("écrasement : {}", if p.cfg.overwrite { "oui" } else { "non" })
            }),
            Some("undo") => match with_player(uuid, |p| p.undo.pop()) {
                Some(change) => format!("annulé ({} blocs)", undo(host, change)),
                None => "rien à annuler".into(),
            },
            _ => HELP.into(),
        };
        tell(host, player, line);
        Flow::Cancel
    }
}
