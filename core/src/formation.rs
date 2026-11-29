//! Formations: where each member of a unit stands relative to the unit's
//! anchor point. Pure functions (no ECS), so they can be tested on their own.
//!
//! Offsets are (right, forward) in metres, in the unit's facing. The leader
//! (the section commander) stands at or near the anchor; Alpha takes the left
//! side and Bravo the right; members in no fire team (the Carl G gunner, or a
//! platoon HQ) go to the rear, or split left and right if the unit has no
//! fire teams at all. Works for any number of members, so a unit with
//! casualties re-forms properly.
//!
//! | Shape         | Use                                                    |
//! |---------------|--------------------------------------------------------|
//! | SingleFile    | Woods, narrow tracks, night: easiest to control        |
//! | File          | Roads and hedgerows: two lines, one each side          |
//! | Arrowhead     | Open country: fire forward and to both flanks (default)|
//! | Spearhead     | Probing: one team leads in file, the other follows     |
//! | Diamond       | All-round: groups front, left, right and rear          |
//! | ExtendedLine  | Assault or defence: everyone abreast, max fire forward |

use serde::{Deserialize, Serialize};

use crate::components::FireTeam;

/// The shape of a formation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FormationShape {
    SingleFile,
    File,
    #[default]
    Arrowhead,
    Spearhead,
    Diamond,
    ExtendedLine,
}

impl FormationShape {
    pub const ALL: [Self; 6] = [
        Self::SingleFile,
        Self::File,
        Self::Arrowhead,
        Self::Spearhead,
        Self::Diamond,
        Self::ExtendedLine,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::SingleFile => "single_file",
            Self::File => "file",
            Self::Arrowhead => "arrowhead",
            Self::Spearhead => "spearhead",
            Self::Diamond => "diamond",
            Self::ExtendedLine => "extended_line",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// How far apart members stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Spacing {
    /// Night, woods, or moving fast when contact is unlikely.
    Close,
    /// Under threat: one burst or grenade can't hit several men.
    #[default]
    Open,
}

impl Spacing {
    pub fn name(self) -> &'static str {
        match self {
            Self::Close => "close",
            Self::Open => "open",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "close" => Some(Self::Close),
            "open" => Some(Self::Open),
            _ => None,
        }
    }

    /// Distance between neighbours (m).
    pub fn metres(self) -> f32 {
        match self {
            Self::Close => tuning::CLOSE_M,
            Self::Open => tuning::OPEN_M,
        }
    }
}

/// Spacing values. They'll move into data files later.
pub mod tuning {
    /// Distance between neighbours in close order (m).
    pub const CLOSE_M: f32 = 3.0;
    /// Distance between neighbours in open order (m).
    pub const OPEN_M: f32 = 7.0;
}

/// One member, as a formation sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    /// The unit's leader (section commander) stands at the anchor.
    pub leader: bool,
    pub team: Option<FireTeam>,
}

