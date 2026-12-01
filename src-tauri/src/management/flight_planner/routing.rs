use super::navdata::{Network, Position};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

// A DCT nautical mile costs more than a published airway mile as airway preference rises.
const DIRECT_WEIGHTS: [f64; 5] = [1.0, 1.08, 1.28, 1.85, 6.0];

fn direct_cost(nm: f64, weight: f64) -> f64 {
    nm * weight + (weight - 1.0) * 4.0
}

#[derive(Clone, Copy)]
struct Visit {
    estimate: f64,
    node: usize,
}
impl PartialEq for Visit {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Visit {}
impl Ord for Visit {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .estimate
            .total_cmp(&self.estimate)
            .then_with(|| other.node.cmp(&self.node))
    }
}
impl PartialOrd for Visit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Step {
    pub node: usize,
    pub airway: Option<usize>, // incoming airway, None for DCT
}

fn nearest(net: &Network, pos: Position) -> Vec<usize> {
    const COUNT: usize = 8;
    let mut ranked: Vec<_> = net
        .airway_nodes
        .iter()
        .map(|&i| (pos.chord_squared(net.fixes[i].pos), i))
        .collect();
    if ranked.len() > COUNT {
        ranked.select_nth_unstable_by(COUNT, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        ranked.truncate(COUNT);
    }
    ranked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    ranked
        .into_iter()
        .map(|(_, node)| node)
        .filter(|&node| net.fixes[node].pos.distance(pos) <= 100.0)
        .collect()
}

pub(super) fn routes(
    net: &Network,
    departure: (Position, Option<usize>),
    arrival: (Position, Option<usize>),
    cruise_altitude: u32,
) -> [Vec<Step>; 5] {
    let (origin, sid) = departure;
    let (destination, star) = arrival;
    let n = net.fixes.len();
    let start = sid.unwrap_or(n);
    let end = star.unwrap_or(n + 1);
    let position = |i: usize| match net.fixes.get(i) {
        Some(fix) => fix.pos,
        None if i == start => origin,
        None => destination,
    };
    let (a, b) = (position(start), position(end));
    let total = a.distance(b);
    let course = a.bearing(b);

    // Sparse DCT links let a route leave and rejoin airways across disconnected networks
    // (e.g. an ocean). Empty samples bridge directly to the next area with coverage.
    let mut links: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut previous = vec![start];
    let intervals = (total / 140.0).ceil().max(1.0) as usize;
    let mut connect = |next: Vec<usize>| {
        if next.is_empty() {
            return;
        }
        for &from in &previous {
            let targets = links.entry(from).or_default();
            for &to in &next {
                if from != to && !targets.contains(&to) {
                    targets.push(to);
                }
            }
        }
        previous = next;
    };
    for step in 0..=intervals {
        let sample = if step == intervals {
            b
        } else {
            a.along(course, total * step as f64 / intervals as f64)
        };
        connect(nearest(net, sample));
    }
    connect(vec![end]);
    links.entry(start).or_default().push(end);

    // Establish an airway-oriented backbone first. The same alternatives are available
    // at every slider setting, so moving toward distance cannot lengthen the route.
    let mut costs = vec![f64::INFINITY; n + 2];
    let mut parent = vec![None; n + 2];
    let mut visited = vec![false; n + 2];
    let mut queue = BinaryHeap::new();
    // Keep remote airway networks from sending a transoceanic flight to another
    // continent just to avoid a direct segment across a gap in the published routes.
    let detour_limit = total + (total * 0.18).clamp(90.0, 300.0);
    costs[start] = 0.0;
    queue.push(Visit {
        estimate: total,
        node: start,
    });
    while let Some(Visit { node, .. }) = queue.pop() {
        if node == end {
            break;
        }
        if visited[node] {
            continue;
        }
        visited[node] = true;
        let so_far = costs[node];
        let mut relax = |to, extra, airway| {
            let cost = so_far + extra;
            if cost < costs[to] {
                let location = position(to);
                let remaining = location.distance(b);
                if a.distance(location) + remaining > detour_limit {
                    return;
                }
                costs[to] = cost;
                parent[to] = Some((node, airway));
                queue.push(Visit {
                    estimate: cost + remaining,
                    node: to,
                });
            }
        };
        if let Some(edges) = net.edges.get(node) {
            for e in edges.iter().filter(|e| e.allows(cruise_altitude)) {
                relax(e.to, e.nm, Some(e.airway));
            }
        }
        if let Some(targets) = links.get(&node) {
            for &to in targets {
                relax(
                    to,
                    direct_cost(position(node).distance(position(to)), DIRECT_WEIGHTS[4]),
                    None,
                );
            }
        }
    }
    let mut backbone = Vec::new();
    let mut node = end;
    while let Some((prev, airway)) = parent[node] {
        backbone.push(Step { node, airway });
        node = prev;
    }
    backbone.push(Step {
        node: start,
        airway: None,
    });
    backbone.reverse();

    DIRECT_WEIGHTS.map(|weight| shortcuts(net, &backbone, position, weight, cruise_altitude))
}

// Shortest path on the ordered fixes with a potential direct shortcut across any detour.
fn shortcuts(
    net: &Network,
    backbone: &[Step],
    position: impl Fn(usize) -> Position,
    weight: f64,
    cruise_altitude: u32,
) -> Vec<Step> {
    let mut best = vec![0.0; backbone.len()];
    let mut via = vec![(0, None); backbone.len()];
    for j in 1..backbone.len() {
        let target = position(backbone[j].node);
        let same_leg = position(backbone[j - 1].node).distance(target);
        let airway = backbone[j].airway;
        best[j] = best[j - 1]
            + if airway.is_some() {
                same_leg
            } else {
                direct_cost(same_leg, weight)
            };
        via[j] = (j - 1, airway);
        for i in 0..j - 1 {
            let cost = best[i] + direct_cost(position(backbone[i].node).distance(target), weight);
            if cost + 1e-7 < best[j] {
                best[j] = cost;
                via[j] = (i, None);
            }
        }
    }
    let mut path = Vec::new();
    let mut i = backbone.len() - 1;
    loop {
        if backbone[i].node < net.fixes.len() {
            path.push(Step {
                node: backbone[i].node,
                airway: via[i].1,
            });
        }
        if i == 0 {
            break;
        }
        i = via[i].0;
    }
    path.reverse();
    // Prefer a continuous ATS designator on segments shared by several airways.
    for i in 1..path.len() {
        if let (Some(previous_airway), Some(_)) = (path[i - 1].airway, path[i].airway) {
            if net.edges[path[i - 1].node].iter().any(|e| {
                e.to == path[i].node && e.airway == previous_airway && e.allows(cruise_altitude)
            }) {
                path[i].airway = Some(previous_airway);
            }
        }
    }
    path
}
