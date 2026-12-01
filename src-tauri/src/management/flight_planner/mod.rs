//! Offline X-Plane flight planning against the selected installation's navigation cycle.
mod navdata;
mod procedures;
mod routing;
#[cfg(test)]
mod tests;
mod track;
mod vertical;

use procedures::{Airport, Procedure};
use serde::Serialize;
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;
pub use track::{TrackPoint, Waypoint};
use vertical::VerticalProfile;

pub(crate) fn valid_icao(id: &str) -> bool {
    id.len() == 4 && id.bytes().all(|b| b.is_ascii_uppercase())
}

fn airport_header(
    fms: &mut String,
    airport: &Airport,
    procedure: Option<&Procedure>,
    departure: bool,
) {
    let (airport_key, runway_key, procedure_key) = if departure {
        ("ADEP", "DEPRWY", "SID")
    } else {
        ("ADES", "DESRWY", "STAR")
    };
    writeln!(fms, "{airport_key} {}", airport.id).unwrap();
    if let Some(p) = procedure {
        writeln!(fms, "{runway_key} {}\n{procedure_key} {}", p.runway, p.name).unwrap();
        if !p.transition.is_empty() {
            writeln!(fms, "{procedure_key}TRANS {}", p.transition).unwrap();
        }
    }
}

#[derive(Debug, Serialize)]
pub struct GeneratedPlan {
    pub content: String,
    pub track: Vec<TrackPoint>,
    pub profile: VerticalProfile,
}

pub fn generate(
    root: &str,
    departure: &str,
    arrival: &str,
    cruise_altitude: u32,
) -> Result<[GeneratedPlan; 5], String> {
    let from = departure.trim().to_ascii_uppercase();
    let to = arrival.trim().to_ascii_uppercase();
    if !valid_icao(&from) || !valid_icao(&to) || from == to {
        return Err("invalidRequest".into());
    }
    if !(100..=60_000).contains(&cruise_altitude) {
        return Err("invalidAltitude".into());
    }
    let root = Path::new(root).canonicalize().map_err(|e| e.to_string())?;
    let net = navdata::network(&root)?;
    let departure = Airport::load(&root, &net, &from, true)?;
    let arrival = Airport::load(&root, &net, &to, false)?;
    let higher_airport = departure.elevation.max(arrival.elevation);
    if f64::from(cruise_altitude) < higher_airport {
        return Err(format!("belowAirport:{:.0}", higher_airport.ceil()));
    }
    let (sid, star) = procedures::select(&net, &departure, &arrival);
    let routes = routing::routes(
        &net,
        (departure.pos, sid.and_then(|p| p.anchor)),
        (arrival.pos, star.and_then(|p| p.anchor)),
        cruise_altitude,
    );
    let mut header = format!("I\n1100 Version\nCYCLE {}\n", net.cycle);
    airport_header(&mut header, &departure, sid, true);
    airport_header(&mut header, &arrival, star, false);
    Ok(routes.map(|route| {
        let mut native = vec![Waypoint::new(
            1,
            &from,
            "ADEP",
            Some(departure.elevation),
            departure.pos,
        )];
        for step in route {
            let fix = &net.fixes[step.node];
            let via = step.airway.map_or("DRCT", |i| net.airways[i].as_str());
            native.push(Waypoint::new(fix.kind, &fix.id, via, None, fix.pos));
        }
        native.push(Waypoint::new(
            1,
            &to,
            "ADES",
            Some(arrival.elevation),
            arrival.pos,
        ));
        let mut track = track::expand(native, &net, sid, star);
        let profile = vertical::plan(&mut track, cruise_altitude);
        let mut fms = header.clone();
        let rows = track
            .iter()
            .filter_map(|p| p.fms_via.as_ref().map(|via| (&p.fix, via)));
        writeln!(fms, "NUMENR {}", rows.clone().count()).unwrap();
        for (fix, via) in rows {
            writeln!(
                fms,
                "{} {} {} {:.0} {:.6} {:.6}",
                fix.kind,
                fix.id,
                via,
                fix.altitude.unwrap(),
                fix.lat,
                fix.lon
            )
            .unwrap();
        }
        GeneratedPlan {
            content: fms,
            track,
            profile,
        }
    }))
}

/// Reopen a native FMS with its exact procedure/runway/transition from the same AIRAC.
pub fn expand_saved(
    root: &str,
    fields: &HashMap<String, String>,
    points: Vec<Waypoint>,
) -> Result<Vec<TrackPoint>, String> {
    if points.len() < 2
        || points.len() > 10000
        || points
            .iter()
            .any(|p| navdata::Position::new(p.lat, p.lon).is_none())
    {
        return Err("invalidRequest".into());
    }
    if fields.get("ADEP") != Some(&points[0].id)
        || fields.get("ADES") != Some(&points[points.len() - 1].id)
    {
        return Ok(vec![]);
    }
    let root = Path::new(root).canonicalize().map_err(|e| e.to_string())?;
    let net = navdata::network(&root)?;
    let field = |key: &str| fields.get(key).map(String::as_str).unwrap_or("");
    if field("CYCLE") != net.cycle {
        return Ok(vec![]);
    }
    let find = |airport: &str, procedure: &str, runway: &str, transition: &str, departure| {
        let id = field(airport);
        if !valid_icao(id) || field(procedure).is_empty() {
            return None;
        }
        Airport::load(&root, &net, id, departure)
            .ok()?
            .procedures
            .into_iter()
            .find(|p| {
                p.name == field(procedure)
                    && p.runway == field(runway)
                    && p.transition == field(transition)
            })
    };
    let sid = find("ADEP", "SID", "DEPRWY", "SIDTRANS", true);
    let star = find("ADES", "STAR", "DESRWY", "STARTRANS", false);
    if sid.is_none() && star.is_none() {
        return Ok(vec![]);
    }
    Ok(track::expand(points, &net, sid.as_ref(), star.as_ref()))
}
