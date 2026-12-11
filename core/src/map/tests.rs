//! Tests for maps: loading the hill map, terrain and objects stopping rounds,
//! and the enemy defending from its barricades.

use std::f32::consts::{FRAC_1_SQRT_2, PI};

use crate::components::{Controller, LifeState, MissionKind, Playbook, Side, Stance, TaskStage};
use crate::data;
use crate::events::SimEvent;
use crate::sim::{Sim, SimConfig};

use super::{Heightfield, MapObject, ObjectKind, yaw_from_heading};

fn run(sim: &mut Sim, seconds: f64) -> Vec<SimEvent> {
    let mut events = Vec::new();
    for _ in 0..(seconds * sim.config.tick_rate_hz) as u32 {
        sim.step();
        events.extend(sim.drain_events());
    }
    events
}

fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[test]
fn hill_map_rises_100_m_to_a_peak_in_the_north_east_corner() {
    let map = data::map("hill").expect("the hill map is embedded");
    assert_eq!(map.size_m, 1024.0);
    let h = map.heights.as_ref().expect("it has terrain");
    assert_eq!((h.samples, h.cell_m), (2049, 0.5));
    // Summit: north-east quarter (+x, -z), about 100 m up.
    let top = map.height_at(440.0, -440.0);
    assert!((top - 100.0).abs() < 5.0, "summit {top:.1} m");
    // The rise covers most of the map: the centre is already well up it...
    let middle = map.height_at(0.0, 0.0);
    assert!((15.0..60.0).contains(&middle), "centre {middle:.1} m");
    // ...and only the far south-west corner is flat, low ground.
    let low = map.height_at(-480.0, 480.0);
    assert!(low.abs() < 6.0, "south-west corner {low:.1} m");
    // Bumpy, not smooth: along most 20 m stretches the ground strays from a
    // straight line by more than 0.25 m somewhere.
    let bumpy = (0..40)
        .filter(|i| {
            let (x0, z) = (-400.0 + *i as f32 * 20.0, 300.0 - *i as f32 * 15.0);
            let (h0, h1) = (map.height_at(x0, z), map.height_at(x0 + 20.0, z));
            (0..=40).any(|k| {
                let t = k as f32 / 40.0;
                let line = h0 + (h1 - h0) * t;
                (map.height_at(x0 + 20.0 * t, z) - line).abs() > 0.25
            })
        })
        .count();
    assert!(bumpy >= 30, "only {bumpy}/40 stretches have bumps");
}

#[test]
fn the_hill_has_spurs_draws_and_a_stream_and_can_be_walked() {
    let map = data::map("hill").unwrap();
    let mean = |x: f32, z: f32| {
        let (mut sum, mut n) = (0.0, 0.0);
        for i in -3..=3 {
            for j in -3..=3 {
                sum += map.height_at(x + i as f32 * 2.0, z + j as f32 * 2.0);
                n += 1.0;
            }
        }
        sum / n
    };
    // 270 m out from the summit, going round from south to west: up onto the
    // south spur, down into the central draw, up onto the west spur.
    let round = |bearing: f32| {
        let b = bearing.to_radians();
        mean(440.0 + 270.0 * b.sin(), -440.0 - 270.0 * b.cos())
    };
    let best = |from: i32, to: i32| {
        (from..=to)
            .map(|b| round(b as f32))
            .fold(f32::MIN, f32::max)
    };
    let low = (200..=240)
        .map(|b| round(b as f32))
        .fold(f32::MAX, f32::min);
    let (south, west) = (best(185, 205), best(240, 262));
    assert!(
        south - low > 8.0 && west - low > 8.0,
        "spurs {south:.0} and {west:.0} m, draw {low:.0} m"
    );
    // Walking straight from Blue's start to the summit crosses a stream
    // bed, lower than both the start and everything after it.
    let blue = map.forces.iter().find(|f| f.side == Side::Blue).unwrap();
    let start = blue.position;
    let along: Vec<f32> = (0..=200)
        .map(|i| {
            let t = i as f32 / 200.0;
            map.height_at(
                start[0] + (440.0 - start[0]) * t,
                start[2] + (-440.0 - start[2]) * t,
            )
        })
        .collect();
    let bed = along.iter().copied().fold(f32::MAX, f32::min);
    assert!(
        bed < start[1] - 2.0,
        "no stream: bed {bed:.1}, start {:.1}",
        start[1]
    );
    // Nowhere is too steep for the player to walk (45 degrees).
    let h = map.heights.as_ref().unwrap();
    for iz in 1..h.samples - 1 {
        for ix in 1..h.samples - 1 {
            let gx = (h.at(ix + 1, iz) - h.at(ix - 1, iz)) / (2.0 * h.cell_m);
            let gz = (h.at(ix, iz + 1) - h.at(ix, iz - 1)) / (2.0 * h.cell_m);
            assert!(gx.hypot(gz) < 1.0, "too steep at sample {ix}, {iz}");
        }
    }
}

