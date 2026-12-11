//! Map generator (a developer tool). Writes a map folder the core loads:
//!
//! ```text
//! cargo run --release --bin mapgen
//! ```
//!
//! makes every map: `core/data/maps/<id>/` (`map.json`, `heights.bin`,
//! `ground.bin`). Name maps to make only those (`... --bin mapgen -- mortain`).
//! Rebuild the core afterwards so it embeds the new files. The output is deterministic: running
//! it again gives the same map. Hand edits to `map.json` (objects, forces) are
//! overwritten by a re-run, so re-run only when the generated ground changes.
//!
//! Mortain (the battalion defence) is in `mortain.rs`.
//!
//! The "hill" map (the training map): 1024 m square at 0.5 m resolution. The
//! summit (100 m up) sits in the north-east corner. Two spurs with knolls run
//! down from it, with draws between them, to a stream valley along the foot;
//! only the south-west corner is low ground (see `landform`). Rain has cut
//! gullies in it (`erosion`), and it's rough on a small scale (bumps and
//! hummocks), flattened under objects so they sit level.
//! Red holds the summit behind sandbag barricades facing south-west; Blue (the
//! player's platoon) starts in the south-west corner, about 1050 m from the
//! summit, with an ammo box behind it. Woods, lone trees and boulders are
//! scattered over the map, kept off the starts, the barricades and the
//! summit's field of fire. The slopes are more wooded than the low ground,
//! and a forest winds up the central draw from near Blue's start to the edge
//! of the summit's field of fire: a covered way up, with trunks thick enough
//! to hide a soldier.

mod cover;
mod erosion;
mod landform;
mod mortain;
mod sketch;

use std::f32::consts::FRAC_1_SQRT_2;
use std::fs;
use std::path::PathBuf;

use ltw_core::components::{Area, Controller, Mission, MissionKind, Side};
use ltw_core::map::{
    ForceDef, GroundDef, Heightfield, MapDef, MapObject, ObjectKind, TerrainDef, yaw_from_heading,
};
use ltw_core::rng::SimRng;

const SIZE_M: f32 = 1024.0;
const CELL_M: f32 = 0.5;
const SAMPLES: usize = (SIZE_M / CELL_M) as usize + 1;

/// The summit (x, z), and where Blue's platoon starts.
const SUMMIT: [f32; 2] = [440.0, -440.0];
const BLUE_START: [f32; 2] = [
    SUMMIT[0] - BLUE_DISTANCE_M * FRAC_1_SQRT_2,
    SUMMIT[1] + BLUE_DISTANCE_M * FRAC_1_SQRT_2,
];
/// Objects stand on level ground: flat under them, blending back to the
/// natural ground over this distance (m).
const PAD_BLEND_M: f32 = 1.5;

