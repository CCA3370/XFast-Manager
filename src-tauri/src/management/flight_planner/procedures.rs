use super::navdata::{Network, Position};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::Path;

pub(super) struct Procedure {
    pub name: String,
    pub runway: String,
    pub transition: String,
    pub anchor: Option<usize>,
    pub fixes: Vec<(usize, bool)>, // in flight order, with estimated inbound legs flagged
    pub open_end: bool,
    cost: f64,
}

pub(super) struct Airport {
    pub id: String,
    pub pos: Position,
    pub elevation: f64,
    pub procedures: Vec<Procedure>,
}

struct Leg {
    sequence: u16,
    fix: Option<usize>,
    fix_terminated: bool,
    vectors: bool,
    estimated: bool,
}

type Branches<'a> = BTreeMap<&'a str, Vec<Leg>>;

fn coordinate(field: &str) -> Option<f64> {
    let (hemisphere, deg_len) = match field.as_bytes().first()? {
        b'N' => (1.0, 2),
        b'S' => (-1.0, 2),
        b'E' => (1.0, 3),
        b'W' => (-1.0, 3),
        _ => return None,
    };
    let degrees = field.get(1..1 + deg_len)?.parse::<u16>().ok()? as f64;
    let minutes = field.get(1 + deg_len..3 + deg_len)?.parse::<u8>().ok()? as f64;
    let seconds = field.get(3 + deg_len..7 + deg_len)?.parse::<u16>().ok()? as f64 / 100.0;
    (minutes < 60.0 && seconds < 60.0)
        .then_some(hemisphere * (degrees + minutes / 60.0 + seconds / 3600.0))
}

fn applicable(branch: &str, runway: &str) -> bool {
    branch == runway
        || matches!(branch, "ALL" | "RWALL")
        || branch.strip_suffix('B').is_some_and(|prefix| {
            runway
                .strip_prefix(prefix)
                .is_some_and(|side| matches!(side, "L" | "R" | "C"))
        })
}

fn runway_branch(name: &str) -> bool {
    name.starts_with("RW") || name == "ALL"
}

