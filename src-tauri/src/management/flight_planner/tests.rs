use super::track::Section;
use crate::flight_plans;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn generate(root: &str, from: &str, to: &str, preference: usize) -> Result<String, String> {
    super::generate(root, from, to, 35_000)
        .map(|plans| plans.into_iter().nth(preference).unwrap().content)
}

fn data(base: &Path, file: &str, rows: &str) {
    fs::write(
        base.join(file),
        format!("I\n1100 Version - data cycle 2608, build 20260724\n\n{rows}\n99\n"),
    )
    .unwrap();
}

fn fixture() -> TempDir {
    let sim = tempfile::tempdir().unwrap();
    let base = sim.path().join("Resources/default data");
    fs::create_dir_all(base.join("CIFP")).unwrap();
    data(&base, "earth_fix.dat", "0 0.1 DEP01 KAAA K1\n0 0.5 EXIT ENRT K1\n1.5 2 BEND ENRT K1\n0 3.5 ENTRY ENRT K1\n0 3.9 ARR01 KBBB K1\n48 -120 EXIT ENRT K2");
    data(
        &base,
        "earth_nav.dat",
        "3 0 2 0 11500 50 0 VOR ENRT K1 Test VOR",
    );
    data(
        &base,
        "earth_awy.dat",
        "EXIT K1 11 BEND K1 11 F 2 180 450 Q1-Q2\nENTRY K1 11 BEND K1 11 B 2 180 450 Q1",
    );
    data(
        &base,
        "earth_aptmeta.dat",
        "KAAA K1 0 0 100\nKBBB K1 0 4 200",
    );
    fs::write(
        base.join("CIFP/KAAA.dat"),
        concat!(
            "RWY:RW09, , ,00100;N00000000,E000000000,0000;\n",
            "SID:010,4,DEPAR1,RW09,DEP01,K1,P,C, , , ,TF;\n",
            "SID:010,6,DEPAR1,EXIT,DEP01,K1,P,C, , , ,IF;\n",
            "SID:020,6,DEPAR1,EXIT,EXIT,K1,E,A, , , ,TF;\n"
        ),
    )
    .unwrap();
    fs::write(
        base.join("CIFP/KBBB.dat"),
        concat!(
            "RWY:RW09L, , ,00200;N00000000,E004000000,0000;\n",
            "STAR:010,4,ARRIV1,ENTRY,ENTRY,K1,E,A, , , ,IF;\n",
            "STAR:020,4,ARRIV1,ENTRY,ARR01,K1,P,C, , , ,TF;\n",
            "STAR:010,6,ARRIV1,RW09B,ARR01,K1,P,C, , , ,TF;\n"
        ),
    )
    .unwrap();
    sim
}

#[test]
fn slider_trades_detours_for_directs_between_published_transitions() {
    let sim = fixture();
    let root = sim.path().to_str().unwrap();
    let direct = generate(root, " kaaa ", "KBBB", 0).unwrap();
    let airway = generate(root, "KAAA", "kbbb", 4).unwrap();
    assert!(direct.contains(
        "NUMENR 6\n1 KAAA ADEP 100 0.000000 0.000000\n11 EXIT DRCT 9106 0.000000 0.500000"
    ));
    assert!(direct.contains("28 TOC DRCT 35000") && direct.contains("28 TOD DRCT 35000"));
    assert!(airway.contains("NUMENR 5\n"));
    assert!(airway.contains("11 BEND Q1 35000 1.500000 2.000000\n11 ENTRY Q1"));
    for plan in [direct, airway] {
        assert!(plan.contains("CYCLE 2608\nADEP KAAA\nDEPRWY RW09\nSID DEPAR1\nSIDTRANS EXIT\nADES KBBB\nDESRWY RW09L\nSTAR ARRIV1\nSTARTRANS ENTRY\n"));
        assert!(plan.ends_with("1 KBBB ADES 200 0.000000 4.000000\n"));
        assert!(!plan.contains("DEP01") && !plan.contains("ARR01"));
    }
    assert!(!sim.path().join("Output").exists());
    let reverse = generate(root, "KBBB", "KAAA", 4).unwrap();
    assert!(!reverse.contains(" Q1 ") && !reverse.contains(" Q2 "));
    assert!(!reverse.contains("STAR") && !reverse.contains("SID"));
}

