use super::long_airways::{self, Passage};
use super::navdata::{Network, Position};
use super::procedures::{Airport, Terminal, Terminals};
use super::Waypoint;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

// Each setting uses the same directed, altitude-valid airways. Increasing this
// penalty trades distance for a smaller amount of off-airway flying.
const DIRECT_WEIGHTS: [f64; 4] = [0.04, 0.20, 0.42, 1.6];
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

#[derive(Clone)]
pub(super) struct Route {
    pub waypoints: Vec<Waypoint>,
    pub sid: Option<usize>,
    pub star: Option<usize>,
    distance: f64,
    direct_penalty: f64,
    // Longest consecutive DCT distance without a fix on an altitude-usable airway.
    longest_gap_nm: f64,
}

impl Route {
    fn join_published_arrival(&mut self, net: &Network, airport: &Airport, limit: f64) {
        let Some(current) = self.star.map(|i| &airport.procedures[i]) else {
            return;
        };
        let mut first = self.waypoints.len();
        let mut replacement = None;
        for (index, procedure) in airport.procedures.iter().enumerate() {
            if procedure.name != current.name || procedure.runway != current.runway {
                continue;
            }
            let Some(prefix) = procedure.fixes.strip_suffix(&current.fixes[..]) else {
                continue;
            };
            let Some(&(node, _)) = prefix.first() else {
                continue;
            };
            let fix = &net.fixes[node];
            let Some(start) = self.waypoints[..first].iter().position(|p| {
                p.id == fix.id && p.kind == fix.kind && p.lat == fix.pos.lat && p.lon == fix.pos.lon
            }) else {
                continue;
            };
            if self.waypoints[start + 1..].iter().any(|p| p.via == "DRCT") {
                continue;
            }
            // The airplane already reaches this outer transition on a published airway.
            // Hand over there when the extra procedure legs follow essentially the same distance.
            let airway_nm: f64 = self.waypoints[start..]
                .windows(2)
                .map(|leg| leg[0].pos().distance(leg[1].pos()))
                .sum();
            let star_nm: f64 = procedure.fixes[..=prefix.len()]
                .windows(2)
                .map(|leg| net.fixes[leg[0].0].pos.distance(net.fixes[leg[1].0].pos))
                .sum();
            let delta = star_nm - airway_nm;
            if delta <= (0.03 * airway_nm).min(3.0) && self.distance + delta <= limit {
                first = start;
                replacement = Some((index, delta));
            }
        }
        if let Some((index, delta)) = replacement {
            self.star = Some(index);
            self.distance += delta;
            self.waypoints.truncate(first + 1);
        }
    }

    fn continuous_progress(&self, from: Position, to: Position) -> f64 {
        let progress = |p: &Waypoint| {
            let pos = p.pos();
            (from.distance(pos) - to.distance(pos)) * 0.5
        };
        let mut last = "";
        let mut span: f64 = 0.0;
        let mut best: f64 = 0.0;
        for leg in self.waypoints.windows(2) {
            let via = leg[1].via.as_str();
            if via != last || via == "DRCT" {
                span = 0.0;
            }
            if via != "DRCT" {
                span = (span + progress(&leg[1])
                    - progress(&leg[0])
                    - long_airways::REPORT_SPACING_NM * 0.5)
                    .max(0.0);
                best = best.max(span);
            }
            last = via;
        }
        best
    }
}

struct Cruise<'a> {
    net: &'a Network,
    altitude: u32,
    airway_nodes: Vec<(usize, Position)>,
    reporting_fixes: Vec<(usize, Position)>,
    eligible: Vec<bool>,
}

impl<'a> Cruise<'a> {
    fn new(net: &'a Network, altitude: u32) -> Self {
        let mut eligible = vec![false; net.fixes.len()];
        for (i, edges) in net.edges.iter().enumerate() {
            for e in edges.iter().filter(|e| e.allows(altitude)) {
                eligible[i] = true;
                eligible[e.to] = true;
            }
        }
        let airway_nodes = net
            .airway_nodes
            .iter()
            .copied()
            .filter(|&i| eligible[i])
            .map(|i| (i, net.fixes[i].pos))
            .collect();
        let reporting_fixes = net
            .fixes
            .iter()
            .enumerate()
            .filter(|(_, f)| f.is_enroute())
            .map(|(i, f)| (i, f.pos))
            .collect();
        Self {
            net,
            altitude,
            airway_nodes,
            reporting_fixes,
            eligible,
        }
    }
}

