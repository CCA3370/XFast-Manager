//! Offline X-Plane flight planning against the selected installation's navigation cycle.
mod navdata;
mod procedures;
mod routing;
#[cfg(test)]
mod tests;

use navdata::Position;
use procedures::{Airport, Procedure};
use std::fmt::Write;
use std::path::Path;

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

fn waypoint(fms: &mut String, kind: u8, id: &str, via: &str, altitude: f64, pos: Position) {
    writeln!(
        fms,
        "{kind} {id} {via} {altitude:.0} {:.6} {:.6}",
        pos.lat, pos.lon
    )
    .unwrap();
}

pub fn generate(
    root: &str,
    departure: &str,
    arrival: &str,
    preference: u8,
) -> Result<String, String> {
    let from = departure.trim().to_ascii_uppercase();
    let to = arrival.trim().to_ascii_uppercase();
    if !valid_icao(&from) || !valid_icao(&to) || from == to || preference > 4 {
        return Err("invalidRequest".into());
    }
    let root = Path::new(root).canonicalize().map_err(|e| e.to_string())?;
    let net = navdata::network(&root)?;
    let departure = Airport::load(&root, &net, &from, true)?;
    let arrival = Airport::load(&root, &net, &to, false)?;
    let (sid, star) = procedures::select(&net, &departure, &arrival);
    let route = routing::route(
        &net,
        (departure.pos, sid.and_then(|p| p.anchor)),
        (arrival.pos, star.and_then(|p| p.anchor)),
        preference.into(),
    );
    let mut fms = format!("I\n1100 Version\nCYCLE {}\n", net.cycle);
    airport_header(&mut fms, &departure, sid, true);
    airport_header(&mut fms, &arrival, star, false);
    writeln!(fms, "NUMENR {}", route.len() + 2).unwrap();
    waypoint(
        &mut fms,
        1,
        &from,
        "ADEP",
        departure.elevation,
        departure.pos,
    );
    for step in route {
        let fix = &net.fixes[step.node];
        let via = step.airway.map_or("DRCT", |i| net.airways[i].as_str());
        waypoint(&mut fms, fix.kind, &fix.id, via, 0.0, fix.pos);
    }
    waypoint(&mut fms, 1, &to, "ADES", arrival.elevation, arrival.pos);
    Ok(fms)
}
