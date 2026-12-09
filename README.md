# SmartBuild

Mod natif pour [Horizon](https://playhorizon.dev) (Minecraft Java 26.3 réécrit en Rust) : prolonge une structure en
continuant son motif.

## Utilisation

1. Prends un **bâton de blaze** en main.
2. Clic droit sur la face au bout de ton mur ou de ton bâtiment : la zone se colle à cette face, centrée sur le bloc
   visé, et s'étend vers l'extérieur.
3. Bâton en main, un hologramme cyan montre la zone et un cube translucide sur chaque bloc qui sera posé.
4. Le mod lit la structure derrière la face (32 blocs par défaut), trouve la période du motif (une fenêtre tous les 5
   blocs, un créneau tous les 2...) et le prolonge dans la zone. Sans motif, il extrude le profil.

| Commande | Effet |
| --- | --- |
| `/sb taille <largeur> <hauteur> <longueur>` | Taille de la zone (7 × 9 × 12 par défaut) ; elle doit couvrir tout le profil |
| `/sb contexte <n>` | Profondeur analysée derrière la face (2 à 64) |
| `/sb ecraser` | Remplacer aussi les blocs déjà présents dans la zone (non par défaut) |
| `/sb undo` | Annuler la dernière construction (20 niveaux) |

## Limites

- Un élément unique en bout de structure (tour d'angle, pignon) est répété : vise une section « courante ».
- L'hologramme suit tes réglages `/sb` en solo ; sur un serveur distant, il montre la zone par défaut.
- Le bloc est copié, pas le contenu des coffres.

## Structure

- `horizon-mod.toml` : le manifeste, épinglé sur la build Horizon `11cd443`.
- `src/predictor.rs` : détection de période et prolongation (`cargo test`).
- `src/lib.rs` : les hooks (`right_click_block`, commandes `/sb`).