struct Corridor<'a> {
    net: &'a Network,
    // Two virtual airports are followed by coordinate reporting points in gaps.
    extra: Vec<Position>,
    links: HashMap<usize, Vec<(usize, f64)>>,
    starts: Vec<(usize, Terminal)>,
    ends: HashMap<usize, Terminal>,
    blocked: HashSet<usize>,
    eligible: &'a [bool],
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
        cruise: &'a Cruise<'a>,
        a: Position,
        starts: &[Terminal],
        b: Position,
        ends: &[Terminal],
    ) -> Self {
        let net = cruise.net;
        let n = net.fixes.len();
        let mut graph = Self {
            net,
            extra: vec![a, b],
            links: HashMap::new(),
            starts: starts.iter().map(|&t| (t.node.unwrap_or(n), t)).collect(),
            ends: ends.iter().map(|&t| (t.node.unwrap_or(n + 1), t)).collect(),
            blocked: HashSet::new(),
            eligible: &cruise.eligible,
        };
        let distance = a.distance(b);
        let course = a.bearing(b);
        let count = (distance / STATION_NM).ceil().max(1.0) as usize;
        let first: Vec<_> = graph.starts.iter().map(|&(i, _)| i).collect();
        let mut last: Vec<_> = graph.ends.keys().copied().collect();
        last.sort_unstable();
        let mut layers = vec![first.clone()];
        for k in 0..=count {
            let sample = if k == count {
                b
            } else {
                a.along(course, distance * k as f64 / count as f64)
            };
            let mut layer = nearest(&cruise.airway_nodes, sample, 120.0, 8);
            if k == 0 {
                layer.extend(&first);
            } else if k == count {
                layer.extend(&last);
            } else {
                // Allow entry into neighboring airway networks on both sides of the great circle.
                let lateral = (distance * 0.08).min(155.0);
                let track = sample.bearing(b);
                for side in [-1.0, 1.0] {
                    let offset = sample.along(track + side * std::f64::consts::FRAC_PI_2, lateral);
                    layer.extend(nearest(&cruise.airway_nodes, offset, 105.0, 6));
                }
                // Where coverage runs out, keep a navigable sequence across the gap.
                // Prefer an actual enroute fix; coordinate points stay native FMS type 28.
                if !layer
                    .iter()
                    .any(|&i| sample.distance(net.fixes[i].pos) <= 28.0)
                {
                    if let Some(i) = nearest(&cruise.reporting_fixes, sample, 28.0, 1).first() {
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
        layers.push(last.clone());
        for j in 1..layers.len() {
            for before in &layers[j.saturating_sub(2)..j] {
                for &from in before {
                    for &to in &layers[j] {
                        graph.connect(from, to);
                    }
                }
            }
        }
        for &from in &first {
            for &to in &last {
                graph.connect(from, to);
            }
        }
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

    fn search(&self, altitude: u32, weight: f64, remaining: &[f64], limit: f64) -> Option<Route> {
        let mut cost = vec![f64::INFINITY; remaining.len()];
        let mut flown = vec![0.0; remaining.len()];
        let mut parent = vec![None; remaining.len()];
        let mut queue = BinaryHeap::new();
        for &(node, terminal) in &self.starts {
            if self.blocked.contains(&node) {
                continue;
            }
            cost[node] = terminal.nm;
            flown[node] = terminal.nm;
            queue.push(Visit {
                node,
                estimate: terminal.nm + remaining[node],
            });
        }
        let mut best = None;
        let mut best_score = f64::INFINITY;
        while let Some(Visit { node, estimate }) = queue.pop() {
            if estimate >= best_score {
                break;
            }
            let score = cost[node];
            if estimate > score + remaining[node] {
                continue;
            }
            let distance = flown[node];
            if let Some(end) = self.ends.get(&node) {
                if distance + end.nm <= limit && score + end.nm < best_score {
                    best = Some((node, *end));
                    best_score = score + end.nm;
                }
            }
            // A vector departure must establish a direct join after its last known position.
            let vector_exit =
                parent[node].is_none() && self.starts.iter().any(|&(i, t)| i == node && t.vectors);
            let mut relax = |to: usize, nm: f64, airway: Option<usize>| {
                let next_distance = distance + nm;
                if next_distance + remaining[to] > limit || self.blocked.contains(&to) {
                    return;
                }
                let next = score
                    + nm
                    + if airway.is_some() {
                        0.0
                    } else {
                        weight * self.off_airway(node, to, nm)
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
            for edge in self
                .net
                .edges
                .get(node)
                .into_iter()
                .flatten()
                .filter(|e| !vector_exit && e.allows(altitude))
            {
                relax(edge.to, edge.nm, Some(edge.airway));
            }
            if let Some(links) = self.links.get(&node) {
                for &(to, nm) in links {
                    relax(to, nm, None);
                }
            }
        }
        let (mut node, end) = best?;
        let distance = flown[node] + end.nm;
        let mut direct_penalty = 0.0;
        let mut run = 0.0;
        let mut longest_gap_nm: f64 = 0.0;
        let mut steps = Vec::new();
        while let Some((from, airway)) = parent[node] {
            if airway.is_none() {
                let nm = self.position(from).distance(self.position(node));
                direct_penalty += self.off_airway(from, node, nm);
                run += nm;
                longest_gap_nm = longest_gap_nm.max(run);
                if self.eligible.get(from) == Some(&true) {
                    run = 0.0;
                }
            } else {
                run = 0.0;
            }
            steps.push(Step { node, airway });
            node = from;
        }
        let start = self.starts.iter().find(|&&(i, _)| i == node)?.1;
        steps.push(Step { node, airway: None });
        steps.reverse();
        Some(Route {
            waypoints: self.waypoints(&steps, altitude),
            sid: start.procedure,
            star: end.procedure,
            distance,
            direct_penalty,
            longest_gap_nm,
        })
    }

    fn off_airway(&self, from: usize, to: usize, nm: f64) -> f64 {
        // In data gaps the graph creates coordinate points. Splitting a long off-network
        // crossing into short legs must not make it as attractive as named connections.
        let coordinate = from.max(to) >= self.net.fixes.len() + 2;
        nm * if coordinate { 1.6 } else { 1.0 } + 4.0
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

fn solutions(graph: &Corridor<'_>, altitude: u32, limit: f64) -> Vec<Route> {
    let b = graph.extra[1];
    let slack = graph
        .ends
        .iter()
        .map(|(&i, t)| graph.position(i).distance(b) - t.nm)
        .fold(0.0, f64::max);
    let remaining: Vec<_> = (0..graph.net.fixes.len() + graph.extra.len())
        .map(|i| (graph.position(i).distance(b) - slack).max(0.0))
        .collect();
    DIRECT_WEIGHTS
        .iter()
        .filter_map(|&w| graph.search(altitude, w, &remaining, limit))
        .collect()
}

fn via_passage(
    cruise: &Cruise<'_>,
    from: Position,
    to: Position,
    terminals: &Terminals,
    passage: &Passage,
    limit: f64,
) -> Vec<Route> {
    let net = cruise.net;
    let entry = passage.nodes[0];
    let exit = *passage.nodes.last().unwrap();
    let first = net.fixes[entry].pos;
    let last = net.fixes[exit].pos;
    let mut inbound = Corridor::new(
        cruise,
        from,
        &terminals.departures,
        first,
        &[Terminal::at(Some(entry))],
    );
    inbound.blocked.extend(&passage.nodes[1..]);
    // Reserve enough distance for the rest of the trip on each side of the crossing.
    let approaches = solutions(
        &inbound,
        cruise.altitude,
        limit - passage.nm - last.distance(to),
    );
    if approaches.is_empty() {
        return vec![];
    }
    let mut outbound = Corridor::new(
        cruise,
        last,
        &[Terminal::at(Some(exit))],
        to,
        &terminals.arrivals,
    );
    outbound
        .blocked
        .extend(&passage.nodes[..passage.nodes.len() - 1]);
    let continuations = solutions(
        &outbound,
        cruise.altitude,
        limit - passage.nm - from.distance(first),
    );
    let trunk: Vec<_> = passage.nodes[1..]
        .iter()
        .map(|&node| {
            let f = &net.fixes[node];
            Waypoint::new(f.kind, &f.id, &net.airways[passage.airway], None, f.pos)
        })
        .collect();
    let mut routes = Vec::new();
    for approach in &approaches {
        for onward in &continuations {
            let distance = approach.distance + passage.nm + onward.distance;
            if distance > limit {
                continue;
            }
            let mut waypoints = approach.waypoints.clone();
            waypoints.extend_from_slice(&trunk);
            // The exit is already the last published fix of the crossing.
            waypoints.extend_from_slice(&onward.waypoints[1..]);
            routes.push(Route {
                waypoints,
                distance,
                sid: approach.sid,
                star: onward.star,
                direct_penalty: approach.direct_penalty + onward.direct_penalty,
                longest_gap_nm: approach.longest_gap_nm.max(onward.longest_gap_nm),
            });
        }
    }
    routes
}

pub(super) fn routes(
    net: &Network,
    departure: &Airport,
    arrival: &Airport,
    terminals: &Terminals,
    altitude: u32,
) -> [Route; 5] {
    let cruise = Cruise::new(net, altitude);
    let (a, b) = (departure.pos, arrival.pos);
    let mut graph = Corridor::new(&cruise, a, &terminals.departures, b, &terminals.arrivals);
    let (sid, star) = terminals.shortest;
    let start = sid.node.unwrap_or(net.fixes.len());
    let end = star.node.unwrap_or(net.fixes.len() + 1);
    let distance = a.distance(b);
    let direct = |node| Step { node, airway: None };
    let mut steps = vec![direct(start), direct(end)];
    steps.dedup_by_key(|s| s.node);
    let join = graph.position(start).distance(graph.position(end));
    let shortest = Route {
        waypoints: graph.waypoints(&steps, altitude),
        sid: sid.procedure,
        star: star.procedure,
        distance: sid.nm + join + star.nm,
        direct_penalty: join + 4.0,
        longest_gap_nm: join,
    };
    // Bound the actual flown distance, including previous detours, not just how far a single fix lies off track.
    let mut limit = distance + (distance * 0.12).clamp(90.0, 420.0);
    let mut paths = solutions(&graph, cruise.altitude, limit);
    if paths.is_empty() {
        // Even a sparse or disconnected dataset must retain manageable off-airway legs.
        let (a, b) = (graph.position(start), graph.position(end));
        let segments = (join / MAX_DIRECT_NM).ceil() as usize;
        let mut steps = vec![direct(start)];
        for i in 1..segments {
            let pos = a.along(a.bearing(b), join * i as f64 / segments as f64);
            steps.push(direct(net.fixes.len() + graph.extra.len()));
            graph.extra.push(pos);
        }
        if start != end {
            steps.push(direct(end));
        }
        paths.push(Route {
            waypoints: graph.waypoints(&steps, altitude),
            direct_penalty: steps
                .windows(2)
                .map(|leg| {
                    let (a, b) = (leg[0].node, leg[1].node);
                    graph.off_airway(a, b, graph.position(a).distance(graph.position(b)))
                })
                .sum(),
            ..shortest.clone()
        });
    }
    let gap = paths
        .iter()
        .map(|p| p.longest_gap_nm)
        .fold(f64::INFINITY, f64::min);
    if distance >= 2200.0 && gap >= 720.0 {
        limit = distance + (distance * 0.28).min(1800.0);
        let before = paths.len();
        for passage in long_airways::discover(net, a, b, altitude, limit) {
            paths.extend(via_passage(&cruise, a, b, terminals, &passage, limit));
        }
        if paths.len() > before {
            if paths[before..].iter().any(|r| r.longest_gap_nm < gap * 0.5) {
                // In the four network-assisted modes keep crossings that actually bridge
                // the original gap when one is available within the total detour budget.
                paths.retain(|r| r.longest_gap_nm <= (gap * 0.5).max(720.0));
            }
            // The direct corridor has a major coverage gap. Compare how far each
            // complete candidate carries the flight on a sustained published airway.
            for path in &mut paths {
                path.direct_penalty += 2.0 * (gap - path.continuous_progress(a, b)).max(0.0);
            }
        }
    }
    for path in &mut paths {
        path.join_published_arrival(net, arrival, limit);
    }
    std::array::from_fn(|i| {
        if i == 0 {
            return shortest.clone();
        }
        let w = DIRECT_WEIGHTS[i - 1];
        let score = |p: &Route| p.distance + w * p.direct_penalty;
        let best = paths
            .iter()
            .min_by(|a, b| score(a).total_cmp(&score(b)))
            .unwrap();
        best.clone()
    })
}