/// Woods: a tree is tried every `TREE_SPACING_M`; where the woods noise
/// (wavelength `WOODS_WAVE_M`) is high, most attempts become trees.
const TREE_SPACING_M: f32 = 9.0;
const WOODS_WAVE_M: f32 = 170.0;
/// Woods noise above this starts to be wooded, fully wooded by the second.
const WOODS_EDGE: (f32, f32) = (0.55, 0.75);
/// Chance of a lone tree in open ground.
const LONE_TREE_CHANCE: f32 = 0.012;
const TREE_HEIGHT: (f32, f32) = (8.0, 18.0);
/// Most trunks are wider than a soldier (0.5 m), so they're cover.
const TRUNK_DIAMETER: (f32, f32) = (0.45, 0.9);
/// On the hill's slopes (between these heights, m) woods start this much
/// lower on the woods noise, so there are more of them.
const SLOPE_BAND_M: (f32, f32) = (12.0, 92.0);
const SLOPE_WOODS_BONUS: f32 = 0.12;
/// The forest up the hill: its middle line runs out from the summit along
/// this compass bearing, from `FOREST_FROM_M` to `FOREST_TO_M` out, winding
/// up to `FOREST_WIND_M` either side (over `FOREST_WIND_WAVE_M`). It's
/// `FOREST_HALF_WIDTH_M` wide either side of that line, thinning out over
/// `FOREST_EDGE_M`.
const FOREST_BEARING: f32 = 215.0;
const FOREST_FROM_M: f32 = 95.0;
const FOREST_TO_M: f32 = 930.0;
const FOREST_WIND_M: f32 = 70.0;
const FOREST_WIND_WAVE_M: f32 = 260.0;
const FOREST_HALF_WIDTH_M: f32 = 55.0;
const FOREST_EDGE_M: f32 = 30.0;
/// In the forest a second tree is tried in each `TREE_SPACING_M` cell (on a
/// grid offset by half a cell), kept with this chance at the forest's
/// middle, but never closer than `TRUNK_GAP_M` to another trunk.
const FOREST_EXTRA_CHANCE: f32 = 0.85;
const TRUNK_GAP_M: f32 = 3.0;
/// The canopy's radius, as a share of the tree's height.
const CANOPY_SHARE: (f32, f32) = (0.17, 0.27);
/// Boulders: spots tried, the chance each is kept (in the open, beside the
/// stream, on steep ground), and their size across (m).
const BOULDER_TRIES: usize = 26_000;
const BOULDER_CHANCE: (f32, f32, f32) = (0.016, 0.22, 0.07);
const BOULDER_SIZE: (f32, f32) = (0.6, 2.4);
/// "Beside the stream" is this far from the middle of it (m); "steep" is at
/// least this (rise over run).
const BOULDER_STREAM_M: (f32, f32) = (2.0, 14.0);
const BOULDER_STEEP: f32 = 0.3;
/// Fallen logs and stumps, in the woods: spots tried, the chance of each
/// where the trees are thickest, and how much bigger than the models (the
/// log is 3.05 x 0.28 x 0.28 m, the stump 1.59 x 0.57 x 1.43 m).
const DEADWOOD_TRIES: usize = 16_000;
const LOG_CHANCE: f32 = 0.05;
const STUMP_CHANCE: f32 = 0.05;
const LOG_SCALE: (f32, f32) = (1.3, 2.0);
const STUMP_SCALE: (f32, f32) = (0.7, 1.1);
/// Trees this close make it woods, and this many make it thick (m).
const WOODS_REACH_M: f32 = 14.0;
const WOODS_THICK: f32 = 5.0;

/// Model variants per kind (the client picks model n, wrapping).
const VARIANTS: u8 = 4;
/// No trees or boulders this close to: the summit, Blue's start, and any
/// placed object (m).
const SUMMIT_CLEAR_M: f32 = 90.0;
const START_CLEAR_M: f32 = 40.0;
const OBJECT_CLEAR_M: f32 = 12.0;
/// ...or the middle of the stream (m).
const STREAM_CLEAR_M: f32 = 6.0;

/// Blue starts this far from the summit, toward the south-west.
const BLUE_DISTANCE_M: f32 = 1050.0;
/// Forward ammo boxes: the compass bearings from the summit to look for the
/// tree line along (the forest up the central draw, and the wood to the
/// north-west), how far in from the first trees, and the room kept round
/// each (no trunk this close; no rock or log either) (m).
const AMMO_BEARINGS: [f32; 3] = [195.0, 225.0, 295.0];
const AMMO_INSIDE_M: f32 = 6.0;
const AMMO_CLEAR_M: f32 = 3.0;

/// Barricades on the summit: distance out from it and compass bearings.
const BARRICADE_RING_M: f32 = 48.0;
const FRONT_BEARINGS: [f32; 3] = [195.0, 225.0, 255.0];
const FLANK_BEARINGS: [f32; 2] = [150.0, 300.0];

