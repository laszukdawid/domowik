use serde_json::Value;
use std::{path::Path, process::Command};

fn run(path: &Path, top: &str, sub: Option<&str>, args: &[&str]) -> std::process::Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_domowik"));
    c.arg(top);
    if let Some(s) = sub {
        c.arg(s);
    }
    c.arg(path).args(args).output().unwrap()
}
fn ok(path: &Path, top: &str, sub: Option<&str>, args: &[&str]) -> String {
    let out = run(path, top, sub, args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn info(path: &Path) -> Value {
    serde_json::from_str(&ok(path, "info", None, &["--json"])).unwrap()
}

#[test]
fn invalid_stair_exports_keep_valid_stairs_and_report_the_same_omissions() {
    use domowik_format::*;
    use uuid::Uuid;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("invalid-stair.domo");
    let mut d = Document::with_ground_floor();
    let lower = d.levels[0].id;
    let mut upper = Level::new("Upper");
    upper.elevation_mm = 2600.0;
    let high = upper.id;
    d.levels.push(upper);
    let connection = LevelConnection {
        id: Uuid::now_v7(),
        name: "Synthetic connection".into(),
        from: ConnectionEndpoint {
            level_id: lower,
            position_mm: [0.0, 0.0],
            offset_mm: 0.0,
        },
        to: ConnectionEndpoint {
            level_id: high,
            position_mm: [3780.0, 0.0],
            offset_mm: 0.0,
        },
        unknown: Default::default(),
    };
    let valid = Staircase {
        id: Uuid::now_v7(),
        name: "Valid stair".into(),
        connection_id: connection.id,
        width_mm: 924.0,
        risers: 15,
        guard_height_mm: 1000.0,
        opening_ids: vec![],
        unknown: Default::default(),
    };
    let mut invalid = valid.clone();
    invalid.id = Uuid::now_v7();
    invalid.risers = 1;
    d.level_connections.push(connection);
    d.staircases = vec![invalid.clone(), valid.clone()];
    let (svg, _, diagnostics) =
        domowik_cli::svg::render_level_diagnostics(&d, lower, &Default::default());
    assert!(svg.contains(&format!("data-entity=\"{}\"", valid.id)));
    assert!(!svg.contains(&format!("data-entity=\"{}\"", invalid.id)));
    let png = domowik_cli::png::render_level(&d, lower, 0.1).unwrap();
    assert_eq!(png.construction_diagnostics, diagnostics);
    assert!(png.png.len() > 100);
    assert_eq!(diagnostics.len(), 1);
    domowik_container::write_package(&path, &domowik_container::Package::new(d)).unwrap();
    let before = std::fs::read(&path).unwrap();
    for kind in ["svg", "png"] {
        let out = temp.path().join(format!("drawing.{kind}"));
        let result = ok(
            &path,
            &format!("export-{kind}"),
            None,
            &[out.to_str().unwrap()],
        );
        assert!(result.contains(&diagnostics[0]));
        assert!(std::fs::metadata(out).unwrap().len() > 100);
    }
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "rendering must not repair the source"
    );
}

#[test]
fn stair_cli_reopens_exports_undoes_and_refuses_invalid_changes_without_writing() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().join("synthetic.domo");
    ok(&p, "new", None, &[]);
    ok(&p, "add-level", None, &["Upper", "--elevation", "2600"]);
    assert_eq!(info(&p)["formatVersion"], "0.1");
    ok(
        &p,
        "stair",
        Some("add"),
        &[
            "--name",
            "Synthetic stair",
            "--lower-level",
            "Level 1",
            "--upper-level",
            "Upper",
            "--start",
            "-1000,1000",
            "--end",
            "2780,1000",
            "--width",
            "900",
            "--risers",
            "15",
            "--guard-height",
            "1000",
            "--cut-upper-floor",
        ],
    );
    let report = info(&p);
    assert_eq!(report["formatVersion"], "0.2");
    assert_eq!(report["valid"], true);
    assert_eq!(report["levels"][0]["staircases"][0]["direction"], "UP");
    assert_eq!(report["levels"][1]["staircases"][0]["direction"], "DOWN");
    for (level, direction) in [("Level 1", "UP"), ("Upper", "DOWN")] {
        let svg = temp.path().join(format!("{direction}.svg"));
        ok(
            &p,
            "export-svg",
            None,
            &[svg.to_str().unwrap(), "--level", level],
        );
        let text = std::fs::read_to_string(svg).unwrap();
        assert!(text.contains(&format!("<title>{direction}</title>")));
        assert!(text.contains("data-entity="));
        let png = temp.path().join(format!("{direction}.png"));
        ok(
            &p,
            "export-png",
            None,
            &[png.to_str().unwrap(), "--level", level],
        );
        assert!(std::fs::metadata(png).unwrap().len() > 100);
    }
    let before = std::fs::read(&p).unwrap();
    let out = run(
        &p,
        "stair",
        Some("set"),
        &["Synthetic stair", "--risers", "1"],
    );
    assert!(!out.status.success());
    assert_eq!(std::fs::read(&p).unwrap(), before);
    ok(
        &p,
        "stair",
        Some("set"),
        &["Synthetic stair", "--width", "1000"],
    );
    let report = info(&p);
    assert_eq!(
        report["levels"][1]["hostedOpenings"][0]["footprint"]["widthMm"],
        1000.0
    );
    let before = std::fs::read(&p).unwrap();
    ok(
        &p,
        "stair",
        Some("set"),
        &["Synthetic stair", "--width", "1000"],
    );
    assert_eq!(
        std::fs::read(&p).unwrap(),
        before,
        "no-op creates no history or rewrite"
    );
    ok(&p, "stair", Some("remove"), &["Synthetic stair"]);
    assert!(info(&p)["levels"][0]["staircases"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        info(&p)["levels"][1]["hostedOpenings"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    ok(&p, "undo", None, &[]);
    assert_eq!(
        info(&p)["levels"][0]["staircases"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    ok(
        &p,
        "stair",
        Some("set"),
        &[
            "Synthetic stair",
            "--name",
            "Garden stairs",
            "--start-elevation",
            "2450",
            "--end-elevation",
            "200",
            "--risers",
            "13",
        ],
    );
    let changed = info(&p);
    let s = &changed["levels"][0]["staircases"][0];
    assert_eq!(s["name"], "Garden stairs");
    assert_eq!(s["startElevationMm"], 2450.0);
    assert_eq!(s["endElevationMm"], 200.0);
    assert_eq!(s["riseMm"], 2250.0);
    assert_eq!(s["risers"], 13);
    ok(&p, "undo", None, &[]);
    assert_eq!(
        info(&p)["levels"][0]["staircases"][0]["name"],
        "Synthetic stair"
    );
}

#[test]
fn independent_bodies_cuts_and_connections_are_authorable_and_references_guard_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().join("construction.domo");
    ok(&p, "new", None, &[]);
    ok(
        &p,
        "construction",
        Some("add-body"),
        &[
            "--name",
            "Test platform",
            "--level",
            "Level 1",
            "--role",
            "platform",
            "--start",
            "0,0",
            "--end",
            "4000,0",
            "--width",
            "2000",
            "--thickness",
            "200",
            "--bottom",
            "-200",
            "--end-bottom",
            "300",
        ],
    );
    ok(
        &p,
        "construction",
        Some("add-opening"),
        &[
            "--name",
            "Test void",
            "--body",
            "Test platform",
            "--start",
            "1000,0",
            "--end",
            "2000,0",
            "--width",
            "500",
        ],
    );
    assert_eq!(
        info(&p)["levels"][0]["constructionBodies"][0]["bottomOffsetsMm"],
        serde_json::json!([-200.0, 300.0])
    );
    let before = std::fs::read(&p).unwrap();
    assert!(!run(&p, "construction", Some("remove"), &["Test platform"])
        .status
        .success());
    assert_eq!(std::fs::read(&p).unwrap(), before);
    ok(&p, "construction", Some("remove"), &["Test void"]);
    ok(&p, "construction", Some("remove"), &["Test platform"]);
    assert_eq!(
        info(&p)["formatVersion"],
        "0.2",
        "history remains version-gated after deletion"
    );
}

#[test]
fn bulkhead_cli_authors_ceiling_relative_drop_passes_strict_check_roundtrips_and_renders_3d() {
    use std::collections::{BTreeMap, BTreeSet};

    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().join("kitchen-bulkhead.domo");
    ok(&p, "new", None, &[]);
    ok(
        &p,
        "set-level",
        None,
        &[
            "Level 1",
            "--wall-height",
            "2440",
            "--ceiling-height",
            "2440",
        ],
    );
    // Build a closed kitchen room (4000 x 4000 mm) with a named room record.
    for (x1, y1, x2, y2) in [
        ("0", "0", "4000", "0"),
        ("4000", "0", "4000", "4000"),
        ("4000", "4000", "0", "4000"),
        ("0", "4000", "0", "0"),
    ] {
        ok(
            &p,
            "add-wall",
            None,
            &[x1, y1, x2, y2, "--thickness", "200"],
        );
    }
    ok(
        &p,
        "room",
        Some("add"),
        &["2000", "2000", "--name", "Kitchen"],
    );

    // 1. Author ceiling-relative bulkhead with 300 mm drop on a 2440 mm ceiling + finish color.
    let created = ok(
        &p,
        "construction",
        Some("add-bulkhead"),
        &[
            "--name",
            "Kitchen north bulkhead",
            "--start",
            "100,3600",
            "--end",
            "3900,3600",
            "--width",
            "600",
            "--drop",
            "300",
            "--color",
            "#f2f0eb",
        ],
    );
    assert!(created.contains("bottom 2140.0 mm"));
    assert!(created.contains("drop 300.0 mm"));

    let report = info(&p);
    assert_eq!(report["formatVersion"], "0.2");
    assert_eq!(report["valid"], true);
    let body0 = &report["levels"][0]["constructionBodies"][0];
    assert_eq!(body0["name"], "Kitchen north bulkhead");
    assert_eq!(body0["role"], "beam");
    assert_eq!(
        body0["bottomOffsetsMm"],
        serde_json::json!([2140.0, 2140.0])
    );
    assert_eq!(body0["thicknessMm"], 300.0);
    assert_eq!(body0["color"], "#F2F0EB");

    // Passes validate, check --strict, and check --strict --clearance with 0 warnings.
    ok(&p, "validate", None, &[]);
    let check_json: Value =
        serde_json::from_str(&ok(&p, "check", None, &["--strict", "--json"])).unwrap();
    assert_eq!(check_json["warnings"], 0);
    let check_clearance: Value = serde_json::from_str(&ok(
        &p,
        "check",
        None,
        &["--strict", "--clearance", "--json"],
    ))
    .unwrap();
    assert_eq!(check_clearance["warnings"], 0);

    // Round-trips cleanly through .domo save/load and compaction, and builds valid 3D scene.
    let reopened = domowik_container::Plan::open(&p).unwrap();
    assert!(reopened.document().validate_plan().is_empty());
    assert_eq!(reopened.document().construction_bodies.len(), 1);
    let body = &reopened.document().construction_bodies[0];
    assert_eq!(body.role, domowik_format::BodyRole::Beam);
    assert_eq!(body.bottom_offsets_mm, [2140.0, 2140.0]);
    assert_eq!(body.thickness_mm, 300.0);
    assert_eq!(
        domowik_format::appearance::construction_body_color(body).unwrap(),
        Some(domowik_format::appearance::RgbColor([0xF2, 0xF0, 0xEB]))
    );
    let compacted = domowik_container::read_package(&p)
        .unwrap()
        .compacted()
        .unwrap();
    assert_eq!(compacted.snapshot.construction_bodies[0], *body);

    let level_id = reopened.document().levels[0].id;
    let scene = domowik_scene::build(
        reopened.document(),
        &[level_id],
        &BTreeSet::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    let mesh = &scene.meshes[&format!("geometry:body:{}:0", body.id)];
    assert!(mesh.iter().all(|v| v.is_finite()));
    let min_y = mesh
        .as_chunks::<10>()
        .0
        .iter()
        .map(|v| v[1])
        .fold(f32::INFINITY, f32::min);
    let max_y = mesh
        .as_chunks::<10>()
        .0
        .iter()
        .map(|v| v[1])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!((min_y - 2.14).abs() < 1e-5, "min_y={min_y}");
    assert!((max_y - 2.44).abs() < 1e-5, "max_y={max_y}");
    let node = scene
        .nodes
        .iter()
        .find(|n| n.id == format!("body:{}:0", body.id))
        .unwrap();
    let [r, g, b] = domowik_format::appearance::RgbColor([0xF2, 0xF0, 0xEB]).rgb();
    assert_eq!(node.color, [r, g, b, 1.0]);

    // 2. Add a second adjacent leg to form an L-shaped kitchen bulkhead (using --drop-mm / --ceiling-height-mm aliases).
    ok(
        &p,
        "construction",
        Some("add-bulkhead"),
        &[
            "--name",
            "Kitchen west bulkhead",
            "--level",
            "Level 1",
            "--start",
            "400,1200",
            "--end",
            "400,3300",
            "--width",
            "600",
            "--drop-mm",
            "300",
            "--ceiling-height-mm",
            "2440",
            "--color",
            "#F2F0EB",
        ],
    );
    let report = info(&p);
    let bodies = report["levels"][0]["constructionBodies"]
        .as_array()
        .unwrap();
    assert_eq!(bodies.len(), 2);
    assert_eq!(
        bodies[1]["bottomOffsetsMm"],
        serde_json::json!([2140.0, 2140.0])
    );
    assert_eq!(bodies[1]["thicknessMm"], 300.0);

    // L-shaped joined bulkheads pass check --strict and check --strict --clearance with 0 warnings.
    let l_check: Value =
        serde_json::from_str(&ok(&p, "check", None, &["--strict", "--json"])).unwrap();
    assert_eq!(l_check["warnings"], 0);
    ok(&p, "check", None, &["--strict", "--clearance"]);

    // 3. Invalid inputs fail without mutating the .domo file.
    let before = std::fs::read(&p).unwrap();
    for bad_args in [
        vec![
            "--name",
            "Zero drop",
            "--start",
            "0,0",
            "--end",
            "1000,0",
            "--width",
            "500",
            "--drop",
            "0",
        ],
        vec![
            "--name", "Neg drop", "--start", "0,0", "--end", "1000,0", "--width", "500", "--drop",
            "-100",
        ],
        vec![
            "--name",
            "Equal ceiling",
            "--start",
            "0,0",
            "--end",
            "1000,0",
            "--width",
            "500",
            "--drop",
            "2440",
        ],
        vec![
            "--name",
            "Exceeds ceiling",
            "--start",
            "0,0",
            "--end",
            "1000,0",
            "--width",
            "500",
            "--drop",
            "2600",
        ],
        vec![
            "--name",
            "Zero width",
            "--start",
            "0,0",
            "--end",
            "1000,0",
            "--width",
            "0",
            "--drop",
            "300",
        ],
        vec![
            "--name",
            "Zero length",
            "--start",
            "500,500",
            "--end",
            "500,500",
            "--width",
            "500",
            "--drop",
            "300",
        ],
        vec![
            "--name",
            "Bad color",
            "--start",
            "0,0",
            "--end",
            "1000,0",
            "--width",
            "500",
            "--drop",
            "300",
            "--color",
            "white",
        ],
    ] {
        let out = run(&p, "construction", Some("add-bulkhead"), &bad_args);
        assert!(
            !out.status.success(),
            "expected failure for args {bad_args:?}"
        );
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }

    // 4. Undo and remove work cleanly.
    ok(&p, "undo", None, &[]);
    assert_eq!(
        info(&p)["levels"][0]["constructionBodies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    ok(
        &p,
        "construction",
        Some("remove"),
        &["Kitchen north bulkhead"],
    );
    assert!(info(&p)["levels"][0]["constructionBodies"]
        .as_array()
        .unwrap()
        .is_empty());
}
