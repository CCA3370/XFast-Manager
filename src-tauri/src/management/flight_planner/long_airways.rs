//! Find long, continuous published routes outside the initial great-circle corridor.
use super::navdata::{Network, Position};
use std::collections::HashMap;

pub(super) const REPORT_SPACING_NM: f64 = 85.0;

pub(super) struct Passage {
    pub airway: usize,
    pub nodes: Vec<usize>,
    pub nm: f64,
}

#[derive(Clone, Copy)]
struct Run {
    start: usize,
    previous: usize,
    nm: f64,
    credit: f64,
    legs: usize,
}

pub(super) fn discover(
    net: &Network,
    from: Position,
    to: Position,
    altitude: u32,
    limit: f64,
) -> Vec<Passage> {
    let direct = from.distance(to);
    let mut distances = vec![(0.0, 0.0); net.fixes.len()];
    let mut inside = Vec::new();
    for &i in &net.airway_nodes {
        let pos = net.fixes[i].pos;
        let (a, b) = (from.distance(pos), to.distance(pos));
        distances[i] = (a, b);
        if a + b <= limit {
            inside.push(i);
        }
    }
    // Forward progress orders a directed acyclic graph, even across the date line or a pole.
    let progress = |i: usize| (distances[i].0 - distances[i].1) * 0.5;
    inside.sort_unstable_by(|&a, &b| progress(a).total_cmp(&progress(b)).then(a.cmp(&b)));
    let mut runs: HashMap<(usize, usize), Run> = HashMap::new();
    let mut best: HashMap<usize, (f64, usize)> = HashMap::new();
    for node in inside {
        for edge in net.edges[node].iter().filter(|edge| edge.allows(altitude)) {
            let next = edge.to;
            let (a, b) = distances[next];
            let advance = progress(next) - progress(node);
            if advance <= 0.0 || a + b > limit {
                continue;
            }
            let prior = runs.get(&(node, edge.airway));
            // Widely spaced reporting fixes distinguish a remote trunk from a succession
            // of short domestic legs. A short published leg within the trunk is retained.
            let credit = prior.map_or(0.0, |r| r.credit) + advance - REPORT_SPACING_NM;
            let key = (next, edge.airway);
            if credit <= 0.0 || runs.get(&key).is_some_and(|r| r.credit >= credit) {
                continue;
            }
            let run = Run {
                start: prior.map_or(node, |r| r.start),
                previous: node,
                nm: prior.map_or(0.0, |r| r.nm) + edge.nm,
                legs: prior.map_or(1, |r| r.legs + 1),
                credit,
            };
            runs.insert(key, run);
        }
    }
    for (&(end, airway), run) in &runs {
        let approach = distances[run.start].0;
        let onward = distances[end].1;
        let length = approach + run.nm + onward;
        if run.legs < 3
            || run.nm < (direct * 0.22).max(900.0)
            || run.credit < run.nm * 0.25
            || length > limit
            || approach.max(onward) > direct * 0.70
            || net.fixes[run.start].pos.distance(net.fixes[end].pos) < run.nm * 0.91
        {
            continue;
        }
        let rank = run.credit - 0.5 * (length - direct).max(0.0);
        let entry = best.entry(airway).or_insert((rank, end));
        if rank > entry.0 || (rank == entry.0 && end < entry.1) {
            *entry = (rank, end);
        }
    }
    let mut ranked: Vec<_> = best.into_iter().collect();
    ranked.sort_unstable_by(|(a, x), (b, y)| y.0.total_cmp(&x.0).then(a.cmp(b)));
    let mut result: Vec<Passage> = Vec::new();
    for (airway, (_, end)) in ranked {
        let last = runs[&(end, airway)];
        let mut nodes = vec![end];
        while *nodes.last().unwrap() != last.start {
            nodes.push(runs[&(*nodes.last().unwrap(), airway)].previous);
        }
        nodes.reverse();
        if result.iter().any(|p| p.nodes == nodes) {
            continue;
        }
        result.push(Passage {
            airway,
            nodes,
            nm: last.nm,
        });
        if result.len() == 4 {
            break;
        }
    }
    result
}
