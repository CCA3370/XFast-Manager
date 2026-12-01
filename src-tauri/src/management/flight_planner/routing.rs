use super::navdata::{Network, Position};
use super::Waypoint;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

// Each setting uses the same directed, altitude-valid airways. Increasing this
// penalty trades distance for a smaller amount of off-airway flying.
const DIRECT_WEIGHTS: [f64; 4] = [0.09, 0.32, 0.85, 2.2];
const STATION_NM: f64 = 180.0;
const MAX_DIRECT_NM: f64 = 450.0;

#[derive(Clone, Copy, Debug)]
struct Visit {
    estimate: f64,
    node: usize,
}
impl PartialEq for Visit {
    fn eq(&self, other: &Self) -> bool {
        self.estimate.total_cmp(&other.estimate) == Ordering::Equal && self.node == other.node
    }
}
impl Eq for Visit {}
impl PartialOrd for Visit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Visit {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .estimate
            .total_cmp(&self.estimate)
            .then_with(|| other.node.cmp(&self.node))
    }
}

#[derive(Clone, Copy)]
struct Step {
    node: usize,
    airway: Option<usize>,
}

#[derive(Default)]
struct Path {
    steps: Vec<Step>,
    distance: f64,
    direct_penalty: f64,
}

struct Corridor<'a> {
    net: &'a Network,
    // Two virtual airports are followed by coordinate reporting points in gaps.
    extra: Vec<Position>,
    links: HashMap<usize, Vec<(usize, f64)>>,
    start: usize,
    end: usize,
}

fn nearest(nodes: &[(usize, Position)], at: Position, radius: f64, count: usize) -> Vec<usize> {
    let threshold = at.chord_squared(at.along(0.0, radius));
    let mut ranked: Vec<_> = nodes
        .iter()
        .filter_map(|&(i, p)| {
            let d = at.chord_squared(p);
            (d <= threshold).then_some((d, i))
        })
        .collect();
    let order = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
    if ranked.len() > count {
        ranked.select_nth_unstable_by(count, order);
        ranked.truncate(count);
    }
    ranked.sort_unstable_by(order);
    ranked.into_iter().map(|(_, i)| i).collect()
}

impl<'a> Corridor<'a> {
    fn position(&self, i: usize) -> Position {
        self.net
            .fixes
            .get(i)
            .map_or_else(|| self.extra[i - self.net.fixes.len()], |f| f.pos)
    }

    fn new(
        net: &'a Network,
        departure: (Position, Option<usize>),
        arrival: (Position, Option<usize>),
        altitude: u32,
    ) -> Self {
        let n = net.fixes.len();
        let mut graph = Self {
            net,
            extra: vec![departure.0, arrival.0],
            links: HashMap::new(),
            start: departure.1.unwrap_or(n),
            end: arrival.1.unwrap_or(n + 1),
        };
        let a = graph.position(graph.start);
        let b = graph.position(graph.end);
        let distance = a.distance(b);
        let course = a.bearing(b);
        let count = (distance / STATION_NM).ceil().max(1.0) as usize;
        let mut eligible = vec![false; n];
        for (i, edges) in net.edges.iter().enumerate() {
            for e in edges.iter().filter(|e| e.allows(altitude)) {
                eligible[i] = true;
                eligible[e.to] = true;
            }
        }
        let airway_nodes: Vec<_> = net
            .airway_nodes
            .iter()
            .copied()
            .filter(|&i| eligible[i])
            .map(|i| (i, net.fixes[i].pos))
            .collect();
        let reporting_fixes: Vec<_> = net
            .fixes
            .iter()
            .enumerate()
            .filter(|(_, f)| f.is_enroute())
            .map(|(i, f)| (i, f.pos))
            .collect();
        let mut layers = vec![vec![graph.start]];
        for k in 0..=count {
            let sample = if k == count {
                b
            } else {
                a.along(course, distance * k as f64 / count as f64)
            };
            let mut layer = nearest(&airway_nodes, sample, 120.0, 8);
            if k == 0 {
                layer.push(graph.start);
            } else if k == count {
                layer.push(graph.end);
            } else {
                // Allow entry into neighboring airway networks on both sides of the great circle.
                let lateral = (distance * 0.08).min(155.0);
                let track = sample.bearing(b);
                for side in [-1.0, 1.0] {
                    let offset = sample.along(track + side * std::f64::consts::FRAC_PI_2, lateral);
                    layer.extend(nearest(&airway_nodes, offset, 105.0, 6));
                }
                // Where coverage runs out, keep a navigable sequence across the gap.
                // Prefer an actual enroute fix; coordinate points stay native FMS type 28.
                if !layer
                    .iter()
                    .any(|&i| sample.distance(net.fixes[i].pos) <= 28.0)
                {
                    if let Some(i) = nearest(&reporting_fixes, sample, 28.0, 1).first() {
                        layer.push(*i);
                    } else {
                        layer.push(n + graph.extra.len());
                        graph.extra.push(sample);
                    }
                }
            }
            layer.sort_unstable();
            layer.dedup();
            layers.push(layer);
        }
        layers.push(vec![graph.end]);
        for j in 1..layers.len() {
            for before in &layers[j.saturating_sub(2)..j] {
                for &from in before {
                    for &to in &layers[j] {
                        graph.connect(from, to);
                    }
                }
            }
        }
        graph.connect(graph.start, graph.end);
        graph
    }

    fn connect(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let distance = self.position(from).distance(self.position(to));
        if distance <= MAX_DIRECT_NM {
            let links = self.links.entry(from).or_default();
            if !links.iter().any(|&(i, _)| i == to) {
                links.push((to, distance));
            }
        }
    }