#[test]
fn airway_routes_choose_both_procedure_transitions_on_the_connected_airway() {
    let sim = fixture();
    let base = sim.path().join("Resources/default data");
    data(
        &base,
        "earth_fix.dat",
        "0 0.5 EXIT ENRT K1\n0 3.5 ENTRY ENRT K1\n0.45 0.45 NORTH ENRT K1\n0.45 3.55 SOUTH ENRT K1",
    );
    data(
        &base,
        "earth_awy.dat",
        "NORTH K1 11 SOUTH K1 11 F 2 180 450 Q99",
    );
    fs::write(
        base.join("CIFP/KAAA.dat"),
        concat!(
            "RWY:RW09, , ,00100;N00000000,E000000000,0000;\n",
            "SID:010,6,DEP1,EXIT,EXIT,K1,E,A, , , ,TF;\n",
            "SID:010,6,DEP1,NORTH,NORTH,K1,E,A, , , ,TF;\n"
        ),
    )
    .unwrap();
    fs::write(
        base.join("CIFP/KBBB.dat"),
        concat!(
            "RWY:RW09, , ,00200;N00000000,E004000000,0000;\n",
            "STAR:010,4,ARR1,ENTRY,ENTRY,K1,E,A, , , ,IF;\n",
            "STAR:010,4,ARR1,SOUTH,SOUTH,K1,E,A, , , ,IF;\n"
        ),
    )
    .unwrap();
    let plans = super::generate(sim.path().to_str().unwrap(), "KAAA", "KBBB", 35_000).unwrap();
    assert!(
        plans[0].content.contains("SIDTRANS EXIT") && plans[0].content.contains("STARTRANS ENTRY")
    );
    let published = &plans[4];
    assert!(
        published.content.contains("SIDTRANS NORTH")
            && published.content.contains("STARTRANS SOUTH")
    );
    assert!(published.content.contains("SOUTH Q99"));
    assert!(published
        .track
        .iter()
        .any(|p| p.section == Section::Sid && p.fix.id == "NORTH"));
}

#[test]
fn a_vector_departure_estimates_the_join_and_keeps_its_internal_fix_out_of_the_export() {
    let sim = fixture();
    let base = sim.path().join("Resources/default data");
    fs::write(
        base.join("CIFP/KAAA.dat"),
        concat!(
            "RWY:RW09, , ,00100;N00000000,E000000000,0000;\n",
            "SID:010,2,VECT1,RW09,EXIT,K1,E,A, , , ,TF;\n",
            "SID:020,2,VECT1,RW09, , , , , , , ,VM;\n"
        ),
    )
    .unwrap();
    let plans = super::generate(sim.path().to_str().unwrap(), "KAAA", "KBBB", 35_000).unwrap();
    for plan in plans {
        assert!(plan.content.contains("SID VECT1") && !plan.content.contains("11 EXIT "));
        let join = plan
            .track
            .iter()
            .skip_while(|p| p.fix.id != "EXIT")
            .nth(1)
            .unwrap();
        assert!(join.estimated && join.fix.via == "DRCT");
    }
}