fn main() {
    let wanted: Vec<String> = std::env::args().skip(1).collect();
    let all = wanted.is_empty();
    if all || wanted.iter().any(|m| m == "hill") {
        hill();
    }
    if all || wanted.iter().any(|m| m == "mortain") {
        let (map, heights, ground) = mortain::build();
        write(&map, &heights, &ground);
    }
}

/// Save a map's folder: map.json, heights.bin, ground.bin.
fn write(map: &MapDef, heights: &[u8], ground: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("data/maps")
        .join(&map.id);
    fs::create_dir_all(&dir).expect("create map folder");
    fs::write(dir.join("heights.bin"), heights).expect("write heights.bin");
    fs::write(dir.join("ground.bin"), ground).expect("write ground.bin");
    let json = serde_json::to_string_pretty(map).expect("map to JSON");
    fs::write(dir.join("map.json"), json + "\n").expect("write map.json");
    let mut counts = std::collections::BTreeMap::new();
    for o in &map.objects {
        *counts.entry(o.kind.name()).or_insert(0) += 1;
    }
    println!(
        "wrote {}: {} objects {counts:?}, {} forces",
        dir.display(),
        map.objects.len(),
        map.forces.len()
    );
}

/// Hill 100, the training map.
fn hill() {
    let mut heights = landform::ground();
    let raw = Heightfield::new(SAMPLES, CELL_M, heights.clone());
    let ground = |x: f32, z: f32| raw.height_at(x, z);

    // Directions from the summit: south-west (toward Blue).
    let sw = [-(0.5_f32).sqrt(), (0.5_f32).sqrt()];
    let from_summit = |d: f32, dir: [f32; 2]| [SUMMIT[0] + dir[0] * d, SUMMIT[1] + dir[1] * d];

    let barricade = |bearing: f32| {
        // Bearing (compass) from the summit: north = -Z, east = +X.
        let rad = bearing.to_radians();
        let p = from_summit(BARRICADE_RING_M, [rad.sin(), -rad.cos()]);
        MapObject {
            kind: ObjectKind::Barricade,
            position: [p[0], ground(p[0], p[1]), p[1]],
            facing_deg: bearing,
            length_m: 14.0,
            height_m: 1.0,
            thickness_m: 0.7,
            ..Default::default()
        }
    };
    let mut objects: Vec<MapObject> = FRONT_BEARINGS
        .iter()
        .chain(FLANK_BEARINGS.iter())
        .map(|b| barricade(*b))
        .collect();
    // An ammo box a few metres behind Blue's start.
    let ammo = from_summit(BLUE_DISTANCE_M + 8.0, sw);
    objects.push(MapObject {
        kind: ObjectKind::AmmoBox,
        position: [ammo[0] + 3.0, ground(ammo[0] + 3.0, ammo[1]), ammo[1]],
        facing_deg: 45.0,
        length_m: 0.9,
        height_m: 0.5,
        thickness_m: 0.55,
        ..Default::default()
    });

    // Level the ground under every object, then stand them on it.
    for o in &objects {
        flatten_under(&mut heights, o);
    }
    let field = Heightfield::new(SAMPLES, CELL_M, heights);
    let ground = |x: f32, z: f32| field.height_at(x, z);
    for o in &mut objects {
        o.position[1] = ground(o.position[0], o.position[2]);
    }

    // Trees and boulders, kept off the forces' starts, the placed objects
    // and the summit (so the defenders have a field of fire).
    let blue_start = from_summit(BLUE_DISTANCE_M, sw);
    let mut clear: Vec<([f32; 2], f32)> =
        vec![(SUMMIT, SUMMIT_CLEAR_M), (blue_start, START_CLEAR_M)];
    clear.extend(
        objects
            .iter()
            .map(|o| ([o.position[0], o.position[2]], OBJECT_CLEAR_M)),
    );
    objects.extend(trees(&field, &clear));

    // Ammo boxes just inside the tree line below the summit, where the
    // attackers can refill before going in. Level the ground under them and
    // stand everything on the new ground.
    let boxes = forward_ammo(&objects);
    let mut heights = field.heights.clone();
    for o in &boxes {
        flatten_under(&mut heights, o);
    }
    let field = Heightfield::new(SAMPLES, CELL_M, heights);
    let ground = |x: f32, z: f32| field.height_at(x, z);
    clear.extend(
        boxes
            .iter()
            .map(|o| ([o.position[0], o.position[2]], AMMO_CLEAR_M)),
    );
    objects.extend(boxes);
    for o in &mut objects {
        o.position[1] = ground(o.position[0], o.position[2]);
    }
    objects.extend(boulders(&field, &clear));
    let fallen = deadwood(&field, &clear, &objects);
    objects.extend(fallen);
    let stream = landform::stream_line();
    let (cover_cells, ground_cover) = cover::ground_cover(
        &field,
        &objects,
        SIZE_M,
        &|x, z| landform::stream_distance(&stream, x, z),
        &|_, _| 0.0,
    );

    let on_ground = |p: [f32; 2]| [p[0], ground(p[0], p[1]), p[1]];
    let summit = on_ground(SUMMIT);
    let forces = vec![
        ForceDef {
            side: Side::Blue,
            controller: Controller::Player,
            led_by_player: true,
            name: "1 Platoon".into(),
            callsign: "11".into(),
            position: on_ground(from_summit(BLUE_DISTANCE_M, sw)),
            facing_deg: 45.0,
            task: None,
            mission: Some(Mission::new(
                "Assault and capture the hilltop",
                MissionKind::AttackArea {
                    area: hilltop(summit),
                },
            )),
        },
        ForceDef {
            side: Side::Red,
            controller: Controller::Ai,
            led_by_player: false,
            name: "Enemy Platoon".into(),
            callsign: "E1".into(),
            // Just behind the summit; the defence plan moves them forward.
            position: on_ground(from_summit(12.0, [-sw[0], -sw[1]])),
            facing_deg: 225.0,
            task: None,
            mission: Some(Mission::new(
                "Hold the summit",
                MissionKind::DefendArea {
                    area: hilltop(summit),
                    facing: yaw_from_heading(225.0),
                },
            )),
        },
    ];

    let map = MapDef {
        id: "hill".into(),
        name: "Hill 100".into(),
        size_m: SIZE_M,
        terrain: Some(TerrainDef {
            samples: SAMPLES,
            cell_m: CELL_M,
            heights_file: "heights.bin".into(),
        }),
        ground: Some(GroundDef {
            cells: cover_cells,
            file: "ground.bin".into(),
        }),
        objects,
        forces,
        heights: None,
        cover: None,
        index: None,
    };

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/maps/hill");
    fs::create_dir_all(&dir).expect("create map folder");
    fs::write(dir.join("heights.bin"), field.to_bytes()).expect("write heights.bin");
    fs::write(dir.join("ground.bin"), ground_cover).expect("write ground.bin");
    let json = serde_json::to_string_pretty(&map).expect("map to JSON");
    fs::write(dir.join("map.json"), json + "\n").expect("write map.json");

    let (lo, hi) = field
        .heights
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), h| (lo.min(*h), hi.max(*h)));
    println!(
        "wrote {}: {SAMPLES}x{SAMPLES} heights ({CELL_M} m), {lo:.1}..{hi:.1} m, {} objects, {} forces",
        dir.display(),
        map.objects.len(),
        map.forces.len()
    );
    println!("rebuild the core to embed it (cargo build)");
}