impl Airport {
    pub fn load(root: &Path, net: &Network, id: &str, departure: bool) -> Result<Self, String> {
        let path = net.base.join("CIFP").join(format!("{id}.dat"));
        let cifp = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut runways = BTreeMap::new();
        let mut procedures: BTreeMap<&str, Branches> = BTreeMap::new();
        let tag = if departure { "SID:" } else { "STAR:" };
        for line in cifp.lines() {
            if let Some(data) = line.strip_prefix("RWY:") {
                let mut groups = data.split(';');
                let mut fields = groups.next().unwrap_or_default().split(',').map(str::trim);
                let name = fields.next().unwrap_or_default();
                let elev = fields
                    .nth(2)
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(0);
                let mut coords = groups
                    .next()
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|s| coordinate(s.trim()));
                let pos = coords
                    .next()
                    .zip(coords.next())
                    .and_then(|(lat, lon)| Position::new(lat, lon));
                if let Some(number) = name
                    .strip_prefix("RW")
                    .and_then(|s| s.get(..2))
                    .and_then(|s| s.parse::<u8>().ok())
                {
                    if (1..=36).contains(&number) {
                        runways.insert(name, (pos, elev));
                    }
                }
            } else if let Some(data) = line.strip_prefix(tag) {
                let mut fields = data.trim_end_matches(';').split(',').map(str::trim);
                let Some(sequence) = fields.next().and_then(|s| s.parse().ok()) else {
                    continue;
                };
                let (Some(route_type), Some(name), Some(branch)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                if name.is_empty() || route_type == "0" {
                    continue;
                } // Engine-out SID
                let (Some(ident), Some(region), Some(section), Some(subsection)) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                let kind = match (section, subsection) {
                    ("D", "B") | ("P" | "H", "N") => 2,
                    ("D", _) => 3,
                    _ => 11,
                };
                let terminal = if matches!(section, "P" | "H") {
                    id
                } else {
                    "ENRT"
                };
                let fix = net.lookup(ident, region, terminal, kind);
                let path_terminator = fields.nth(3);
                let fix_terminated = matches!(
                    path_terminator,
                    Some("IF" | "TF" | "CF" | "DF" | "RF" | "AF" | "HF")
                );
                procedures
                    .entry(name)
                    .or_default()
                    .entry(branch)
                    .or_default()
                    .push(Leg {
                        sequence,
                        fix,
                        fix_terminated,
                        vectors: matches!(path_terminator, Some("VM" | "FM")),
                        estimated: !matches!(path_terminator, Some("IF" | "TF" | "DF" | "CF")),
                    });
            }
        }
        let threshold = runways
            .values()
            .find_map(|(pos, elev)| pos.map(|p| (p, *elev as f64)));
        let (pos, elevation) = if let Some(point) = net.airports.get(id).copied().or(threshold) {
            point
        } else {
            scenery_airport(root, id)?.ok_or_else(|| format!("airportNotFound:{id}"))?
        };
        let mut airport = Self {
            id: id.into(),
            pos,
            elevation,
            procedures: vec![],
        };
        for (name, mut branches) in procedures {
            for legs in branches.values_mut() {
                legs.sort_by_key(|leg| leg.sequence);
            }
            let common = branches.get("").map(Vec::as_slice).unwrap_or_default();
            let transitions: Vec<_> = branches
                .iter()
                .filter(|(b, _)| !b.is_empty() && !runway_branch(b))
                .collect();
            let has_runway_branches = branches.keys().any(|b| runway_branch(b));
            for (&runway, &(threshold, _)) in &runways {
                let runway_legs = branches.get(runway).or_else(|| {
                    branches
                        .iter()
                        .find(|(b, _)| applicable(b, runway))
                        .map(|(_, legs)| legs)
                });
                if has_runway_branches && runway_legs.is_none() {
                    continue;
                }
                let runway_legs = runway_legs.map(Vec::as_slice).unwrap_or_default();
                let mut add = |transition: &str, enroute: &[Leg]| {
                    let parts = if departure {
                        [runway_legs, common, enroute]
                    } else {
                        [enroute, common, runway_legs]
                    };
                    let mut legs = parts.into_iter().flatten();
                    let boundary = if departure {
                        legs.next_back()
                    } else {
                        legs.next()
                    };
                    let anchor = match boundary {
                        Some(leg) if leg.fix_terminated && leg.fix.is_some() => leg.fix,
                        Some(leg) if departure && leg.vectors => None,
                        _ => return,
                    };
                    let mut length = 0.0;
                    let mut previous = threshold.unwrap_or(pos);
                    let mut measure = |node: usize| {
                        let current = net.fixes[node].pos;
                        length += previous.distance(current);
                        previous = current;
                    };
                    let mut fixes = Vec::new();
                    let mut gap = false;
                    for leg in parts.into_iter().flatten() {
                        if let Some(node) = leg.fix {
                            if fixes.last().map(|&(i, _)| i) != Some(node) {
                                fixes.push((node, gap || leg.estimated));
                            }
                            gap = !leg.fix_terminated;
                        } else {
                            gap = true;
                        }
                    }
                    let points = fixes.iter().map(|&(node, _)| node);
                    if departure {
                        points.for_each(&mut measure);
                    } else {
                        points.rev().for_each(&mut measure);
                    }
                    airport.procedures.push(Procedure {
                        name: name.into(),
                        runway: runway.into(),
                        transition: transition.into(),
                        anchor,
                        fixes,
                        open_end: gap,
                        cost: length,
                    });
                };
                if transitions.is_empty() {
                    add("", &[]);
                } else {
                    for (branch, legs) in &transitions {
                        add(branch, legs);
                    }
                }
            }
        }
        Ok(airport)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Terminal {
    pub node: Option<usize>,
    pub procedure: Option<usize>,
    pub nm: f64,
    pub vectors: bool,
}

impl Terminal {
    pub fn at(node: Option<usize>) -> Self {
        Self {
            node,
            procedure: None,
            nm: 0.0,
            vectors: false,
        }
    }
}

pub(super) struct Terminals {
    pub shortest: (Terminal, Terminal),
    pub departures: Vec<Terminal>,
    pub arrivals: Vec<Terminal>,
}

pub(super) fn terminals(net: &Network, from: &Airport, to: &Airport) -> Terminals {
    let options = |airport: &Airport, course: f64, departing: bool| {
        let mut best = BTreeMap::new();
        let named = airport.procedures.iter().any(|p| p.anchor.is_some());
        for (index, p) in airport.procedures.iter().enumerate() {
            if named && p.anchor.is_none() {
                continue;
            }
            let heading = p.runway[2..4].parse::<f64>().unwrap() * 10.0;
            let rank = p.cost + 2.0 * (1.0 - (heading.to_radians() - course).cos());
            let node = p.anchor.or_else(|| p.fixes.last().map(|&(i, _)| i));
            // Match the distance displayed in the expanded airport-to-airport track.
            let nearest = if departing {
                p.fixes.first()
            } else {
                p.fixes.last()
            };
            let nm = nearest.map_or(0.0, |&(i, _)| airport.pos.distance(net.fixes[i].pos))
                + p.fixes
                    .windows(2)
                    .map(|leg| net.fixes[leg[0].0].pos.distance(net.fixes[leg[1].0].pos))
                    .sum::<f64>();
            let terminal = Terminal {
                node,
                procedure: Some(index),
                nm,
                vectors: p.anchor.is_none(),
            };
            let entry = best.entry(node).or_insert((rank, terminal));
            if rank < entry.0 {
                *entry = (rank, terminal);
            }
        }
        best.into_values()
            .map(|(_, t)| t)
            .chain([Terminal::at(None)])
            .collect::<Vec<_>>()
    };
    let mut departures = options(from, from.pos.bearing(to.pos), true);
    let mut arrivals = options(to, to.pos.bearing(from.pos) + std::f64::consts::PI, false);
    // Nearby airports may publish transitions intended solely for long-haul traffic.
    // Prefer both procedures when they fit the trip, then either one, then a direct join.
    let direct = from.pos.distance(to.pos);
    let length_limit = direct + (direct * 0.5).clamp(15.0, 120.0);
    let mut selected_count = 0;
    let mut score = f64::INFINITY;
    let mut shortest = (Terminal::at(None), Terminal::at(None));
    let pos = |t: Terminal, airport: &Airport| t.node.map_or(airport.pos, |i| net.fixes[i].pos);
    for &dep in &departures {
        for &arr in &arrivals {
            let join = pos(dep, from).distance(pos(arr, to));
            if dep.nm + arr.nm + join > length_limit {
                continue;
            }
            let count = usize::from(dep.procedure.is_some()) + usize::from(arr.procedure.is_some());
            let cost = dep.nm + arr.nm + join;
            if count > selected_count || (count == selected_count && cost < score) {
                selected_count = count;
                score = cost;
                shortest = (dep, arr);
            }
        }
    }
    departures.retain(|t| {
        t.procedure.is_some() == shortest.0.procedure.is_some()
            && t.nm + pos(*t, from).distance(to.pos) <= length_limit
    });
    arrivals.retain(|t| {
        t.procedure.is_some() == shortest.1.procedure.is_some()
            && t.nm + pos(*t, to).distance(from.pos) <= length_limit
    });
    Terminals {
        shortest,
        departures,
        arrivals,
    }
}

/// Older navdata has no airport reference-point table. Resolve airports without CIFP from apt.dat.
fn scenery_airport(root: &Path, id: &str) -> Result<Option<(Position, f64)>, String> {
    let paths = [
        "Global Scenery/Global Airports/Earth nav data/apt.dat",
        "Custom Scenery/Global Airports/Earth nav data/apt.dat",
        "Resources/default scenery/default apt dat/Earth nav data/apt.dat",
    ];
    let Some(path) = paths.iter().map(|p| root.join(p)).find(|p| p.is_file()) else {
        return Ok(None);
    };
    let mut reader = BufReader::new(File::open(&path).map_err(|e| e.to_string())?);
    let mut buf = Vec::new();
    let (mut matched, mut elevation) = (false, 0.0);
    let (mut lat, mut lon, mut fallback) = (None, None, None);
    loop {
        buf.clear();
        let eof = reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| e.to_string())?
            == 0;
        let line = String::from_utf8_lossy(buf.trim_ascii());
        let mut c = line.split_ascii_whitespace();
        match c.next() {
            Some("1" | "16" | "17" | "99") | None if eof || !line.is_empty() => {
                if matched {
                    return Ok(lat
                        .zip(lon)
                        .and_then(|(a, b)| Position::new(a, b))
                        .or(fallback)
                        .map(|p| (p, elevation)));
                }
                elevation = c.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                matched = c.nth(2) == Some(id);
                (lat, lon, fallback) = (None, None, None);
            }
            Some("1302") => match (c.next(), c.next()) {
                (Some("icao_code"), Some(code)) => matched |= code == id,
                (Some("datum_lat"), Some(s)) => lat = s.parse().ok(),
                (Some("datum_lon"), Some(s)) => lon = s.parse().ok(),
                _ => {}
            },
            Some(row @ ("100" | "101" | "102")) if fallback.is_none() => {
                let skip = match row {
                    "100" => 8,
                    "101" => 3,
                    _ => 1,
                };
                fallback = c
                    .nth(skip)
                    .zip(c.next())
                    .and_then(|(a, b)| Position::parse(a, b));
            }
            _ => {}
        }
        if eof {
            return Ok(None);
        }
    }
}