#[test]
fn open_ocean_gaps_use_directs_and_vector_departures_keep_the_published_runway() {
    let sim = fixture();
    let root = sim.path().to_str().unwrap();
    let base = sim.path().join("Resources/default data");
    data(
        &base,
        "earth_aptmeta.dat",
        "KAAA K1 40 -70 100\nKBBB K1 40 -10 200",
    );
    data(&base, "earth_fix.dat", "40 -69 NEARW ENRT K1\n40 -64 COAST ENRT K1\n10 -40 SOUTH ENRT K1\n40 -16 LAND ENRT K1\n40 -11 NEARE ENRT K1");
    data(&base, "earth_awy.dat", "NEARW K1 11 COAST K1 11 N 2 180 450 A1\nCOAST K1 11 SOUTH K1 11 N 2 180 450 A2\nSOUTH K1 11 LAND K1 11 N 2 180 450 A3\nLAND K1 11 NEARE K1 11 N 2 180 450 A4");
    fs::write(
        base.join("CIFP/KAAA.dat"),
        "RWY:RW09, , ,00100;N40000000,W070000000,0000;\nSID:010,2,VECT1,RW09, , , , , , , ,VM;\n",
    )
    .unwrap();
    let plan = generate(root, "KAAA", "KBBB", 4).unwrap();
    assert!(plan.contains("DEPRWY RW09\nSID VECT1\n"));
    assert!(plan.contains("COAST A1") && plan.contains("LAND DRCT") && plan.contains("NEARE A4"));
    assert!(!plan.contains("SOUTH"));
}

#[test]
fn non_shortest_routes_rejoin_distant_airways_and_break_up_an_unpublished_ocean_crossing() {
    let sim = fixture();
    let base = sim.path().join("Resources/default data");
    data(
        &base,
        "earth_aptmeta.dat",
        "PAAA PA 45 150 100\nPBBB PB 45 -90 200",
    );
    data(
        &base,
        "earth_fix.dat",
        "45 150 WEST ENRT PA\n51 155 EXITW ENRT PA\n51 -95 ENTRYE ENRT PB\n45 -90 EAST ENRT PB",
    );
    data(
        &base,
        "earth_awy.dat",
        "WEST PA 11 EXITW PA 11 F 2 180 450 A1\nENTRYE PB 11 EAST PB 11 F 2 180 450 A2",
    );
    let plans = super::generate(sim.path().to_str().unwrap(), "PAAA", "PBBB", 35_000).unwrap();
    let longest = |plan: &super::GeneratedPlan| {
        plan.track
            .windows(2)
            .filter(|leg| leg[1].fix.via == "DRCT")
            .map(|leg| leg[0].fix.pos().distance(leg[1].fix.pos()))
            .fold(0.0, f64::max)
    };
    assert!(longest(&plans[0]) > 2500.0);
    for plan in &plans[1..] {
        assert!(
            longest(plan) <= 480.0,
            "an entire ocean became a single DCT"
        );
        assert!(
            plan.track
                .iter()
                .any(|p| p.fix.kind == 28 && p.fix.id.starts_with('N') && p.fix.id.len() == 11),
            "missing native coordinate reporting points"
        );
        assert!(plan.profile.total_nm < plans[0].profile.total_nm + 420.1);
    }
    assert!(plans[4].content.contains("EXITW A1") && plans[4].content.contains("EAST A2"));
    assert!(plans
        .windows(2)
        .all(|p| p[0].profile.total_nm <= p[1].profile.total_nm + 0.1));
}