/// Ammo boxes a few metres inside the tree line below the summit: along each
/// of `AMMO_BEARINGS`, find where the trees start, go a little further in,
/// and take the first spot with room between the trunks. Facing away from
/// the summit, toward whoever comes up through the trees.
fn forward_ammo(objects: &[MapObject]) -> Vec<MapObject> {
    let trees: Vec<[f32; 2]> = objects
        .iter()
        .filter(|o| o.kind == ObjectKind::Tree)
        .map(|o| [o.position[0], o.position[2]])
        .collect();
    let mut out = Vec::new();
    for bearing in AMMO_BEARINGS {
        let rad = bearing.to_radians();
        let dir = [rad.sin(), -rad.cos()];
        let at = |d: f32| [SUMMIT[0] + dir[0] * d, SUMMIT[1] + dir[1] * d];
        // The tree line: the third-nearest trunk within 8 m of this line.
        let mut along: Vec<f32> = trees
            .iter()
            .filter_map(|t| {
                let (dx, dz) = (t[0] - SUMMIT[0], t[1] - SUMMIT[1]);
                let d = dx * dir[0] + dz * dir[1];
                let off = (dx * dir[1] - dz * dir[0]).abs();
                (d > SUMMIT_CLEAR_M && off < 8.0).then_some(d)
            })
            .collect();
        along.sort_by(f32::total_cmp);
        let Some(edge) = along.get(2) else { continue };
        let room = |p: [f32; 2]| {
            trees
                .iter()
                .all(|t| (t[0] - p[0]).hypot(t[1] - p[1]) >= AMMO_CLEAR_M)
        };
        let spot = (0..12)
            .map(|k| edge + AMMO_INSIDE_M + k as f32)
            .flat_map(|d| {
                [0.0, -2.0, 2.0].map(|side| {
                    let p = at(d);
                    [p[0] + dir[1] * side, p[1] - dir[0] * side]
                })
            })
            .find(|p| room(*p));
        let Some(p) = spot else { continue };
        out.push(MapObject {
            kind: ObjectKind::AmmoBox,
            position: [p[0], 0.0, p[1]],
            facing_deg: (bearing + 180.0).rem_euclid(360.0),
            length_m: 0.9,
            height_m: 0.5,
            thickness_m: 0.55,
            ..Default::default()
        });
    }
    out
}

