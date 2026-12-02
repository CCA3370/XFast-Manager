use super::track::{Section, TrackPoint, Waypoint};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerticalProfile {
    pub cruise_altitude: u32,
    pub peak_altitude: f64,
    pub climb_end_nm: f64,
    pub descent_start_nm: f64,
    pub total_nm: f64,
}

impl VerticalProfile {
    fn new(total: f64, from: f64, to: f64, cruise: u32) -> Self {
        // A geometric 300 ft/NM slope on each side. If the airport elevation difference
        // alone needs a steeper slope, join the two elevations without an artificial jump.
        let gradient = 300.0_f64.max((to - from).abs() / total.max(f64::EPSILON));
        let peak = ((from + to + gradient * total) / 2.0)
            .max(from.max(to))
            .min(f64::from(cruise));
        let top = ((peak - from) / gradient).clamp(0.0, total);
        Self {
            cruise_altitude: cruise,
            peak_altitude: peak,
            climb_end_nm: top,
            descent_start_nm: (total - (peak - to) / gradient).clamp(top, total),
            total_nm: total,
        }
    }

    fn altitude(&self, station: f64, from: f64, to: f64) -> f64 {
        if station < self.climb_end_nm {
            from + (self.peak_altitude - from) * station / self.climb_end_nm
        } else if station > self.descent_start_nm {
            to + (self.peak_altitude - to) * (self.total_nm - station)
                / (self.total_nm - self.descent_start_nm)
        } else {
            self.peak_altitude
        }
    }
}

/// Keep published airways and procedures intact. A direct leg may span the entire
/// cruise, so give X-Plane a native lat/lon waypoint at each interior profile change.
pub(super) fn plan(track: &mut Vec<TrackPoint>, cruise: u32) -> VerticalProfile {
    let from = track[0].fix.altitude.unwrap();
    let to = track.last().unwrap().fix.altitude.unwrap();
    let mut stations = vec![0.0];
    for pair in track.windows(2) {
        stations.push(stations.last().unwrap() + pair[0].fix.pos().distance(pair[1].fix.pos()));
    }
    let total = *stations.last().unwrap();
    let profile = VerticalProfile::new(total, from, to, cruise);
    for (p, &station) in track.iter_mut().zip(&stations) {
        p.fix.altitude = Some(profile.altitude(station, from, to).round());
    }
    track[0].fix.altitude = Some(from);
    track.last_mut().unwrap().fix.altitude = Some(to);
    let mut knees = vec![
        (profile.climb_end_nm, "TOC"),
        (profile.descent_start_nm, "TOD"),
    ];
    if profile.descent_start_nm - profile.climb_end_nm < 0.1 {
        knees = vec![(profile.climb_end_nm, "TOCTD")];
    }
    // Insert backwards so both indices and the original leg geometry remain valid.
    for (station, name) in knees.into_iter().rev() {
        let index = stations.partition_point(|&nm| nm < station);
        if index == 0
            || index == stations.len()
            || station - stations[index - 1] < 0.1
            || stations[index] - station < 0.1
        {
            continue;
        }
        let next = &track[index];
        if next.section != Section::Enroute
            || next.estimated
            || !matches!(next.fix.via.as_str(), "DRCT" | "ADES")
        {
            continue;
        }
        let previous = track[index - 1].fix.pos();
        let pos = previous.along(
            previous.bearing(next.fix.pos()),
            station - stations[index - 1],
        );
        track.insert(
            index,
            TrackPoint::native(Waypoint::new(
                28,
                name,
                "DRCT",
                Some(profile.peak_altitude.round()),
                pos,
            )),
        );
    }
    profile
}