#[test]
fn forces_start_at_the_foot_and_on_the_top() {
    let map = data::map("hill").unwrap();
    let blue = map.forces.iter().find(|f| f.side == Side::Blue).unwrap();
    let red = map.forces.iter().find(|f| f.side == Side::Red).unwrap();
    assert!(blue.led_by_player && blue.controller == Controller::Player);
    assert_eq!(red.controller, Controller::Ai);
    assert!(matches!(
        red.mission.as_ref().map(|m| &m.kind),
        Some(MissionKind::DefendArea { .. })
    ));
    assert!(matches!(
        blue.mission.as_ref().map(|m| &m.kind),
        Some(MissionKind::AttackArea { .. })
    ));
    // Blue at the foot in the far corner, Red on the top: ~1 km apart (beyond
    // the 750 m sight limit) and ~100 m higher.
    let d = flat(blue.position, red.position);
    assert!((1000.0..1100.0).contains(&d), "{d:.0} m apart");
    assert!(red.position[1] - blue.position[1] > 90.0);
}

#[test]
fn soldiers_stand_on_the_ground() {
    let mut sim = Sim::new(SimConfig::default());
    sim.start_map("hill").unwrap();
    run(&mut sim, 5.0);
    let map = data::map("hill").unwrap();
    for s in sim.soldiers().iter().filter(|s| !s.is_player) {
        let ground = map.height_at(s.position[0], s.position[2]);
        assert!((s.position[1] - ground).abs() < 1e-3, "{} floats", s.name);
    }
}

#[test]
fn the_enemy_mans_its_barricades_crouched_and_holds_fire() {
    let mut sim = Sim::new(SimConfig::default());
    sim.start_map("hill").unwrap();
    let events = run(&mut sim, 120.0);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SimEvent::ShotFired { .. }))
    );

    let red = sim
        .units()
        .into_iter()
        .find(|u| u.side == Side::Red && u.parent_id.is_none())
        .unwrap();
    assert_eq!(red.playbook, Some(Playbook::PreparedDefence));
    assert_eq!(red.task_stage, Some(TaskStage::InPosition));

    // Every rifleman kneels just behind a barricade, facing over it.
    let map = data::map("hill").unwrap();
    let sections: Vec<u32> = sim
        .units()
        .into_iter()
        .filter(|u| u.parent_id == Some(red.id) && u.name != "Platoon HQ")
        .map(|u| u.id)
        .collect();
    for s in sim
        .soldiers()
        .iter()
        .filter(|s| sections.contains(&s.unit_id))
    {
        assert_eq!(s.stance, Stance::Crouching, "{} isn't crouched", s.name);
        let wall = map
            .objects
            .iter()
            .min_by(|a, b| flat(a.position, s.position).total_cmp(&flat(b.position, s.position)))
            .unwrap();
        let (from, to) = wall.firing_line(0.5);
        let mid = [(from[0] + to[0]) / 2.0, 0.0, (from[2] + to[2]) / 2.0];
        assert!(
            flat(mid, s.position) < 8.0,
            "{} is not at a barricade",
            s.name
        );
        let turn = (s.yaw - wall.defender_yaw()).rem_euclid(2.0 * PI);
        assert!(turn.min(2.0 * PI - turn) < 0.01, "{} faces away", s.name);
    }
}

