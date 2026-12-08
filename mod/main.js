// ---------- Chargement du cœur Rust ----------
var SmartNative = WRAP_JAVA("com.smartbuild.SmartBuild");
var nativeReady = false;
try {
    SmartNative.load(__dir__ + "rustlib",
        UI.getContext().getCodeCacheDir().getAbsolutePath());
    nativeReady = true;
} catch (e) {
    Logger.Log("[SmartBuild] chargement natif impossible : " + e, "ERROR");
}

// ---------- Outil ----------
IDRegistry.genItemID("smartWand");
Item.createItem("smartWand", "Baguette du bâtisseur",
    { name: "smart_wand", meta: 0 }, { stack: 1 });

// ---------- Réglages ----------
var cfg = { u: 7, v: 9, len: 12, depth: 32, overwrite: false };
var undoStack = [];

// Normales des faces Bedrock : 0 bas, 1 haut, 2 nord, 3 sud, 4 ouest, 5 est
var NORMALS = [[0,-1,0],[0,1,0],[0,0,-1],[0,0,1],[-1,0,0],[1,0,0]];
// Blocs considérés comme « vides » dans la zone (herbes, neige fine, lianes...)
var REPLACEABLE = { 0: 1, 31: 1, 32: 1, 78: 1, 106: 1, 175: 1 };
// Particule de l'hologramme (à changer selon tes goûts)
var PARTICLE = Native.ParticleType.happyVillager || Native.ParticleType.flame;

// ---------- Repère local collé à la face visée ----------
function makeFrame(c, side) {
    var n = NORMALS[side];
    return {
        c: c, n: n,
        ua: n[0] !== 0 ? [0, 0, 1] : [1, 0, 0],   // axe « largeur »
        va: n[1] !== 0 ? [0, 0, 1] : [0, 1, 0]    // axe « hauteur »
    };
}

// w >= 1 : dans la zone à construire ; w <= 0 : dans la structure existante
function toWorld(f, u, v, w) {
    var du = u - (cfg.u >> 1), dv = v - (cfg.v >> 1);
    return {
        x: f.c.x + f.n[0] * w + f.ua[0] * du + f.va[0] * dv,
        y: f.c.y + f.n[1] * w + f.ua[1] * du + f.va[1] * dv,
        z: f.c.z + f.n[2] * w + f.ua[2] * du + f.va[2] * dv
    };
}

function readCell(region, p, isTarget) {
    var b = region.getBlock(p.x, p.y, p.z);
    if (isTarget && REPLACEABLE[b.id]) return 0;
    return (b.id << 8) | (b.data & 0xFF);
}

function newIntArray(n) {
    return java.lang.reflect.Array.newInstance(java.lang.Integer.TYPE, n);
}

// ---------- Hologramme : contour de la zone en particules ----------
function dot(x, y, z) {
    Particles.addParticle(PARTICLE, x, y, z, 0, 0, 0, 0);
}

function drawBox(f) {
    var a = toWorld(f, 0, 0, 1);
    var b = toWorld(f, cfg.u - 1, cfg.v - 1, cfg.len);
    var x0 = Math.min(a.x, b.x), x1 = Math.max(a.x, b.x) + 1;
    var y0 = Math.min(a.y, b.y), y1 = Math.max(a.y, b.y) + 1;
    var z0 = Math.min(a.z, b.z), z1 = Math.max(a.z, b.z) + 1;
    var i;
    for (i = x0; i <= x1; i++) { dot(i, y0, z0); dot(i, y1, z0); dot(i, y0, z1); dot(i, y1, z1); }
    for (i = y0; i <= y1; i++) { dot(x0, i, z0); dot(x1, i, z0); dot(x0, i, z1); dot(x1, i, z1); }
    for (i = z0; i <= z1; i++) { dot(x0, y0, i); dot(x1, y0, i); dot(x0, y1, i); dot(x1, y1, i); }
}

