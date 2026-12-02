use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

const EARTH_RADIUS_NM: f64 = 3440.065;

#[derive(Clone, Copy, Debug)]
pub(super) struct Position {
    pub lat: f64,
    pub lon: f64,
    xyz: [f64; 3],
}

impl Position {
    pub fn new(lat: f64, lon: f64) -> Option<Self> {
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return None;
        }
        let (sin_lat, cos_lat) = lat.to_radians().sin_cos();
        let (sin_lon, cos_lon) = lon.to_radians().sin_cos();
        Some(Self {
            lat,
            lon,
            xyz: [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat],
        })
    }

    pub fn parse(lat: &str, lon: &str) -> Option<Self> {
        Self::new(lat.parse().ok()?, lon.parse().ok()?)
    }

    pub fn chord_squared(self, other: Self) -> f64 {
        (self.xyz[0] - other.xyz[0]).powi(2)
            + (self.xyz[1] - other.xyz[1]).powi(2)
            + (self.xyz[2] - other.xyz[2]).powi(2)
    }

    pub fn distance(self, other: Self) -> f64 {
        2.0 * EARTH_RADIUS_NM * (self.chord_squared(other).sqrt() / 2.0).min(1.0).asin()
    }

    pub fn bearing(self, other: Self) -> f64 {
        let delta = (other.lon - self.lon).to_radians();
        let (a, b) = (self.lat.to_radians(), other.lat.to_radians());
        (delta.sin() * b.cos()).atan2(a.cos() * b.sin() - a.sin() * b.cos() * delta.cos())
    }

    pub fn along(self, bearing: f64, nm: f64) -> Self {
        let angle = nm / EARTH_RADIUS_NM;
        let lat = self.lat.to_radians();
        let target = (lat.sin() * angle.cos() + lat.cos() * angle.sin() * bearing.cos())
            .clamp(-1.0, 1.0)
            .asin();
        let delta =
            (bearing.sin() * angle.sin() * lat.cos()).atan2(angle.cos() - lat.sin() * target.sin());
        Self::new(
            target.to_degrees(),
            (self.lon + delta.to_degrees() + 180.0).rem_euclid(360.0) - 180.0,
        )
        .unwrap()
    }
}

pub(super) struct Fix {
    pub id: String,
    pub kind: u8,
    pub pos: Position,
    region: String,
    terminal: String,
}

impl Fix {
    pub fn is_enroute(&self) -> bool {
        self.terminal == "ENRT"
    }
}

#[derive(Clone, Copy)]
pub(super) struct Edge {
    pub to: usize,
    pub airway: usize,
    pub nm: f64,
    floor: u32,
    ceiling: u32,
}

impl Edge {
    pub fn allows(self, altitude: u32) -> bool {
        self.floor <= altitude && altitude <= self.ceiling
    }
}

pub(super) struct Network {
    pub base: PathBuf,
    pub cycle: String,
    pub fixes: Vec<Fix>,
    by_id: HashMap<String, Vec<usize>>,
    pub edges: Vec<Vec<Edge>>,
    pub airway_nodes: Vec<usize>,
    pub airways: Vec<String>,
    pub airports: HashMap<String, (Position, f64)>,
}

impl Network {
    pub fn lookup(&self, id: &str, region: &str, terminal: &str, kind: u8) -> Option<usize> {
        self.by_id.get(id)?.iter().copied().find(|&index| {
            let fix = &self.fixes[index];
            fix.region == region && fix.terminal == terminal && fix.kind == kind
        })
    }