#[test]
fn the_hill_stops_rounds_fired_into_it() {
    let map = data::map("hill").unwrap();
    // From halfway up, level toward the summit: into the slope.
    let from = [0.0, map.height_at(0.0, 0.0) + 1.5, 0.0];
    let dir = [FRAC_1_SQRT_2, 0.0, -FRAC_1_SQRT_2];
    let hit = map.obstruction(from, dir, 600.0).expect("into the hill");
    assert!(hit > 2.0 && hit < 300.0, "{hit:.0} m");
    // Straight up: nothing.
    assert!(map.obstruction(from, [0.0, 1.0, 0.0], 600.0).is_none());
}

#[test]
fn a_barricade_stops_rounds_below_its_top() {
    let wall = MapObject {
        kind: ObjectKind::Barricade,
        position: [0.0, 0.0, -10.0],
        facing_deg: 180.0, // faces south, toward a shooter at the origin
        length_m: 10.0,
        height_m: 1.0,
        thickness_m: 0.6,
        ..Default::default()
    };
    let north = [0.0, 0.0, -1.0];
    let low = wall.raycast([0.0, 0.5, 0.0], north, 100.0);
    assert!(low.is_some_and(|t| (t - 9.7).abs() < 0.01), "{low:?}");
    assert!(
        wall.raycast([0.0, 1.5, 0.0], north, 100.0).is_none(),
        "over the top"
    );
    assert!(
        wall.raycast([20.0, 0.5, 0.0], north, 100.0).is_none(),
        "beside it"
    );
    // Its defenders stand on the north side, facing south over it.
    let (from, to) = wall.firing_line(0.5);
    assert!(from[2] < -10.0 && to[2] < -10.0);
    let turn = (wall.defender_yaw() - yaw_from_heading(180.0)).rem_euclid(2.0 * PI);
    assert!(
        turn.min(2.0 * PI - turn) < 1e-4,
        "defenders face {}",
        wall.defender_yaw()
    );
}

#[test]
fn rounds_at_a_crouched_defenders_chest_hit_the_sandbags() {
    let mut sim = Sim::new(SimConfig::default());
    sim.start_map("hill").unwrap();
    run(&mut sim, 120.0);
    let map = data::map("hill").unwrap();
    // The defender nearest the middle barricade, and a shooter 30 m in front.
    let wall = &map.objects[1];
    let target = sim
        .soldiers()
        .into_iter()
        .filter(|s| s.side == Side::Red && s.stance == Stance::Crouching)
        .min_by(|a, b| flat(a.position, wall.position).total_cmp(&flat(b.position, wall.position)))
        .unwrap();
    let front = [-wall.yaw().sin(), -wall.yaw().cos()];
    let (sx, sz) = (
        wall.position[0] + front[0] * 30.0,
        wall.position[2] + front[1] * 30.0,
    );
    let eye = [sx, map.height_at(sx, sz) + 0.6, sz];
    // Aim at their middle (0.5 m up): below the 1 m wall.
    let aim = [
        target.position[0],
        target.position[1] + 0.5,
        target.position[2],
    ];
    let dir = [aim[0] - eye[0], aim[1] - eye[1], aim[2] - eye[2]];
    for _ in 0..5 {
        sim.player_fire(eye, dir);
        sim.step();
    }
    let events = run(&mut sim, 0.5);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SimEvent::SoldierKilled { .. }))
    );
    let after = sim
        .soldiers()
        .into_iter()
        .find(|s| s.id == target.id)
        .unwrap();
    assert_ne!(after.life, LifeState::Dead);
}

#[test]
fn a_force_with_no_task_is_idle() {
    let mut def = data::map("hill").unwrap();
    for f in &mut def.forces {
        f.task = None;
        f.mission = None;
    }
    let mut sim = Sim::new(SimConfig::default());
    sim.start_map_def(def);
    let events = run(&mut sim, 30.0);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SimEvent::ShotFired { .. }))
    );
    let red = sim
        .units()
        .into_iter()
        .find(|u| u.side == Side::Red && u.parent_id.is_none())
        .unwrap();
    assert_eq!(red.playbook, Some(Playbook::Harbour));
}