/// Is a spot inside any clear zone?
fn in_clear(x: f32, z: f32, clear: &[([f32; 2], f32)]) -> bool {
    clear
        .iter()
        .any(|(c, r)| (x - c[0]).powi(2) + (z - c[1]).powi(2) < r * r)
}

/// Woods and lone trees: one attempt per `TREE_SPACING_M` cell, jittered,
/// kept with a chance set by the woods noise (higher on the hill's slopes
/// and in the forest up it). Then a second, offset pass thickens the forest.
fn trees(field: &Heightfield, clear: &[([f32; 2], f32)]) -> Vec<MapObject> {
    let mut rng = SimRng::new(2024);
    let range = |r: (f32, f32), rng: &mut SimRng| r.0 + (r.1 - r.0) * rng.unit();
    let half = SIZE_M * 0.5 - 4.0;
    let stream = landform::stream_line();
    let wet = |x: f32, z: f32| landform::stream_distance(&stream, x, z) < STREAM_CLEAR_M;
    let cells = (SIZE_M / TREE_SPACING_M) as i32;
    let tree = |x: f32, z: f32, rng: &mut SimRng| {
        let (height, trunk, canopy) = (
            range(TREE_HEIGHT, rng),
            range(TRUNK_DIAMETER, rng),
            range(CANOPY_SHARE, rng),
        );
        let (facing, variant) = (rng.unit() * 360.0, rng.below(VARIANTS as u32) as u8);
        MapObject {
            kind: ObjectKind::Tree,
            position: [x, field.height_at(x, z), z],
            facing_deg: facing,
            length_m: trunk,
            height_m: height,
            thickness_m: trunk,
            variant,
            canopy_m: height * canopy,
        }
    };
    let mut out = Vec::new();
    for cz in 0..cells {
        for cx in 0..cells {
            // Draw every number every time, so a change in one place doesn't
            // reshuffle the whole map.
            let jitter = [rng.unit(), rng.unit()];
            let keep = rng.unit();
            let candidate = tree(0.0, 0.0, &mut rng);
            let x = -half + (cx as f32 + jitter[0]) * TREE_SPACING_M;
            let z = -half + (cz as f32 + jitter[1]) * TREE_SPACING_M;
            if x.abs() > half || z.abs() > half || in_clear(x, z, clear) || wet(x, z) {
                continue;
            }
            let woods = value_noise(x / WOODS_WAVE_M, z / WOODS_WAVE_M, 10) * 0.5 + 0.5;
            let on_slope = (SLOPE_BAND_M.0..SLOPE_BAND_M.1).contains(&landform::hill(x, z));
            let edge = if on_slope {
                (
                    WOODS_EDGE.0 - SLOPE_WOODS_BONUS,
                    WOODS_EDGE.1 - SLOPE_WOODS_BONUS,
                )
            } else {
                WOODS_EDGE
            };
            let t = ((woods - edge.0) / (edge.1 - edge.0)).clamp(0.0, 1.0);
            let chance = (LONE_TREE_CHANCE + smooth(t) * 0.9).max(forest(x, z) * 0.95);
            if keep >= chance {
                continue;
            }
            out.push(MapObject {
                position: [x, field.height_at(x, z), z],
                ..candidate
            });
        }
    }

    // Thicken the forest: a second tree per cell, half a cell over.
    let mut rng = SimRng::new(2025);
    let mut extra = Vec::new();
    for cz in 0..cells {
        for cx in 0..cells {
            let jitter = [rng.unit(), rng.unit()];
            let keep = rng.unit();
            let candidate = tree(0.0, 0.0, &mut rng);
            let x = -half + (cx as f32 + 0.5 + jitter[0]) * TREE_SPACING_M;
            let z = -half + (cz as f32 + 0.5 + jitter[1]) * TREE_SPACING_M;
            if x.abs() > half || z.abs() > half || in_clear(x, z, clear) || wet(x, z) {
                continue;
            }
            if keep >= forest(x, z) * FOREST_EXTRA_CHANCE {
                continue;
            }
            let crowded = out.iter().chain(extra.iter()).any(|o: &MapObject| {
                (o.position[0] - x).powi(2) + (o.position[2] - z).powi(2) < TRUNK_GAP_M.powi(2)
            });
            if crowded {
                continue;
            }
            extra.push(MapObject {
                position: [x, field.height_at(x, z), z],
                ..candidate
            });
        }
    }
    out.extend(extra);
    out
}

