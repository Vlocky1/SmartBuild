//! SmartBuild : prolonge une structure en continuant son motif.
//!
//! Clic droit sur une face avec un bâton de blaze : la zone se colle à cette face et s'étend vers
//! l'extérieur. Le mod lit la structure derrière la face (le « contexte »), cherche la période du
//! motif (`predictor`) et remplit la zone en la prolongeant. `/sb` règle la zone et annule.

mod predictor;

use std::collections::HashMap;
use std::sync::Mutex;

use mod_api::{
    BlockState, BlockUpdateFlags, Command, CommandArgumentValue, CommandSource, Flow, Hand, Hooks,
    Host, HostSide, InteractionResult, LevelRef, PlayerRef, RegisterCommandsEvent,
    RightClickBlockEvent, RunModCommandEvent, ServerHost, Text,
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

#[derive(Clone, Copy)]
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

#[derive(Default)]
struct SmartBuild {
    players: Mutex<HashMap<u128, PlayerState>>,
}

impl SmartBuild {
    fn with_player<R>(&self, uuid: u128, f: impl FnOnce(&mut PlayerState) -> R) -> R {
        let mut players = self.players.lock().unwrap_or_else(|e| e.into_inner());
        f(players.entry(uuid).or_default())
    }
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

fn tell(host: &mut dyn ServerHost, player: PlayerRef, line: impl Into<String>) {
    let _ = player.tell(host, Text::literal(format!("{PREFIX}{}", line.into())));
}

fn holds_wand(host: &dyn Host, event: &RightClickBlockEvent<'_>) -> bool {
    matches!(event.click.hand, Hand::Main)
        && event.click.stack.is_some_and(|stack| stack.item().id(host) == WAND)
}

/// Lit le contexte et la zone, prédit, pose les blocs. Renvoie le message pour le joueur.
fn build(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    face: [i32; 3],
    cfg: Config,
) -> (String, Option<Change>) {
    let frame = Frame::new(pos, face, &cfg);
    let (u_len, v_len) = (cfg.u, cfg.v);
    let mut palette = Palette::default();

    let mut context = Vec::with_capacity(u_len * v_len * cfg.depth);
    for d in 0..cfg.depth as i32 {
        for v in 0..v_len {
            for u in 0..u_len {
                let state = level.block_state(&*host, frame.at(u, v, -d));
                context.push(palette.index(&*host, state, false));
            }
        }
    }
    let mut target = Vec::with_capacity(u_len * v_len * cfg.len);
    for k in 0..cfg.len as i32 {
        for v in 0..v_len {
            for u in 0..u_len {
                let state = level.block_state(&*host, frame.at(u, v, k + 1));
                target.push(palette.index(&*host, state, true));
            }
        }
    }

    let params = Params { u: u_len, v: v_len, depth: cfg.depth, length: cfg.len, overwrite: cfg.overwrite };
    let Some(prediction) = predict(&context, &target, &params) else {
        return ("aucune structure à prolonger ici".into(), None);
    };

    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    let mut change = Change { level, blocks: Vec::new() };
    let mut i = 0;
    for k in 0..cfg.len as i32 {
        for v in 0..v_len {
            for u in 0..u_len {
                let (new, old) = (prediction.cells[i], target[i]);
                i += 1;
                if new == old {
                    continue;
                }
                let Some(state) = palette.state(new) else { continue };
                let p = frame.at(u, v, k + 1);
                let Some(before) = level.block_state(&*host, p) else { continue };
                if before == state {
                    continue;
                }
                if matches!(level.set_block(host, p, state, flags), Ok(true)) {
                    change.blocks.push((p, before));
                }
            }
        }
    }

    let message = format!(
        "{} blocs posés (motif de période {}, confiance {} %)",
        change.blocks.len(),
        prediction.period,
        (prediction.confidence * 100.0).round() as i32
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
const HELP: &str = "/sb taille <largeur> <hauteur> <longueur> | /sb contexte <n> | /sb ecraser | /sb undo — clic droit avec un bâton de blaze sur la face à prolonger";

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
        let cfg = self.with_player(click.player, |p| p.cfg);

        let (message, change) = build(&mut *host, level, click.pos, click.hit.face, cfg);
        if let Some(change) = change {
            self.with_player(click.player, |p| {
                p.undo.push(change);
                if p.undo.len() > UNDO_DEPTH {
                    p.undo.remove(0);
                }
            });
        }
        tell(host, player, message);
        Flow::Cancel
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
            Some("taille") => self.with_player(uuid, |p| {
                let c = &mut p.cfg;
                c.u = int_arg(event, "largeur", 1, 32).unwrap_or(c.u);
                c.v = int_arg(event, "hauteur", 1, 32).unwrap_or(c.v);
                c.len = int_arg(event, "longueur", 1, 64).unwrap_or(c.len);
                format!("zone : {} x {} x {}", c.u, c.v, c.len)
            }),
            Some("contexte") => self.with_player(uuid, |p| {
                p.cfg.depth = int_arg(event, "profondeur", 2, 64).unwrap_or(p.cfg.depth);
                format!("profondeur analysée : {}", p.cfg.depth)
            }),
            Some("ecraser") => self.with_player(uuid, |p| {
                p.cfg.overwrite = !p.cfg.overwrite;
                format!("écrasement : {}", if p.cfg.overwrite { "oui" } else { "non" })
            }),
            Some("undo") => match self.with_player(uuid, |p| p.undo.pop()) {
                Some(change) => format!("annulé ({} blocs)", undo(host, change)),
                None => "rien à annuler".into(),
            },
            _ => HELP.into(),
        };
        tell(host, player, line);
        Flow::Cancel
    }
}
