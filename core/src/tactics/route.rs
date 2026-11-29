//! Covered routes: the cheapest way across the ground, where walking in the
//! enemy's sight costs extra (less with cover or canopy) and climbing costs
//! extra.
//!
//! `CostField` is a Dijkstra search from one start: the cost to reach every
//! cell, and the way back from each. One search answers "how hard is it to
//! get to each of these candidate points?" for all of them at once.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::components::{MAX_ROUTE, Route};

use super::ground::{Ground, flat};
use super::weights;

/// Cheapest costs from one start to every cell searched.
pub struct CostField {
    start: usize,
    cost: Vec<f32>,
    prev: Vec<u32>,
}

/// A cell waiting in the search, cheapest first (ties by cell, so the
/// search is the same every run).
#[derive(PartialEq)]
struct Open {
    cost: f32,
    cell: usize,
}

impl Eq for Open {}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| other.cell.cmp(&self.cell))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Cost of stepping into `cell` over `len` metres from `from_height`.
fn step_cost(ground: &mut Ground, cell: usize, len: f32, from_height: f32) -> f32 {
    let seen = ground.exposure_at(cell);
    let cover = ground.cover_at(cell);
    let rise = (ground.centre(cell)[1] - from_height).max(0.0);
    len * (1.0 + weights::EXPOSED_PER_M * seen * (1.0 - weights::COVER_PROTECTS * cover))
        + weights::CLIMB_PER_M * rise
}

impl CostField {
    /// Search from `from` until every cell in `targets` has its cheapest
    /// cost (or the whole map has been searched).
    pub fn search(ground: &mut Ground, from: [f32; 3], targets: &[usize]) -> Self {
        let cells = ground.side() * ground.side();
        let start = ground.cell_of(from);
        let mut cost = vec![f32::INFINITY; cells];
        let mut prev = vec![u32::MAX; cells];
        let mut done = vec![false; cells];
        let mut waiting = targets.len();
        let mut is_target = vec![false; cells];
        for t in targets {
            is_target[*t] = true;
        }
        cost[start] = 0.0;
        let mut open = BinaryHeap::new();
        open.push(Open {
            cost: 0.0,
            cell: start,
        });
        while let Some(Open { cost: c, cell }) = open.pop() {
            if done[cell] {
                continue;
            }
            done[cell] = true;
            if is_target[cell] {
                waiting -= 1;
                if waiting == 0 {
                    break;
                }
            }
            let height = ground.centre(cell)[1];
            let next: Vec<(usize, f32)> = ground.neighbours(cell).collect();
            for (n, len) in next {
                if done[n] {
                    continue;
                }
                let nc = c + step_cost(ground, n, len, height);
                if nc < cost[n] {
                    cost[n] = nc;
                    prev[n] = cell as u32;
                    open.push(Open { cost: nc, cell: n });
                }
            }
        }
        Self { start, cost, prev }
    }

    /// Cost to reach a cell (infinite if it wasn't reached).
    pub fn cost(&self, cell: usize) -> f32 {
        self.cost[cell]
    }

    /// The route to `cell`, ending exactly at `end`: at most `MAX_ROUTE`
    /// waypoints, keeping the turns. None if the cell wasn't reached.
    pub fn route_to(&self, ground: &Ground, cell: usize, end: [f32; 3]) -> Option<Route> {
        if !self.cost[cell].is_finite() {
            return None;
        }
        let mut cells = vec![cell];
        let mut c = cell;
        while c != self.start {
            c = self.prev[c] as usize;
            if c == u32::MAX as usize {
                return None;
            }
            cells.push(c);
        }
        cells.reverse();
        // Leave out the cell we start in; finish on the exact end point.
        let mut points: Vec<[f32; 3]> = cells.iter().skip(1).map(|c| ground.centre(*c)).collect();
        points.pop();
        points.push(end);
        Some(Route::new(&simplify(&points, MAX_ROUTE)))
    }
}

/// The cheapest covered route from `from` to `to`, with its cost.
pub fn covered_route(ground: &mut Ground, from: [f32; 3], to: [f32; 3]) -> Option<(Route, f32)> {
    let target = ground.cell_of(to);
    let field = CostField::search(ground, from, &[target]);
    let route = field.route_to(ground, target, to)?;
    Some((route, field.cost(target)))
}

/// Cut a cell-by-cell path down to at most `max` waypoints: drop points on a
/// straight run, then (if still too many) keep the sharpest turns. The last
/// point always stays.
pub fn simplify(points: &[[f32; 3]], max: usize) -> Vec<[f32; 3]> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    // How sharply the path turns at each inner point (0 = straight on).
    let turn = |i: usize| {
        let (a, b, c) = (points[i - 1], points[i], points[i + 1]);
        let (u, v) = ([b[0] - a[0], b[2] - a[2]], [c[0] - b[0], c[2] - b[2]]);
        let (lu, lv) = (
            (u[0] * u[0] + u[1] * u[1]).sqrt(),
            (v[0] * v[0] + v[1] * v[1]).sqrt(),
        );
        if lu < 0.01 || lv < 0.01 {
            return 0.0;
        }
        1.0 - (u[0] * v[0] + u[1] * v[1]) / (lu * lv)
    };
    let mut keep: Vec<(f32, usize)> = (1..points.len() - 1)
        .map(|i| (turn(i), i))
        .filter(|(t, _)| *t > 0.01)
        .collect();
    if keep.len() > max - 1 {
        keep.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        keep.truncate(max - 1);
    }
    let mut idx: Vec<usize> = keep.into_iter().map(|(_, i)| i).collect();
    idx.sort_unstable();
    idx.push(points.len() - 1);
    // Drop waypoints closer than a cell to the one before (no stutter steps).
    let mut out: Vec<[f32; 3]> = Vec::new();
    for i in idx {
        let p = points[i];
        if out
            .last()
            .is_none_or(|q| flat(*q, p) >= weights::CELL_M * 0.5)
            || i == points.len() - 1
        {
            out.push(p);
        }
    }
    out
}