#[test]
fn long_dispatch_routes_find_a_directional_published_crossing_beyond_the_polar_corridor() {
    let sim = fixture();
    let base = sim.path().join("Resources/default data");
    data(
        &base,
        "earth_aptmeta.dat",
        "PAAA PA -40 116 5\nPBBB PB -40 -74 5",
    );
    data(
        &base,
        "earth_fix.dat",
        concat!(
            "-40 116 WEST ENRT PA\n-38 145 COAST ENRT PA\n-42 151 ONE ENRT PA\n",
            "-47 161 TWO ENRT PA\n-51 169 THREE ENRT PA\n-55 179 FOUR ENRT PB\n",
            "-57 -173 FIVE ENRT PB\n-60 -155 LAND ENRT PB\n-40 -74 EAST ENRT PB"
        ),
    );
    data(
        &base,
        "earth_awy.dat",
        concat!(
            "WEST PA 11 COAST PA 11 F 2 180 450 J1\nCOAST PA 11 ONE PA 11 F 2 330 390 T55\n",
            "ONE PA 11 TWO PA 11 F 2 330 390 T55\nTWO PA 11 THREE PA 11 F 2 330 390 T55\n",
            "THREE PA 11 FOUR PB 11 F 2 330 390 T55\nFOUR PB 11 FIVE PB 11 F 2 330 390 T55\n",
            "FIVE PB 11 LAND PB 11 F 2 330 390 T55\nLAND PB 11 EAST PB 11 F 2 180 450 J2"
        ),
    );
    let root = sim.path().to_str().unwrap();
    let plans = super::generate(root, "PAAA", "PBBB", 35_000).unwrap();
    assert!(!plans[0].content.contains(" T55 "));
    for plan in &plans[1..] {
        assert_eq!(plan.content.matches(" T55 ").count(), 6, "{}", plan.content);
        assert!(plan.profile.total_nm > plans[0].profile.total_nm + 420.0);
        assert!(plan.profile.total_nm < plans[0].profile.total_nm * 1.28);
        assert_eq!(plan.content.matches(" LAND ").count(), 1);
    }
    for (from, to, altitude) in [("PBBB", "PAAA", 35_000), ("PAAA", "PBBB", 41_000)] {
        let unavailable = super::generate(root, from, to, altitude).unwrap();
        assert!(unavailable.iter().all(|p| !p.content.contains(" T55 ")));
    }
}

#[test]
fn joins_a_nested_star_at_the_first_flown_entry_when_the_tracks_agree() {
    let sim = fixture();
    let base = sim.path().join("Resources/default data");
    data(
        &base,
        "earth_fix.dat",
        "0 0.5 EXIT ENRT K1\n0 1 OUTER ENRT K1\n0 3 INNER ENRT K1\n0.08 2 TURN KBBB K1",
    );
    data(
        &base,
        "earth_awy.dat",
        "EXIT K1 11 OUTER K1 11 F 2 180 450 Q1\nOUTER K1 11 INNER K1 11 F 2 180 450 Q1",
    );
    fs::write(
        base.join("CIFP/KBBB.dat"),
        concat!(
            "RWY:RW09, , ,00200;N00000000,E004000000,0000;\n",
            "STAR:010,4,ARR1,OUTER,OUTER,K1,E,A, , , ,IF;\n",
            "STAR:020,4,ARR1,OUTER,TURN,K1,P,C, , , ,TF;\n",
            "STAR:030,4,ARR1,OUTER,INNER,K1,E,A, , , ,TF;\n",
            "STAR:010,4,ARR1,INNER,INNER,K1,E,A, , , ,IF;\n"
        ),
    )
    .unwrap();
    let root = sim.path().to_str().unwrap();
    let plans = super::generate(root, "KAAA", "KBBB", 35_000).unwrap();
    assert!(plans[4].content.contains("STARTRANS OUTER"));
    assert!(!plans[4].content.contains(" INNER Q1 "));
    assert!(plans[4]
        .track
        .iter()
        .any(|p| p.fix.id == "TURN" && p.section == Section::Star));
    data(
        &base,
        "earth_fix.dat",
        "0 0.5 EXIT ENRT K1\n0 1 OUTER ENRT K1\n0 3 INNER ENRT K1\n1.25 2 TURN KBBB K1",
    );
    let detour = super::generate(root, "KAAA", "KBBB", 35_000).unwrap();
    assert!(detour[4].content.contains("STARTRANS INNER"));
}