#[test]
fn saves_remember_the_map_and_its_terrain() {
    let mut sim = Sim::new(SimConfig::default());
    sim.start_map("hill").unwrap();
    let save = sim.to_save();
    assert_eq!(save.map_id.as_deref(), Some("hill"));
    let loaded = Sim::from_save(SimConfig::default(), &save);
    let map = loaded.map().unwrap();
    assert_eq!(map.id, "hill");
    assert!(map.heights.is_some());
}

#[test]
fn unknown_map_is_an_error() {
    assert!(Sim::new(SimConfig::default()).start_map("nowhere").is_err());
}

#[test]
fn heights_survive_the_file_format() {
    let field = Heightfield::new(3, 2.0, vec![0.0, 1.0, 2.0, 3.0, 4.5, 5.0, 6.0, 7.0, 8.0]);
    let back = Heightfield::from_bytes(3, 2.0, &field.to_bytes()).unwrap();
    assert_eq!(back, field);
    assert_eq!(back.height_at(0.0, 0.0), 4.5);
    assert!(Heightfield::from_bytes(3, 2.0, &[0; 8]).is_err());
}

#[test]
fn heading_to_yaw() {
    assert_eq!(yaw_from_heading(0.0), 0.0);
    // East (90°) is yaw -π/2: looking down +X.
    assert!((yaw_from_heading(90.0) + std::f32::consts::FRAC_PI_2).abs() < 1e-6);
}

#[test]
fn the_map_has_woods_and_boulders_on_the_ground() {
    let map = data::map("hill").unwrap();
    let trees: Vec<&MapObject> = map
        .objects
        .iter()
        .filter(|o| o.kind == ObjectKind::Tree)
        .collect();
    let boulders: Vec<&MapObject> = map
        .objects
        .iter()
        .filter(|o| o.kind == ObjectKind::Boulder)
        .collect();
    assert!(trees.len() > 1000, "only {} trees", trees.len());
    assert!(boulders.len() > 200, "only {} boulders", boulders.len());
    for t in &trees {
        assert!((t.position[1] - map.height_at(t.position[0], t.position[2])).abs() < 1e-3);
        assert!(t.canopy_m > 0.0 && t.height_m > 5.0);
    }
    // Boulders are partly sunk in.
    for b in &boulders {
        assert!(b.position[1] < map.height_at(b.position[0], b.position[2]));
    }
}

#[test]
fn the_ground_is_forest_under_trees_and_stones_in_the_stream() {
    let map = data::map("hill").unwrap();
    let cover = map.cover.as_ref().expect("it has ground cover");
    let at = |x: f32, z: f32| cover.at(map.size_m, x, z);
    for t in map.objects.iter().filter(|o| o.kind == ObjectKind::Tree) {
        let g = at(t.position[0], t.position[2]);
        assert!(g.forest > 0.4, "no forest floor under a tree: {g:?}");
    }
    let stones = cover.bytes.as_chunks::<4>().0;
    let stones = stones.iter().filter(|c| c[1] > 200 && c[3] > 100).count();
    assert!(stones > 500, "only {stones} squares of stream bed");
    // The open summit is neither.
    let top = at(440.0, -440.0);
    assert!(top.forest < 0.1 && top.bare < 0.5, "{top:?}");
}

#[test]
fn logs_and_stumps_lie_in_the_woods_and_stop_rounds() {
    let map = data::map("hill").unwrap();
    for kind in [ObjectKind::Log, ObjectKind::Stump] {
        let all: Vec<&MapObject> = map.objects.iter().filter(|o| o.kind == kind).collect();
        assert!(all.len() > 40, "only {} {kind:?}s", all.len());
        for o in &all {
            let ground = map.height_at(o.position[0], o.position[2]);
            assert!(o.position[1] <= ground && o.position[1] > ground - 0.3);
        }
        // Straight down onto one: it's in the way before the ground is.
        let o = all[0];
        let above = [o.position[0], o.position[1] + 5.0, o.position[2]];
        let hit = map.obstruction(above, [0.0, -1.0, 0.0], 10.0);
        assert!(hit.is_some_and(|t| t < 5.0 - o.height_m * 0.9), "{hit:?}");
    }
}