/// How much a spot is in the forest up the hill: 1 inside, falling to 0 at
/// its edges and ends.
fn forest(x: f32, z: f32) -> f32 {
    // Along the forest's line (distance out from the summit) and across it.
    let rad = FOREST_BEARING.to_radians();
    let out_dir = [rad.sin(), -rad.cos()];
    let side_dir = [-out_dir[1], out_dir[0]];
    let (dx, dz) = (x - SUMMIT[0], z - SUMMIT[1]);
    let along = dx * out_dir[0] + dz * out_dir[1];
    let across = dx * side_dir[0] + dz * side_dir[1];
    if !(FOREST_FROM_M..FOREST_TO_M).contains(&along) {
        return 0.0;
    }
    let off = (across - forest_wind(along)).abs() - FOREST_HALF_WIDTH_M;
    let side = 1.0 - smooth((off / FOREST_EDGE_M).clamp(0.0, 1.0));
    // Ragged ends rather than a straight cut.
    let ends = ((along - FOREST_FROM_M) / 25.0).min((FOREST_TO_M - along) / 60.0);
    side * smooth(ends.clamp(0.0, 1.0))
}

/// How far the forest's middle line winds to the side, `along` metres out.
fn forest_wind(along: f32) -> f32 {
    FOREST_WIND_M * value_noise(along / FOREST_WIND_WAVE_M, 0.5, 42)
}

