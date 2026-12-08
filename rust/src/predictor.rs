//! Cœur du mod : détection de période et prolongation d'une structure.
//!
//! Les blocs sont des entiers opaques (id << 8 | data), 0 = air.
//! Repère local : (u, v) = section transversale, 3e axe = profondeur.
//!   - contexte : index = u + U * (v + V * d), d = 0 est la tranche collée à la zone
//!   - cible    : index = u + U * (v + V * k), k = 0 est la tranche collée à la structure

pub const AIR: i32 = 0;

/// Les tranches proches de la zone comptent plus que les lointaines.
const DECAY: f32 = 0.93;
/// On prend la plus petite période dont le score est à moins de TOLERANCE du meilleur.
const TOLERANCE: f32 = 0.03;

pub struct Params {
    pub u: usize,
    pub v: usize,
    pub depth: usize,
    pub length: usize,
    /// false : on ne pose que dans l'air ; true : on remplace tout.
    pub overwrite: bool,
}

pub struct Prediction {
    pub period: usize,
    /// Score du motif retenu, entre 0 et 1.
    pub confidence: f32,
    pub cells: Vec<i32>,
}

pub fn predict(context: &[i32], target: &[i32], p: &Params) -> Option<Prediction> {
    let area = p.u.checked_mul(p.v)?;
    if area == 0 || p.depth == 0 || p.length == 0 {
        return None;
    }
    if context.len() != area.checked_mul(p.depth)? || target.len() != area.checked_mul(p.length)? {
        return None;
    }
    let slice = |d: usize| &context[d * area..(d + 1) * area];

    // Profondeur utile : on ignore les tranches entièrement vides du fond.
    // Si tout le contexte est vide, il n'y a rien à prolonger.
    let depth = (0..p.depth)
        .rev()
        .find(|&d| slice(d).iter().any(|&b| b != AIR))?
        + 1;

    // Score de chaque période candidate : proportion de blocs identiques
    // entre la tranche d et la tranche d + période (les paires air/air sont ignorées).
    let mut scores: Vec<(usize, f32)> = Vec::new();
    for period in 1..=depth / 2 {
        let (mut hit, mut total, mut weight) = (0.0f32, 0.0f32, 1.0f32);
        for d in 0..depth - period {
            for (&a, &b) in slice(d).iter().zip(slice(d + period)) {
                if a == AIR && b == AIR {
                    continue;
                }
                total += weight;
                if a == b {
                    hit += weight;
                }
            }
            weight *= DECAY;
        }
        if total > 0.0 {
            scores.push((period, hit / total));
        }
    }

    let (period, confidence) = if scores.is_empty() {
        (1, 0.0) // une seule tranche exploitable : simple extrusion
    } else {
        let best = scores.iter().map(|s| s.1).fold(0.0, f32::max);
        *scores.iter().find(|s| s.1 >= best - TOLERANCE).unwrap()
    };

    // Prolongation : la tranche k de la zone copie la tranche située
    // exactement `période` blocs derrière elle dans le motif.
    let mut cells = Vec::with_capacity(target.len());
    for k in 0..p.length {
        let src = slice(period - 1 - (k % period));
        let cur = &target[k * area..(k + 1) * area];
        for (&new, &old) in src.iter().zip(cur) {
            cells.push(if !p.overwrite && old != AIR { old } else { new });
        }
    }

    Some(Prediction { period, confidence, cells })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STONE: i32 = 1 << 8;
    const GLASS: i32 = 20 << 8;

    /// Mur de 3 de haut avec une fenêtre tous les 4 blocs.
    fn column(t: i64) -> [i32; 3] {
        if t.rem_euclid(4) == 0 { [STONE, GLASS, STONE] } else { [STONE; 3] }
    }

    #[test]
    fn prolonge_un_mur_periodique() {
        let (depth, length) = (16, 9);
        let p = Params { u: 1, v: 3, depth, length, overwrite: false };
        let context: Vec<i32> = (0..depth).flat_map(|d| column(-(d as i64))).collect();
        let target = vec![AIR; 3 * length];

        let out = predict(&context, &target, &p).unwrap();
        assert_eq!(out.period, 4);
        let expected: Vec<i32> = (0..length).flat_map(|k| column(k as i64 + 1)).collect();
        assert_eq!(out.cells, expected);
    }

    #[test]
    fn ne_remplace_pas_l_existant() {
        let p = Params { u: 1, v: 1, depth: 4, length: 2, overwrite: false };
        let out = predict(&[STONE; 4], &[GLASS, AIR], &p).unwrap();
        assert_eq!(out.cells, vec![GLASS, STONE]);
    }
}