#[test]
fn ammo_boxes_wait_inside_the_woods_below_the_summit() {
    let map = data::map("hill").unwrap();
    let summit = [440.0, 0.0, -440.0];
    let forward: Vec<&MapObject> = map
        .objects
        .iter()
        .filter(|o| o.kind == ObjectKind::AmmoBox && flat(o.position, summit) < 250.0)
        .collect();
    assert!(
        forward.len() >= 3,
        "only {} forward ammo boxes",
        forward.len()
    );
    for b in forward {
        // Out of the summit's field of fire, among trees, room to stand,
        // and on the ground.
        assert!(flat(b.position, summit) > 95.0);
        let near = |r: f32| {
            map.objects
                .iter()
                .filter(|o| o.kind == ObjectKind::Tree && flat(o.position, b.position) < r)
                .count()
        };
        assert!(near(15.0) >= 3, "not in the woods: {:?}", b.position);
        assert_eq!(near(2.5), 0, "a trunk in the way at {:?}", b.position);
        let ground = map.height_at(b.position[0], b.position[2]);
        assert!((b.position[1] - ground).abs() < 0.05);
    }
}

#[test]
fn nothing_grows_on_the_starts_the_summit_or_the_barricades() {
    let map = data::map("hill").unwrap();
    let blue = map.forces.iter().find(|f| f.side == Side::Blue).unwrap();
    let summit = [440.0, 0.0, -440.0];
    for o in map
        .objects
        .iter()
        .filter(|o| matches!(o.kind, ObjectKind::Tree | ObjectKind::Boulder))
    {
        assert!(
            flat(o.position, summit) > 80.0,
            "{:?} on the summit",
            o.kind
        );
        assert!(
            flat(o.position, blue.position) > 35.0,
            "{:?} on Blue's start",
            o.kind
        );
        for wall in map
            .objects
            .iter()
            .filter(|w| w.kind == ObjectKind::Barricade)
        {
            assert!(flat(o.position, wall.position) > 10.0);
        }
    }
}

#[test]
fn tree_trunks_and_boulders_stop_rounds() {
    let map = data::map("hill").unwrap();
    for kind in [ObjectKind::Tree, ObjectKind::Boulder] {
        let o = map.objects.iter().find(|o| o.kind == kind).unwrap();
        // Level at its middle height from 10 m south, straight at it.
        let y = o.position[1] + o.height_m.min(2.0) * 0.5;
        let from = [o.position[0], y, o.position[2] + 10.0];
        let hit = map.obstruction(from, [0.0, 0.0, -1.0], 20.0);
        assert!(
            hit.is_some_and(|t| t < 10.0),
            "{kind:?} didn't stop the round ({hit:?})"
        );
    }
}

// ---------------------------------------------------------------- Mortain

fn mortain() -> crate::map::MapDef {
    data::map("mortain").expect("the Mortain map is embedded")
}