#[test]
fn missing_incompatible_and_unknown_data_are_reported_without_fabricating_a_plan() {
    let sim = fixture();
    let root = sim.path().to_str().unwrap();
    assert_eq!(
        generate(root, "../A", "KBBB", 2).unwrap_err(),
        "invalidRequest"
    );
    assert_eq!(
        generate(root, "KAAA", "KAAA", 2).unwrap_err(),
        "invalidRequest"
    );
    assert_eq!(
        generate(root, "KAAA", "ZZZZ", 2).unwrap_err(),
        "airportNotFound:ZZZZ"
    );
    let custom = sim.path().join("Custom Data");
    fs::create_dir(&custom).unwrap();
    data(&custom, "earth_fix.dat", "0 1 ONLY ENRT K1");
    assert_eq!(generate(root, "KAAA", "KBBB", 2).unwrap_err(), "noNavdata");
    for file in ["earth_nav.dat", "earth_awy.dat"] {
        fs::copy(
            sim.path().join("Resources/default data").join(file),
            custom.join(file),
        )
        .unwrap();
    }
    fs::write(
        custom.join("earth_awy.dat"),
        "I\n1100 Version - data cycle 2609\n99\n",
    )
    .unwrap();
    assert_eq!(
        generate(root, "KAAA", "KBBB", 2).unwrap_err(),
        "invalidCycle"
    );
    fs::write(custom.join("earth_424.dat"), "").unwrap();
    assert_eq!(
        generate(root, "KAAA", "KBBB", 2).unwrap_err(),
        "arincOverride"
    );
}

#[test]
fn handles_the_date_line_and_airports_without_procedures_or_aptmeta() {
    let sim = fixture();
    let root = sim.path().to_str().unwrap();
    let apt = sim
        .path()
        .join("Global Scenery/Global Airports/Earth nav data");
    fs::create_dir_all(&apt).unwrap();
    fs::write(apt.join("apt.dat"), concat!(
        "I\n1200 Generated by test\n1 5 0 0 IDAAA A\n1302 datum_lat 5\n1302 datum_lon 179.5\n1302 icao_code PAAA\n",
        "1 9 0 0 PBBB B\n1302 datum_lat 5\n1302 datum_lon -179.5\n99\n"
    )).unwrap();
    let plan = generate(root, "PAAA", "PBBB", 4).unwrap();
    assert!(plan.contains("NUMENR 3") && plan.contains("28 TOCTD DRCT"));
    let peak = plan
        .lines()
        .find(|l| l.starts_with("28 "))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>();
    assert!((peak[3].parse::<f64>().unwrap() - 8980.0).abs() < 50.0);
    assert!(peak[5].parse::<f64>().unwrap().abs() > 179.9);
    let west = super::navdata::Position::new(5.0, 179.5).unwrap();
    let east = super::navdata::Position::new(5.0, -179.5).unwrap();
    assert!((west.distance(east) - 59.81).abs() < 0.1);
}

#[test]
fn user_overrides_invalidate_the_cached_graph_and_keep_terminal_fixes_separate() {
    let sim = fixture();
    let root = sim.path().to_str().unwrap();
    let original = generate(root, "KAAA", "KBBB", 4).unwrap();
    let custom = sim.path().join("Custom Data");
    fs::create_dir(&custom).unwrap();
    data(
        &custom,
        "user_fix.dat",
        "1 2 BEND ENRT K1\n40 -100 BEND KAAA K1",
    );
    let updated = generate(root, "KAAA", "KBBB", 4).unwrap();
    assert!(original.contains("11 BEND Q1 35000 1.500000"));
    assert!(updated.contains("11 BEND Q1 35000 1.000000"));
}