    fn read_fixes(&mut self, body: &str, navaids: bool) {
        for line in body.lines() {
            let mut cols = line.split_ascii_whitespace();
            let (kind, dme) = if navaids {
                match cols.next() {
                    Some("2") => (2, false),
                    Some("3") => (3, false),
                    // Standalone DME stations are type 3 in airways and flight plans.
                    Some("13") => (3, true),
                    _ => continue,
                }
            } else {
                (11, false)
            };
            let (Some(lat), Some(lon)) = (cols.next(), cols.next()) else {
                continue;
            };
            if navaids {
                cols.nth(3);
            }
            let (Some(id), Some(terminal), Some(region)) = (cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            let Some(pos) = Position::parse(lat, lon) else {
                continue;
            };
            if let Some(index) = self.lookup(id, region, terminal, kind) {
                if !dme {
                    self.fixes[index].pos = pos;
                }
            } else {
                let index = self.fixes.len();
                self.fixes.push(Fix {
                    id: id.into(),
                    kind,
                    pos,
                    region: region.into(),
                    terminal: terminal.into(),
                });
                self.by_id.entry(id.into()).or_default().push(index);
            }
        }
    }

    fn read_airways(&mut self, body: &str) {
        self.edges.resize_with(self.fixes.len(), Vec::new);
        let mut ids = HashMap::new();
        let mut active = vec![false; self.fixes.len()];
        for line in body.lines() {
            let mut cols = line.split_ascii_whitespace();
            let mut endpoint = || {
                let (id, region, kind) = (cols.next()?, cols.next()?, cols.next()?.parse().ok()?);
                self.lookup(id, region, "ENRT", kind)
            };
            let (Some(a), Some(b)) = (endpoint(), endpoint()) else {
                continue;
            };
            let (
                Some(direction @ ("N" | "F" | "B")),
                Some(_class),
                Some(floor),
                Some(ceiling),
                Some(names),
            ) = (
                cols.next(),
                cols.next(),
                cols.next(),
                cols.next(),
                cols.next(),
            )
            else {
                continue;
            };
            let (Ok(floor), Ok(ceiling)) = (floor.parse::<u16>(), ceiling.parse::<u16>()) else {
                continue;
            };
            let (floor, ceiling) = (u32::from(floor) * 100, u32::from(ceiling) * 100);
            let nm = self.fixes[a].pos.distance(self.fixes[b].pos);
            if a == b {
                continue;
            }
            for name in names.split('-').filter(|s| !s.is_empty()) {
                let airway = *ids.entry(name).or_insert_with(|| {
                    self.airways.push(name.to_owned());
                    self.airways.len() - 1
                });
                let mut add = |from: usize, to| {
                    if !self.edges[from].iter().any(|e| {
                        e.to == to && e.airway == airway && e.floor == floor && e.ceiling == ceiling
                    }) {
                        self.edges[from].push(Edge {
                            to,
                            airway,
                            nm,
                            floor,
                            ceiling,
                        });
                    }
                };
                if direction != "B" {
                    add(a, b);
                }
                if direction != "F" {
                    add(b, a);
                }
                active[a] = true;
                active[b] = true;
            }
        }
        self.airway_nodes = (0..active.len()).filter(|&i| active[i]).collect();
    }
}

#[derive(PartialEq)]
struct Sources {
    base: PathBuf,
    files: Vec<(PathBuf, Option<(u64, SystemTime)>)>,
}

impl Sources {
    fn locate(root: &Path) -> Result<Self, String> {
        let custom = root.join("Custom Data");
        if custom.join("earth_424.dat").is_file() {
            return Err("arincOverride".into());
        }
        let required = ["earth_fix.dat", "earth_nav.dat", "earth_awy.dat"];
        let base = if required.iter().any(|file| custom.join(file).is_file()) {
            custom.clone()
        } else {
            root.join("Resources/default data")
        };
        let paths = required.map(|f| base.join(f)).into_iter().chain([
            base.join("earth_aptmeta.dat"),
            custom.join("user_fix.dat"),
            custom.join("user_nav.dat"),
        ]);
        let mut files = Vec::new();
        for path in paths {
            let stamp = match fs::metadata(&path) {
                Ok(m) if m.is_file() => Some((m.len(), m.modified().map_err(|e| e.to_string())?)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Ok(_) => return Err(format!("{} is not a file", path.display())),
                Err(e) => return Err(format!("{}: {e}", path.display())),
            };
            files.push((path, stamp));
        }
        if files[..3].iter().any(|(_, stamp)| stamp.is_none()) {
            return Err("noNavdata".into());
        }
        Ok(Self { base, files })
    }

    fn load(&self) -> Result<Network, String> {
        let mut net = Network {
            base: self.base.clone(),
            cycle: String::new(),
            fixes: vec![],
            by_id: HashMap::new(),
            edges: vec![],
            airway_nodes: vec![],
            airways: vec![],
            airports: HashMap::new(),
        };
        // Apply user overrides before calculating airway distances from the resolved coordinates.
        for index in [0, 1, 4, 5, 2, 3] {
            let (path, stamp) = &self.files[index];
            if stamp.is_none() {
                continue;
            }
            let body = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let body = String::from_utf8_lossy(&body);
            if index < 4 {
                let cycle = body
                    .lines()
                    .nth(1)
                    .and_then(|line| line.split_once("data cycle "))
                    .and_then(|(_, tail)| tail.get(..4))
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or("invalidCycle")?;
                if net.cycle.is_empty() {
                    net.cycle = cycle.into();
                }
                if net.cycle != cycle {
                    return Err("invalidCycle".into());
                }
            }
            match index {
                0 | 4 => net.read_fixes(&body, false),
                1 | 5 => net.read_fixes(&body, true),
                2 => net.read_airways(&body),
                _ => {
                    for line in body.lines() {
                        let mut cols = line.split_ascii_whitespace();
                        let (Some(id), Some(lat), Some(lon)) =
                            (cols.next(), cols.nth(1), cols.next())
                        else {
                            continue;
                        };
                        if let Some(pos) = Position::parse(lat, lon) {
                            net.airports.insert(
                                id.into(),
                                (
                                    pos,
                                    cols.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(0)
                                        as f64,
                                ),
                            );
                        }
                    }
                }
            }
        }
        if net.airway_nodes.is_empty() {
            return Err("noNavdata".into());
        }
        Ok(net)
    }
}

// Keep one installation in memory. Replacing any layer invalidates the routing graph.
static CACHE: Mutex<Option<(Sources, Arc<Network>)>> = Mutex::new(None);

pub(super) fn network(root: &Path) -> Result<Arc<Network>, String> {
    let sources = Sources::locate(root)?;
    let mut cache = CACHE.lock().map_err(|e| e.to_string())?;
    if let Some((key, net)) = &*cache {
        if *key == sources {
            return Ok(Arc::clone(net));
        }
    }
    let net = Arc::new(sources.load()?);
    *cache = Some((sources, Arc::clone(&net)));
    Ok(net)
}