/// Each member's (right, forward) offset, in the order given. `members` should
/// be in the unit's own order (the soldiers' slots), leader first.
pub fn offsets(shape: FormationShape, spacing: Spacing, members: &[Member]) -> Vec<(f32, f32)> {
    let s = spacing.metres();
    let n = members.len();
    let mut out = vec![(0.0, 0.0); n];
    if n == 0 {
        return out;
    }

    // Who goes where: the leader, the left group, the right group, the rest.
    let leader = members.iter().position(|m| m.leader);
    let mut left: Vec<usize> = Vec::new();
    let mut right: Vec<usize> = Vec::new();
    let mut rest: Vec<usize> = Vec::new();
    let has_teams = members.iter().any(|m| m.team.is_some());
    for (i, m) in members.iter().enumerate() {
        if Some(i) == leader {
            continue;
        }
        match (m.team, has_teams) {
            (Some(FireTeam::Alpha), _) => left.push(i),
            (Some(FireTeam::Bravo), _) => right.push(i),
            (None, true) => rest.push(i),
            // No fire teams (a platoon HQ): alternate sides.
            (None, false) => {
                if left.len() <= right.len() {
                    left.push(i)
                } else {
                    right.push(i)
                }
            }
        }
    }
    let mut put = |i: usize, right_m: f32, forward_m: f32| out[i] = (right_m, forward_m);

    match shape {
        FormationShape::SingleFile => {
            // Left group, leader, right group, rest: one behind another.
            let order: Vec<usize> = left
                .iter()
                .copied()
                .chain(leader)
                .chain(right.iter().copied())
                .chain(rest.iter().copied())
                .collect();
            let lead_at = leader
                .and_then(|l| order.iter().position(|i| *i == l))
                .unwrap_or(0) as f32;
            for (k, i) in order.into_iter().enumerate() {
                put(i, 0.0, (lead_at - k as f32) * s);
            }
        }
        FormationShape::File => {
            // Two lines either side, the leader at the head between them.
            if let Some(l) = leader {
                put(l, 0.0, s * 0.5);
            }
            for (k, i) in left.iter().enumerate() {
                put(*i, -s * 0.6, -(k as f32) * s);
            }
            for (k, i) in right.iter().enumerate() {
                put(*i, s * 0.6, -(k as f32) * s);
            }
            let back = left.len().max(right.len()) as f32;
            for (k, i) in rest.iter().enumerate() {
                put(*i, 0.0, -(back + k as f32) * s);
            }
        }
        FormationShape::Arrowhead => {
            // A V pointing forward with the leader at its point.
            if let Some(l) = leader {
                put(l, 0.0, 0.0);
            }
            let arm = s * std::f32::consts::FRAC_1_SQRT_2;
            for (k, i) in left.iter().enumerate() {
                let d = (k + 1) as f32 * arm;
                put(*i, -d, -d);
            }
            for (k, i) in right.iter().enumerate() {
                let d = (k + 1) as f32 * arm;
                put(*i, d, -d);
            }
            for (k, i) in rest.iter().enumerate() {
                put(*i, 0.0, -((k + 1) as f32) * s);
            }
        }
        FormationShape::Spearhead => {
            // The left group leads in file; the right group follows behind the
            // leader, staggered left and right.
            if let Some(l) = leader {
                put(l, 0.0, 0.0);
            }
            let ahead = left.len() as f32;
            for (k, i) in left.iter().enumerate() {
                put(*i, 0.0, (ahead - k as f32) * s);
            }
            for (k, i) in right.iter().enumerate() {
                let side = if k % 2 == 0 { -0.6 } else { 0.6 };
                put(*i, side * s, -((k / 2) as f32 + 1.0) * s);
            }
            let back = (right.len() as f32 / 2.0).ceil() + 1.0;
            for (k, i) in rest.iter().enumerate() {
                put(*i, 0.0, -(back + k as f32) * s);
            }
        }
        FormationShape::Diamond => {
            // Groups at four points: the leader forward, a team on each side,
            // the rest at the rear. Each group in a short file at its point.
            let r = s * 2.0;
            if let Some(l) = leader {
                put(l, 0.0, r);
            }
            let group =
                |members: &[usize], at: (f32, f32), out: &mut dyn FnMut(usize, f32, f32)| {
                    let m = members.len() as f32;
                    for (k, i) in members.iter().enumerate() {
                        out(*i, at.0, at.1 + ((m - 1.0) * 0.5 - k as f32) * s * 0.6);
                    }
                };
            group(&left, (-r, 0.0), &mut put);
            group(&right, (r, 0.0), &mut put);
            group(&rest, (0.0, -r), &mut put);
        }
        FormationShape::ExtendedLine => {
            // Everyone abreast: left group, leader and the rest in the middle,
            // right group.
            let order: Vec<usize> = left
                .iter()
                .copied()
                .chain(leader)
                .chain(rest.iter().copied())
                .chain(right.iter().copied())
                .collect();
            let mid = (order.len() as f32 - 1.0) * 0.5;
            for (k, i) in order.into_iter().enumerate() {
                put(i, (k as f32 - mid) * s, 0.0);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::components::FireTeam;

    use super::{FormationShape, Member, Spacing, offsets};

    /// A full rifle section: commander, Alpha (4), Bravo (4), Carl G gunner.
    fn section() -> Vec<Member> {
        let m = |leader, team| Member { leader, team };
        let a = Some(FireTeam::Alpha);
        let b = Some(FireTeam::Bravo);
        vec![
            m(true, None),
            m(false, a),
            m(false, a),
            m(false, a),
            m(false, a),
            m(false, b),
            m(false, b),
            m(false, b),
            m(false, b),
            m(false, None),
        ]
    }

    fn distinct(points: &[(f32, f32)]) -> bool {
        points.iter().enumerate().all(|(i, a)| {
            points[i + 1..]
                .iter()
                .all(|b| (a.0 - b.0).abs() + (a.1 - b.1).abs() > 0.5)
        })
    }

    #[test]
    fn every_shape_gives_everyone_their_own_spot() {
        for shape in FormationShape::ALL {
            for spacing in [Spacing::Close, Spacing::Open] {
                let o = offsets(shape, spacing, &section());
                assert_eq!(o.len(), 10);
                assert!(distinct(&o), "{shape:?} {spacing:?} stacks soldiers: {o:?}");
            }
        }
    }

    #[test]
    fn shapes_look_like_their_names() {
        let s = section();
        // Single file: one line, front to back.
        let f = offsets(FormationShape::SingleFile, Spacing::Open, &s);
        assert!(f.iter().all(|p| p.0 == 0.0));
        // Extended line: all abreast.
        let l = offsets(FormationShape::ExtendedLine, Spacing::Open, &s);
        assert!(l.iter().all(|p| p.1 == 0.0));
        // Arrowhead: the leader is at the point, Alpha left, Bravo right.
        let a = offsets(FormationShape::Arrowhead, Spacing::Open, &s);
        assert!(a.iter().all(|p| p.1 <= a[0].1));
        assert!(a[1..5].iter().all(|p| p.0 < 0.0) && a[5..9].iter().all(|p| p.0 > 0.0));
        // Spearhead: Alpha leads ahead of the leader.
        let sp = offsets(FormationShape::Spearhead, Spacing::Open, &s);
        assert!(sp[1..5].iter().all(|p| p.1 > sp[0].1));
        // Diamond: groups on all four sides.
        let d = offsets(FormationShape::Diamond, Spacing::Open, &s);
        assert!(d[0].1 > 0.0 && d[1].0 < 0.0 && d[5].0 > 0.0 && d[9].1 < 0.0);
    }

    #[test]
    fn open_order_is_wider_than_close() {
        let s = section();
        let span = |o: &[(f32, f32)]| {
            o.iter()
                .fold(0.0_f32, |m, p| m.max(p.0.abs()).max(p.1.abs()))
        };
        for shape in FormationShape::ALL {
            let close = span(&offsets(shape, Spacing::Close, &s));
            let open = span(&offsets(shape, Spacing::Open, &s));
            assert!(open > close * 2.0, "{shape:?}: {close} vs {open}");
        }
    }

    #[test]
    fn a_unit_without_teams_or_with_casualties_still_forms() {
        // Platoon HQ: commander and five others, no fire teams.
        let hq: Vec<Member> = (0..6)
            .map(|i| Member {
                leader: i == 0,
                team: None,
            })
            .collect();
        let a = offsets(FormationShape::Arrowhead, Spacing::Open, &hq);
        assert!(distinct(&a));
        assert_eq!(a.iter().filter(|p| p.0 < 0.0).count(), 3);
        assert_eq!(a.iter().filter(|p| p.0 > 0.0).count(), 2);
        // A section down to four men, leader dead.
        let few = &section()[1..5];
        for shape in FormationShape::ALL {
            assert!(distinct(&offsets(shape, Spacing::Open, few)));
        }
    }

    #[test]
    fn names_round_trip() {
        for shape in FormationShape::ALL {
            assert_eq!(FormationShape::from_name(shape.name()), Some(shape));
        }
        assert_eq!(Spacing::from_name("close"), Some(Spacing::Close));
    }
}
