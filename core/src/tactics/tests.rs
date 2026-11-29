//! Tests for reading the ground: routes keep out of sight, the approach hides
//! the form-up point, attacks come from two directions.

use crate::components::Area;
use crate::map::{MapDef, MapObject, ObjectKind};
use crate::rng::SimRng;

use super::ground::{Ground, flat};
use super::route::simplify;
use super::sites::{angle_between, bearing};
use super::{attack_sites, choose_approach, covered_route, weights};

fn flat_map(objects: Vec<MapObject>) -> MapDef {
    let mut map = MapDef {
        id: "test".into(),
        name: "test".into(),
        size_m: 1200.0,
        terrain: None,
        objects,
        forces: Vec::new(),
        heights: None,
        index: None,
    };
    map.prepare();
    map
}

/// A wall `length` long, `height` high, centred at (x, z), running east-west.
fn wall(x: f32, z: f32, length: f32, height: f32) -> MapObject {
    MapObject {
        kind: ObjectKind::Barricade,
        position: [x, 0.0, z],
        facing_deg: 180.0,
        length_m: length,
        height_m: height,
        thickness_m: 1.0,
        ..Default::default()
    }
}

#[test]
fn a_route_detours_behind_a_wall_rather_than_cross_open_ground() {
    // An enemy at the origin watches the ground to the south. A long wall
    // 180 m south hides the strip behind it.
    let map = flat_map(vec![wall(0.0, 180.0, 300.0, 4.0)]);
    let mut ground = Ground::new(&map, &[[0.0; 3]]);
    let (route, _) = covered_route(&mut ground, [-250.0, 0.0, 100.0], [250.0, 0.0, 100.0]).unwrap();
    let deepest = route.points().iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    assert!(deepest > 180.0, "stayed in the open: {:?}", route.points());
    assert!(route.len() <= crate::components::MAX_ROUTE);
    assert_eq!(route.points().last(), Some(&[250.0, 0.0, 100.0]));

    // With nobody watching, it walks straight across.
    let mut open = Ground::new(&map, &[]);
    let (route, cost) =
        covered_route(&mut open, [-250.0, 0.0, 100.0], [250.0, 0.0, 100.0]).unwrap();
    let deepest = route.points().iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    assert!(deepest < 120.0, "{:?}", route.points());
    assert!(cost < 560.0, "{cost}");
}

#[test]
fn cover_and_canopy_are_read_from_the_objects() {
    let tree = MapObject {
        kind: ObjectKind::Tree,
        position: [100.0, 0.0, 0.0],
        canopy_m: 4.0,
        ..Default::default()
    };
    let boulder = MapObject {
        kind: ObjectKind::Boulder,
        position: [-100.0, 0.0, 0.0],
        length_m: 2.0,
        height_m: 1.5,
        ..Default::default()
    };
    let map = flat_map(vec![tree, boulder]);
    let ground = Ground::new(&map, &[[0.0, 0.0, -300.0]]);
    assert_eq!(ground.cover_near([-102.0, 0.0, 0.0]), weights::HARD_COVER);
    assert_eq!(ground.cover_near([102.0, 0.0, 0.0]), weights::SOFT_COVER);
    assert_eq!(ground.cover_near([0.0, 0.0, 0.0]), 0.0);
    assert!(ground.concealed([101.0, 0.0, 1.0]));
    // Seen, but half hidden under the canopy.
    let under = ground.exposure_of([101.0, 0.0, 1.0]);
    assert!(
        (under - (1.0 - weights::CONCEALMENT)).abs() < 0.01,
        "{under}"
    );
    assert_eq!(ground.exposure_of([0.0, 0.0, 0.0]), 1.0);
}