Callback.addCallback("LocalTick", function () {
    if (World.getThreadTime() % 10 !== 0) return;
    if (Player.getCarriedItem().id !== ItemID.smartWand) return;
    var p = Player.getPointed();
    if (!p || !p.pos || p.pos.side < 0 || p.pos.side > 5) return;
    if (World.getBlockID(p.pos.x, p.pos.y, p.pos.z) === 0) return;
    drawBox(makeFrame(p.pos, p.pos.side));
});

// ---------- Construction au clic ----------
function build(coords, player) {
    if (!nativeReady) {
        Game.message("§c[SmartBuild] bibliothèque Rust non chargée (voir les logs)");
        return;
    }
    var region = BlockSource.getDefaultForActor(player);
    var f = makeFrame(coords, coords.side);
    var U = cfg.u, V = cfg.v, L = cfg.len, D = cfg.depth;
    var ctx = newIntArray(U * V * D), tgt = newIntArray(U * V * L);
    var u, v, w;

    for (w = 0; w < D; w++)
        for (v = 0; v < V; v++)
            for (u = 0; u < U; u++)
                ctx[u + U * (v + V * w)] = readCell(region, toWorld(f, u, v, -w), false);

    for (w = 0; w < L; w++)
        for (v = 0; v < V; v++)
            for (u = 0; u < U; u++)
                tgt[u + U * (v + V * w)] = readCell(region, toWorld(f, u, v, w + 1), true);

    var out = SmartNative.predict(ctx, tgt, U, V, D, L, cfg.overwrite);
    if (out == null) {
        Game.message("§e[SmartBuild] aucune structure à prolonger ici");
        return;
    }

    var changes = [];
    for (w = 0; w < L; w++)
        for (v = 0; v < V; v++)
            for (u = 0; u < U; u++) {
                var i = u + U * (v + V * w);
                var nv = out[2 + i];
                if (nv === tgt[i]) continue;
                var p = toWorld(f, u, v, w + 1);
                var old = region.getBlock(p.x, p.y, p.z);
                changes.push([p.x, p.y, p.z, old.id, old.data]);
                region.setBlock(p.x, p.y, p.z, nv >> 8, nv & 0xFF);
            }

    undoStack.push(changes);
    if (undoStack.length > 20) undoStack.shift();
    Game.message("§a[SmartBuild] " + changes.length + " blocs posés (motif de période "
        + out[0] + ", confiance " + out[1] + " %)");
}

Callback.addCallback("ItemUse", function (coords, item, block, isExternal, player) {
    if (item.id !== ItemID.smartWand) return;
    Game.prevent();
    build(coords, player);
});

// ---------- Commandes ----------
function clamp(x, lo, hi, def) {
    x = parseInt(x);
    return isNaN(x) ? def : Math.max(lo, Math.min(hi, x));
}

Callback.addCallback("NativeCommand", function (str) {
    var a = str.trim().replace(/^\//, "").split(/\s+/);
    if (a[0] !== "sb") return;
    Game.prevent();
    switch (a[1]) {
        case "taille":
            cfg.u = clamp(a[2], 1, 32, cfg.u);
            cfg.v = clamp(a[3], 1, 32, cfg.v);
            cfg.len = clamp(a[4], 1, 64, cfg.len);
            Game.message("[SmartBuild] zone : " + cfg.u + " x " + cfg.v + " x " + cfg.len);
            break;
        case "contexte":
            cfg.depth = clamp(a[2], 2, 64, cfg.depth);
            Game.message("[SmartBuild] profondeur analysée : " + cfg.depth);
            break;
        case "ecraser":
            cfg.overwrite = !cfg.overwrite;
            Game.message("[SmartBuild] écrasement : " + (cfg.overwrite ? "oui" : "non"));
            break;
        case "undo":
            var last = undoStack.pop();
            if (!last) { Game.message("[SmartBuild] rien à annuler"); break; }
            var region = BlockSource.getDefaultForActor(Player.get());
            for (var i = last.length - 1; i >= 0; i--)
                region.setBlock(last[i][0], last[i][1], last[i][2], last[i][3], last[i][4]);
            Game.message("[SmartBuild] annulé (" + last.length + " blocs)");
            break;
        default:
            Game.message("/sb taille <largeur> <hauteur> <longueur> | contexte <n> | ecraser | undo");
    }
});