    fn search(&self, altitude: u32, weight: f64, remaining: &[f64], limit: f64) -> Option<Path> {
        let mut cost = vec![f64::INFINITY; remaining.len()];
        let mut flown = vec![0.0; remaining.len()];
        let mut parent = vec![None; remaining.len()];
        let mut queue = BinaryHeap::new();
        cost[self.start] = 0.0;
        queue.push(Visit {
            node: self.start,
            estimate: remaining[self.start],
        });
        while let Some(Visit { node, estimate }) = queue.pop() {
            if node == self.end {
                break;
            }
            let score = cost[node];
            if estimate > score + remaining[node] {
                continue;
            }
            let distance = flown[node];
            let mut relax = |to: usize, nm: f64, airway: Option<usize>| {
                let next_distance = distance + nm;
                if next_distance + remaining[to] > limit {
                    return;
                }
                let next = score
                    + nm
                    + if airway.is_some() {
                        0.0
                    } else {
                        weight * (nm + 4.0)
                    };
                if next < cost[to] {
                    cost[to] = next;
                    flown[to] = next_distance;
                    parent[to] = Some((node, airway));
                    queue.push(Visit {
                        node: to,
                        estimate: next + remaining[to],
                    });
                }
            };
            if let Some(edges) = self.net.edges.get(node) {
                for edge in edges.iter().filter(|e| e.allows(altitude)) {
                    relax(edge.to, edge.nm, Some(edge.airway));
                }
            }
            if let Some(links) = self.links.get(&node) {
                for &(to, nm) in links {
                    relax(to, nm, None);
                }
            }
        }
        if !cost[self.end].is_finite() {
            return None;
        }
        let mut path = Path {
            distance: flown[self.end],
            ..Path::default()
        };
        let mut node = self.end;
        while let Some((from, airway)) = parent[node] {
            if airway.is_none() {
                path.direct_penalty += self.position(from).distance(self.position(node)) + 4.0;
            }
            path.steps.push(Step { node, airway });
            node = from;
        }
        path.steps.push(Step {
            node: self.start,
            airway: None,
        });
        path.steps.reverse();
        Some(path)
    }

    fn waypoints(&self, steps: &[Step], altitude: u32) -> Vec<Waypoint> {
        let mut result = Vec::new();
        let mut previous: Option<usize> = None;
        let mut last_airway = None;
        for &Step { node, mut airway } in steps {
            if let (Some(from), Some(last), Some(_)) = (previous, last_airway, airway) {
                if self.net.edges.get(from).is_some_and(|edges| {
                    edges
                        .iter()
                        .any(|e| e.to == node && e.airway == last && e.allows(altitude))
                }) {
                    airway = Some(last);
                }
            }
            let via = airway.map_or("DRCT", |i| self.net.airways[i].as_str());
            let pos = self.position(node);
            if let Some(fix) = self.net.fixes.get(node) {
                result.push(Waypoint::new(fix.kind, &fix.id, via, None, pos));
            } else if node >= self.net.fixes.len() + 2 {
                let lat = (pos.lat.abs() * 60.0).round() as u32;
                let lon = (pos.lon.abs() * 60.0).round() as u32;
                let id = format!(
                    "{}{:02}{:02}{}{:03}{:02}",
                    if pos.lat < 0.0 { 'S' } else { 'N' },
                    lat / 60,
                    lat % 60,
                    if pos.lon < 0.0 { 'W' } else { 'E' },
                    lon / 60,
                    lon % 60
                );
                result.push(Waypoint::new(28, &id, via, None, pos));
            }
            previous = Some(node);
            last_airway = airway;
        }
        result
    }
}

pub(super) fn routes(
    net: &Network,
    departure: (Position, Option<usize>),
    arrival: (Position, Option<usize>),
    altitude: u32,
) -> [Vec<Waypoint>; 5] {
    let mut graph = Corridor::new(net, departure, arrival, altitude);
    let a = graph.position(graph.start);
    let b = graph.position(graph.end);
    let distance = a.distance(b);
    let direct = |node| Step { node, airway: None };
    let mut shortest = vec![direct(graph.start), direct(graph.end)];
    shortest.dedup_by_key(|s| s.node);
    let remaining: Vec<_> = (0..net.fixes.len() + graph.extra.len())
        .map(|i| graph.position(i).distance(b))
        .collect();
    // Bound the actual flown distance, including previous detours, not just how far a single fix lies off track.
    let limit = distance + (distance * 0.12).clamp(90.0, 420.0);
    let paths: Vec<_> = DIRECT_WEIGHTS
        .iter()
        .filter_map(|&w| graph.search(altitude, w, &remaining, limit))
        .collect();
    if paths.is_empty() {
        // Even a sparse or disconnected dataset must retain manageable off-airway legs.
        let segments = (distance / MAX_DIRECT_NM).ceil() as usize;
        let mut steps = vec![direct(graph.start)];
        for i in 1..segments {
            let pos = a.along(a.bearing(b), distance * i as f64 / segments as f64);
            steps.push(direct(net.fixes.len() + graph.extra.len()));
            graph.extra.push(pos);
        }
        steps.push(direct(graph.end));
        let waypoint_route = graph.waypoints(&steps, altitude);
        return std::array::from_fn(|i| {
            if i == 0 {
                graph.waypoints(&shortest, altitude)
            } else {
                waypoint_route.clone()
            }
        });
    }
    std::array::from_fn(|i| {
        if i == 0 {
            return graph.waypoints(&shortest, altitude);
        }
        let w = DIRECT_WEIGHTS[i - 1];
        let score = |p: &Path| p.distance + w * p.direct_penalty;
        let best = paths
            .iter()
            .min_by(|a, b| score(a).total_cmp(&score(b)))
            .unwrap();
        graph.waypoints(&best.steps, altitude)
    })
}
