use super::navdata::{Network, Position};
use super::procedures::Procedure;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Waypoint {
    pub kind: u8,
    pub id: String,
    pub via: String,
    pub altitude: Option<f64>,
    pub lat: f64,
    pub lon: f64,
}

impl Waypoint {
    pub(super) fn new(kind: u8, id: &str, via: &str, altitude: Option<f64>, pos: Position) -> Self {
        Self {
            kind,
            id: id.into(),
            via: via.into(),
            altitude,
            lat: pos.lat,
            lon: pos.lon,
        }
    }

    pub(super) fn pos(&self) -> Position {
        Position::new(self.lat, self.lon).expect("validated route coordinates")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Sid,
    Enroute,
    Star,
}

#[derive(Debug, Serialize)]
pub struct TrackPoint {
    #[serde(flatten)]
    pub fix: Waypoint,
    /// Section flown *to* this point, including the inbound leg at shared fixes.
    pub section: Section,
    pub estimated: bool,
    #[serde(skip)]
    pub(super) fms_via: Option<String>,
}

impl TrackPoint {
    pub(super) fn native(fix: Waypoint) -> Self {
        Self {
            fms_via: Some(fix.via.clone()),
            fix,
            section: Section::Enroute,
            estimated: false,
        }
    }
}

fn coincides(a: &Waypoint, b: &Waypoint) -> bool {
    a.id == b.id && a.pos().distance(b.pos()) < 0.1
}

/// Merge only the shared procedure boundaries. Procedure-internal fixes belong to the
/// preview, while X-Plane loads them from the named procedures in the FMS header.
pub(super) fn expand(
    native: Vec<Waypoint>,
    net: &Network,
    sid: Option<&Procedure>,
    star: Option<&Procedure>,
) -> Vec<TrackPoint> {
    let mut rows = native.into_iter();
    let mut track = vec![TrackPoint::native(rows.next().unwrap())];
    let destination = rows.next_back().unwrap();
    let leg = |node: usize, procedure: &Procedure, section, estimated| {
        let fix = &net.fixes[node];
        TrackPoint {
            fix: Waypoint::new(fix.kind, &fix.id, &procedure.name, None, fix.pos),
            section,
            estimated,
            fms_via: None,
        }
    };
    if let Some(sid) = sid {
        for &(node, estimated) in &sid.fixes {
            track.push(leg(node, sid, Section::Sid, estimated));
        }
    }
    let mut open_exit = sid.is_some_and(|p| p.open_end);
    for (i, row) in rows.enumerate() {
        let last = track.last_mut().unwrap();
        if i == 0 && last.section == Section::Sid && coincides(&last.fix, &row) {
            // A vector SID's last known fix is internal to the procedure in the native FMS.
            if sid.is_some_and(|p| p.anchor.is_some()) {
                last.fms_via = Some(row.via);
            }
            last.fix.altitude = row.altitude;
        } else {
            let mut point = TrackPoint::native(row);
            point.estimated = open_exit;
            open_exit = false;
            track.push(point);
        }
    }
    if let Some(star) = star {
        for (i, &(node, estimated)) in star.fixes.iter().enumerate() {
            let mut point = leg(node, star, Section::Star, estimated);
            if i == 0 {
                if coincides(&track.last().unwrap().fix, &point.fix) {
                    continue;
                }
                point.section = Section::Enroute;
                point.fix.via = "DRCT".into();
                point.estimated |= open_exit;
            }
            track.push(point);
        }
    }
    let mut end = TrackPoint::native(destination);
    if let Some(star) = star {
        end.section = Section::Star;
        end.fix.via = star.name.clone();
        // A STAR ends at a fix or vector. The connection to the airport is schematic.
        end.estimated = true;
    } else if open_exit {
        end.estimated = true;
    }
    track.push(end);
    track
}