/// The middle of the forest, `along` metres out from the summit.
fn forest_line(along: f32) -> [f32; 2] {
    let rad = FOREST_BEARING.to_radians();
    let (out, side) = ([rad.sin(), -rad.cos()], [rad.cos(), rad.sin()]);
    let wind = forest_wind(along);
    [
        SUMMIT[0] + out[0] * along + side[0] * wind,
        SUMMIT[1] + out[1] * along + side[1] * wind,
    ]
}

/// Boulders, a quarter sunk into the ground: a few anywhere, more on steep
/// ground, most along the stream.
fn boulders(field: &Heightfield, clear: &[([f32; 2], f32)]) -> Vec<MapObject> {
    let mut rng = SimRng::new(77);
    let half = SIZE_M * 0.5 - 4.0;
    let stream = landform::stream_line();
    let mut out = Vec::new();
    for _ in 0..BOULDER_TRIES {
        let (x, z) = (
            -half + 2.0 * half * rng.unit(),
            -half + 2.0 * half * rng.unit(),
        );
        let keep = rng.unit();
        let size = BOULDER_SIZE.0 + (BOULDER_SIZE.1 - BOULDER_SIZE.0) * rng.unit();
        let (deep, tall) = (0.6 + 0.4 * rng.unit(), 0.5 + 0.3 * rng.unit());
        let (facing, variant) = (rng.unit() * 360.0, rng.below(VARIANTS as u32) as u8);
        let water = landform::stream_distance(&stream, x, z);
        let (open, wet, steep) = BOULDER_CHANCE;
        let chance = if (BOULDER_STREAM_M.0..BOULDER_STREAM_M.1).contains(&water) {
            wet
        } else if cover::slope(field, x, z) >= BOULDER_STEEP {
            steep
        } else {
            open
        };
        if keep >= chance || in_clear(x, z, clear) {
            continue;
        }
        let height = size * tall;
        out.push(MapObject {
            kind: ObjectKind::Boulder,
            position: [x, field.height_at(x, z) - height * 0.25, z],
            facing_deg: facing,
            length_m: size,
            height_m: height,
            thickness_m: size * deep,
            variant,
            canopy_m: 0.0,
        });
    }
    out
}

/// Fallen logs and stumps in the woods, clear of what's already standing.
fn deadwood(
    field: &Heightfield,
    clear: &[([f32; 2], f32)],
    standing: &[MapObject],
) -> Vec<MapObject> {
    let mut rng = SimRng::new(411);
    let half = SIZE_M * 0.5 - 6.0;
    let mut out: Vec<MapObject> = Vec::new();
    for _ in 0..DEADWOOD_TRIES {
        let (x, z) = (
            -half + 2.0 * half * rng.unit(),
            -half + 2.0 * half * rng.unit(),
        );
        let (keep, big, turn) = (rng.unit(), rng.unit(), rng.unit());
        if in_clear(x, z, clear) {
            continue;
        }
        let d = |o: &MapObject| (o.position[0] - x).hypot(o.position[2] - z);
        let trees = standing
            .iter()
            .filter(|o| o.kind == ObjectKind::Tree && d(o) < WOODS_REACH_M)
            .count();
        let thick = (trees as f32 / WOODS_THICK).min(1.0);
        if trees < 2 || keep >= thick * (LOG_CHANCE + STUMP_CHANCE) {
            continue;
        }
        let is_log = keep < thick * LOG_CHANCE;
        let room = if is_log { 2.0 } else { 1.4 };
        if standing.iter().chain(&out).any(|o| d(o) < room) {
            continue;
        }
        let ground = field.height_at(x, z);
        out.push(if is_log {
            let s = LOG_SCALE.0 + (LOG_SCALE.1 - LOG_SCALE.0) * big;
            // Logs lie across the slope (their front faces downhill).
            let (dx, dz) = cover::downhill(field, x, z);
            let facing = dx.atan2(-dz).to_degrees() + (turn - 0.5) * 30.0;
            MapObject {
                kind: ObjectKind::Log,
                position: [x, ground - 0.06, z],
                facing_deg: facing.rem_euclid(360.0),
                length_m: 3.05 * s,
                height_m: 0.28 * s,
                thickness_m: 0.28 * s,
                ..Default::default()
            }
        } else {
            let s = STUMP_SCALE.0 + (STUMP_SCALE.1 - STUMP_SCALE.0) * big;
            MapObject {
                kind: ObjectKind::Stump,
                position: [x, ground - 0.08, z],
                facing_deg: turn * 360.0,
                length_m: 1.59 * s,
                height_m: 0.57 * s,
                thickness_m: 1.43 * s,
                ..Default::default()
            }
        });
    }
    out
}