#[test]
fn profile_uses_the_flown_procedure_geometry_and_keeps_native_airways_intact() {
    let sim = fixture();
    let root = sim.path().to_str().unwrap();
    let variants = super::generate(root, "KAAA", "KBBB", 30_000).unwrap();
    assert!(variants
        .windows(2)
        .all(|v| v[0].profile.total_nm <= v[1].profile.total_nm + 0.001));
    let plan = &variants[4];
    let points: Vec<_> = plan
        .track
        .iter()
        .map(|p| (p.fix.id.as_str(), p.section))
        .collect();
    assert_eq!(
        points,
        [
            ("KAAA", Section::Enroute),
            ("DEP01", Section::Sid),
            ("EXIT", Section::Sid),
            ("BEND", Section::Enroute),
            ("ENTRY", Section::Enroute),
            ("ARR01", Section::Star),
            ("KBBB", Section::Star)
        ]
    );
    assert_eq!(plan.profile.peak_altitude, 30_000.0);
    assert!(plan.profile.climb_end_nm < plan.profile.descent_start_nm);
    assert!(plan
        .track
        .iter()
        .all(|p| p.fix.altitude.unwrap() <= 30_000.0));
    assert!(!plan.content.contains("28 ") && !plan.content.contains("DEP01"));
    let low = super::generate(root, "KAAA", "KBBB", 12_000).unwrap();
    assert!(low.iter().all(|p| !p.content.contains(" Q1 ")));
    assert_eq!(
        super::generate(root, "KAAA", "KBBB", 150).unwrap_err(),
        "belowAirport:200"
    );
    assert_eq!(
        super::generate(root, "KAAA", "KBBB", 70_000).unwrap_err(),
        "invalidAltitude"
    );

    let native = plan
        .track
        .iter()
        .filter_map(|p| {
            let mut fix = p.fix.clone();
            fix.via = p.fms_via.clone()?;
            Some(fix)
        })
        .collect::<Vec<_>>();
    let fields = plan
        .content
        .lines()
        .skip(2)
        .take_while(|l| !l.starts_with("NUMENR"))
        .filter_map(|l| l.split_once(' '))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let restored = super::expand_saved(root, &fields, native).unwrap();
    assert_eq!(
        points,
        restored
            .iter()
            .map(|p| (p.fix.id.as_str(), p.section))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_short_hop_skips_remote_procedures_and_exports_its_reachable_peak() {
    let sim = fixture();
    let base = sim.path().join("Resources/default data");
    data(
        &base,
        "earth_aptmeta.dat",
        "KAAA K1 0 0 100\nKBBB K1 0 0.1 200",
    );
    let variants = super::generate(sim.path().to_str().unwrap(), "KAAA", "KBBB", 35_000).unwrap();
    for plan in variants {
        assert!(!plan.content.contains("\nSID ") && !plan.content.contains("\nSTAR "));
        assert!((plan.profile.total_nm - 6.0).abs() < 0.1);
        assert!((plan.profile.peak_altitude - 1050.0).abs() < 2.0);
        assert!((plan.profile.climb_end_nm - plan.profile.descent_start_nm).abs() < 0.001);
        assert!(plan
            .content
            .contains(&format!("28 TOCTD DRCT {:.0} ", plan.profile.peak_altitude)));
    }
}

#[test]
fn concurrent_exports_preserve_existing_files_and_publish_the_previewed_bytes() {
    let sim = fixture();
    let root = sim.path().to_str().unwrap();
    let raw = generate(root, "KAAA", "KBBB", 2).unwrap();
    assert_eq!(
        flight_plans::export_generated(root, &raw).unwrap(),
        "KAAAKBBB.fms"
    );
    let folder = sim.path().join("Output/FMS plans");
    fs::write(folder.join("KAAAKBBB.fms"), "existing plan").unwrap();
    let mut names = std::thread::scope(|scope| {
        let tasks: Vec<_> = (0..3)
            .map(|_| scope.spawn(|| flight_plans::export_generated(root, &raw).unwrap()))
            .collect();
        tasks
            .into_iter()
            .map(|task| task.join().unwrap())
            .collect::<Vec<_>>()
    });
    names.sort();
    assert_eq!(
        names,
        ["KAAAKBBB.1.fms", "KAAAKBBB.2.fms", "KAAAKBBB.3.fms"]
    );
    for name in names {
        assert_eq!(flight_plans::read(root, &name).unwrap(), raw);
    }
    assert_eq!(
        fs::read_to_string(folder.join("KAAAKBBB.fms")).unwrap(),
        "existing plan"
    );
    assert!(flight_plans::export_generated(root, &raw.replace("ADEP KAAA", "ADEP ../X")).is_err());
}