#[test]
fn the_approach_forms_up_where_the_area_cannot_see() {
    let area = Area {
        name: "the copse".into(),
        centre: [0.0; 3],
        radius: 40.0,
    };
    let from = [0.0, 0.0, 550.0];
    // Open ground: straight down the line, 240 m out.
    let a = choose_approach(Some(&flat_map(Vec::new())), from, &area, &[]).unwrap();
    assert!(
        a.form_up[0].abs() < 0.01 && (a.form_up[2] - 240.0).abs() < 0.01,
        "{:?}",
        a.form_up
    );

    // A wall hides the point 15 degrees round: worth the longer walk.
    let map = flat_map(vec![MapObject {
        facing_deg: 180.0,
        ..wall(-31.0, 116.0, 20.0, 4.0)
    }]);
    let a = choose_approach(Some(&map), from, &area, &[]).unwrap();
    assert!(a.form_up[0] < -50.0, "{:?}", a.form_up);
    let ground = Ground::new(&map, &[[0.0; 3]]);
    assert!(ground.exposure_of(a.form_up) < 0.01);
    assert!(a.facing.abs() < 0.5, "faces the area: {}", a.facing);
    assert_eq!(a.route.points().last(), Some(&a.form_up));

    // Already close: no approach needed.
    assert!(choose_approach(Some(&map), [0.0, 0.0, 200.0], &area, &[]).is_none());
}

#[test]
fn an_attack_comes_from_two_directions_with_crossing_fire() {
    let map = flat_map(Vec::new());
    let enemies: Vec<[f32; 3]> = (0..8)
        .map(|i| {
            let b = i as f32 * std::f32::consts::TAU / 8.0;
            [20.0 * b.sin(), 0.0, -20.0 * b.cos()]
        })
        .collect();
    let ground = Ground::new(&map, &enemies);
    for seed in 0..10 {
        let mut rng = SimRng::new(seed);
        let from = [0.0, 0.0, 400.0];
        let sites = attack_sites(&ground, [0.0; 3], from, &enemies, 2, &mut rng).unwrap();
        assert_eq!(sites.fire_bases.len(), 2);
        let fb: Vec<f32> = sites
            .fire_bases
            .iter()
            .map(|p| bearing([0.0; 3], *p))
            .collect();
        // Fire bases spread for crossfire...
        assert!(
            angle_between(fb[0], fb[1]) >= weights::FIRE_BASE_MIN_SPREAD_DEG.to_radians() - 0.01
        );
        // ...and the assault comes from at least 60 degrees round from each.
        let assault = bearing([0.0; 3], sites.form_up);
        for b in &fb {
            assert!(
                angle_between(*b, assault) >= weights::MIN_ATTACK_ANGLE_DEG.to_radians() - 0.01,
                "seed {seed}: fire from {b}, assault from {assault}"
            );
        }
        // Fire bases are on our side of the objective.
        for p in &sites.fire_bases {
            assert!(flat(*p, from) < flat([0.0; 3], from), "{p:?}");
        }
    }
}

#[test]
fn a_fire_base_must_see_what_it_shoots_at() {
    // A ring of tall walls round the objective, open only to the east.
    let mut walls = Vec::new();
    for k in 0..12 {
        let b = (k as f32 * 30.0).to_radians();
        if (60.0..=120.0).contains(&(k as f32 * 30.0)) {
            continue;
        }
        walls.push(MapObject {
            facing_deg: k as f32 * 30.0,
            ..wall(60.0 * b.sin(), -60.0 * b.cos(), 40.0, 6.0)
        });
    }
    let map = flat_map(walls);
    let ground = Ground::new(&map, &[[0.0; 3]]);
    let mut rng = SimRng::new(1);
    // Coming from the south-east: the only fire base that sees in is east.
    let sites = attack_sites(
        &ground,
        [0.0; 3],
        [300.0, 0.0, 300.0],
        &[[0.0; 3]],
        1,
        &mut rng,
    )
    .unwrap();
    let b = bearing([0.0; 3], sites.fire_bases[0]).to_degrees();
    assert!((50.0..=130.0).contains(&b), "fire base at bearing {b}");
}

#[test]
fn routes_are_cut_to_the_turns() {
    let mut points: Vec<[f32; 3]> = (0..20).map(|i| [i as f32 * 16.0, 0.0, 0.0]).collect();
    points.extend((1..20).map(|i| [304.0, 0.0, i as f32 * 16.0]));
    let cut = simplify(&points, 8);
    assert_eq!(cut, vec![[304.0, 0.0, 0.0], [304.0, 0.0, 304.0]]);
    // A zig-zag keeps no more than the limit, and always the end.
    let zig: Vec<[f32; 3]> = (0..40)
        .map(|i| [i as f32 * 16.0, 0.0, if i % 2 == 0 { 0.0 } else { 16.0 }])
        .collect();
    let cut = simplify(&zig, 8);
    assert!(cut.len() <= 8);
    assert_eq!(cut.last(), zig.last());
}