/// Level the ground under an object at the height of its centre: flat under
/// its footprint, blending back to the natural ground over `PAD_BLEND_M`.
fn flatten_under(heights: &mut [f32], o: &MapObject) {
    let half = SIZE_M * 0.5;
    let target = {
        let f = Heightfield::new(SAMPLES, CELL_M, heights.to_vec());
        f.height_at(o.position[0], o.position[2])
    };
    let yaw = o.yaw();
    let (front, right) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
    let (hl, ht) = (o.length_m * 0.5, o.thickness_m * 0.5);
    let reach = ((hl.max(ht) + PAD_BLEND_M) / CELL_M).ceil() as i64 + 1;
    let (ix0, iz0) = (
        ((o.position[0] + half) / CELL_M) as i64,
        ((o.position[2] + half) / CELL_M) as i64,
    );
    for iz in (iz0 - reach).max(0)..=(iz0 + reach).min(SAMPLES as i64 - 1) {
        for ix in (ix0 - reach).max(0)..=(ix0 + reach).min(SAMPLES as i64 - 1) {
            let x = ix as f32 * CELL_M - half - o.position[0];
            let z = iz as f32 * CELL_M - half - o.position[2];
            // How far outside the footprint (0 inside it).
            let across = (x * right[0] + z * right[1]).abs() - hl;
            let along = (x * front[0] + z * front[1]).abs() - ht;
            let out = across.max(0.0).hypot(along.max(0.0));
            let w = 1.0 - smooth((out / PAD_BLEND_M).clamp(0.0, 1.0));
            let h = &mut heights[iz as usize * SAMPLES + ix as usize];
            *h += (target - *h) * w;
        }
    }
}

/// Smooth noise in -1..1 on a unit grid (bilinear with smoothstep).
fn value_noise(x: f32, z: f32, seed: u32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let (tx, tz) = (smooth(x - x0), smooth(z - z0));
    let c = |dx: f32, dz: f32| lattice((x0 + dx) as i32, (z0 + dz) as i32, seed);
    let top = c(0.0, 0.0) + (c(1.0, 0.0) - c(0.0, 0.0)) * tx;
    let bottom = c(0.0, 1.0) + (c(1.0, 1.0) - c(0.0, 1.0)) * tx;
    top + (bottom - top) * tz
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// A repeatable pseudo-random value in -1..1 for a grid point.
fn lattice(x: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (z as u32).wrapping_mul(0xd816_3841)
        ^ seed.wrapping_mul(0xcb1a_b31f)
        ^ 1985;
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// The summit zone both sides fight over: it takes in the barricade ring and
/// the ground just behind it.
const HILLTOP_RADIUS_M: f32 = BARRICADE_RING_M + 22.0;

fn hilltop(summit: [f32; 3]) -> Area {
    Area {
        name: "the hilltop".into(),
        centre: summit,
        radius: HILLTOP_RADIUS_M,
    }
}