#[test]
fn mortain_is_a_battalion_on_a_hill_and_in_a_town_against_six_platoons() {
    let map = mortain();
    assert_eq!(map.size_m, 2048.0);
    let blue: Vec<_> = map.forces.iter().filter(|f| f.side == Side::Blue).collect();
    let red: Vec<_> = map.forces.iter().filter(|f| f.side == Side::Red).collect();
    assert_eq!((blue.len(), red.len()), (12, 6));
    assert_eq!(blue.iter().filter(|f| f.led_by_player).count(), 1);
    // Every defending platoon has three section walls at its post, facing
    // its way, each a metre high above the floor of the trench behind it.
    for f in &blue {
        let facing = f.yaw();
        let walls: Vec<&MapObject> = map
            .objects
            .iter()
            .filter(|o| o.kind == ObjectKind::Barricade && flat(o.position, f.position) < 45.0)
            .collect();
        assert_eq!(walls.len(), 3, "{} has {} walls", f.name, walls.len());
        for w in walls {
            let turn = (w.defender_yaw() - facing).rem_euclid(2.0 * PI);
            assert!(
                turn.min(2.0 * PI - turn) < 0.6,
                "{}'s wall faces away",
                f.name
            );
            let (a, b) = w.firing_line(0.5);
            let behind = [(a[0] + b[0]) / 2.0, 0.0, (a[2] + b[2]) / 2.0];
            // A metre of wall in front of whoever kneels in it.
            let kneel = map.height_at(behind[0], behind[2]);
            let cover = w.position[1] + w.height_m - kneel;
            assert!(
                (cover - 1.0).abs() < 0.1,
                "{}: {cover:.2} m of cover",
                f.name
            );
        }
    }
    let count = |k: ObjectKind| map.objects.iter().filter(|o| o.kind == k).count();
    assert!(count(ObjectKind::Building) > 100, "a town");
    assert!(count(ObjectKind::Hedgerow) > 1000, "hedgerow country");
    assert!(count(ObjectKind::Tree) > 5000, "woods");
}

#[test]
fn mortain_can_be_walked_outside_the_trenches() {
    let map = mortain();
    let posts: Vec<[f32; 3]> = map
        .forces
        .iter()
        .filter(|f| f.side == Side::Blue)
        .map(|f| f.position)
        .collect();
    let h = map.heights.as_ref().unwrap();
    let mut steep = 0;
    for iz in 1..h.samples - 1 {
        for ix in 1..h.samples - 1 {
            let gx = (h.at(ix + 1, iz) - h.at(ix - 1, iz)) / (2.0 * h.cell_m);
            let gz = (h.at(ix, iz + 1) - h.at(ix, iz - 1)) / (2.0 * h.cell_m);
            if gx.hypot(gz) < 1.0 {
                continue;
            }
            let p = [
                h.origin[0] + ix as f32 * h.cell_m,
                0.0,
                h.origin[1] + iz as f32 * h.cell_m,
            ];
            // The trenches and foxholes have steep sides.
            if !posts.iter().any(|q| flat(*q, p) < 45.0) {
                steep += 1;
            }
        }
    }
    assert_eq!(steep, 0, "{steep} samples too steep to walk");
}

#[test]
fn buildings_and_hedgerow_banks_stop_rounds() {
    let map = mortain();
    for kind in [ObjectKind::Building, ObjectKind::Hedgerow] {
        let o = map.objects.iter().find(|o| o.kind == kind).unwrap();
        let yaw = o.yaw();
        let front = [-yaw.sin(), -yaw.cos()];
        let from = [
            o.position[0] + front[0] * 20.0,
            o.position[1] + 0.8,
            o.position[2] + front[1] * 20.0,
        ];
        let hit = map.obstruction(from, [-front[0], 0.0, -front[1]], 40.0);
        assert!(hit.is_some_and(|t| t < 20.0), "{kind:?}: {hit:?}");
    }
}

#[test]
fn mortain_defenders_man_their_trenches_and_the_enemy_attacks() {
    let mut sim = Sim::new(SimConfig::default());
    sim.start_map("mortain").unwrap();
    run(&mut sim, 45.0);
    let units = sim.units();
    let platoons = |side: Side| {
        units
            .iter()
            .filter(move |u| u.side == side && u.parent_id.is_none())
            .collect::<Vec<_>>()
    };
    // The AI platoons go into prepared defence (the player's waits for orders).
    let prepared = platoons(Side::Blue)
        .iter()
        .filter(|u| u.playbook == Some(Playbook::PreparedDefence))
        .count();
    assert_eq!(prepared, 11);
    assert!(
        platoons(Side::Red)
            .iter()
            .all(|u| matches!(u.task, Some(crate::components::TaskKind::Attack { .. })))
    );
}
