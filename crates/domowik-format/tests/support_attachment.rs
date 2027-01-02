//! Unit and contract tests for horizontal object-to-object support attachment
//! (`supportedBy`) in `domowik-format`.

use domowik_format::*;
use serde_json::json;
use uuid::Uuid;

fn sample_digest() -> String {
    format!("sha256:{}", "c".repeat(64))
}

fn make_asset(
    level_id: Uuid,
    name: &str,
    pos: [f64; 2],
    rot: f64,
    fp: [f64; 2],
    height: f64,
) -> AssetInstance {
    let mut unknown = serde_json::Map::new();
    unknown.insert("editorFootprintMm".into(), json!(fp));
    unknown.insert("editorHeightMm".into(), json!(height));
    AssetInstance::from_model_digest(
        Uuid::now_v7(),
        level_id,
        sample_digest(),
        InstanceTransform {
            translation_mm: pos,
            scale_uniform: 1.0,
            rotation_deg: rot,
            unknown: Default::default(),
        },
        Some(name.into()),
        None,
        Some(AssetRole::Furniture),
        unknown,
    )
}

#[test]
fn supported_by_wire_round_trip_and_legacy_compatibility() {
    let level_id = Uuid::now_v7();
    let host = make_asset(
        level_id,
        "Countertop",
        [1000.0, 500.0],
        0.0,
        [1200.0, 600.0],
        40.0,
    );
    let mut child = make_asset(
        level_id,
        "Coffee Maker",
        [1150.0, 550.0],
        90.0,
        [250.0, 300.0],
        320.0,
    );

    // Legacy asset without supportedBy omits the key completely.
    let legacy_json = serde_json::to_value(&child).expect("serialises");
    assert!(legacy_json.get("supportedBy").is_none());
    let decoded_legacy: AssetInstance = serde_json::from_value(legacy_json).expect("deserialises");
    assert_eq!(decoded_legacy.support_attachment().unwrap(), None);

    // Attach support and verify camelCase top-level JSON shape & round-trip.
    let support = SupportAttachment {
        host_asset_id: host.id,
        surface: SupportSurface::Top,
        local_position_mm: [150.0, -0.0],
        clearance_mm: -0.0,
        local_rotation_deg: 90.0,
    };
    child.set_support_attachment(Some(support));
    let wire = serde_json::to_value(&child).expect("serialises");
    let sb = wire.get("supportedBy").expect("top-level supportedBy");
    assert_eq!(sb["hostAssetId"], json!(host.id));
    assert_eq!(sb["surface"], json!("top"));
    assert_eq!(sb["localPositionMm"], json!([150.0, 0.0]));
    assert_eq!(sb["clearanceMm"], json!(0.0));
    assert_eq!(sb["localRotationDeg"], json!(90.0));

    let decoded: AssetInstance = serde_json::from_value(wire).expect("deserialises");
    assert_eq!(
        decoded.support_attachment().unwrap(),
        Some(SupportAttachment {
            host_asset_id: host.id,
            surface: SupportSurface::Top,
            local_position_mm: [150.0, 0.0],
            clearance_mm: 0.0,
            local_rotation_deg: 90.0,
        })
    );

    // Optional defaults on read (`surface`, `clearanceMm`, `localRotationDeg`).
    let minimal: SupportAttachment = serde_json::from_value(json!({
        "hostAssetId": host.id,
        "localPositionMm": [10.0, -20.0]
    }))
    .expect("minimal supportedBy parses");
    assert_eq!(minimal.surface, SupportSurface::Top);
    assert_eq!(minimal.clearance_mm, 0.0);
    assert_eq!(minimal.local_rotation_deg, 0.0);
}

#[test]
fn validate_accepts_valid_multi_level_chain_and_wall_hosted_root() {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let wall = Wall::new(
        level_id,
        Point::new(0.0, 0.0),
        Point::new(4000.0, 0.0),
        200.0,
        2600.0,
    );
    let wall_id = wall.id;
    doc.walls.push(wall);

    // Wall-mounted base cabinet -> countertop -> coffee maker.
    let mut cabinet = make_asset(
        level_id,
        "Base Cabinet",
        [2000.0, 400.0],
        0.0,
        [1200.0, 600.0],
        850.0,
    );
    cabinet.attachment = Some(AssetAttachment::Wall {
        host_wall_id: wall_id,
        side: Side::Left,
        u: 0.5,
        elevation_mm: 0.0,
        inset_mm: 0.0,
    });
    let mut countertop = make_asset(
        level_id,
        "Countertop",
        [2000.0, 400.0],
        0.0,
        [1200.0, 600.0],
        40.0,
    );
    countertop.set_support_attachment(Some(SupportAttachment {
        host_asset_id: cabinet.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let mut coffee = make_asset(
        level_id,
        "Coffee Maker",
        [2100.0, 420.0],
        15.0,
        [250.0, 300.0],
        320.0,
    );
    coffee.set_support_attachment(Some(SupportAttachment {
        host_asset_id: countertop.id,
        surface: SupportSurface::Top,
        local_position_mm: [100.0, 20.0],
        clearance_mm: 2.0,
        local_rotation_deg: 15.0,
    }));

    // Deliberately push child before parent to verify order independence.
    doc.asset_instances
        .extend([coffee.clone(), countertop.clone(), cabinet.clone()]);
    assert_eq!(doc.validate(), vec![]);

    let topo = doc.supported_descendants_topological(&[cabinet.id]);
    assert_eq!(topo, vec![countertop.id, coffee.id]);
}

#[test]
fn validate_rejects_dangling_host_cross_level_and_conflicting_parents() {
    let mut doc = Document::with_ground_floor();
    let level_1 = doc.levels[0].id;
    let level_2 = Level::new("Upper");
    let level_2_id = level_2.id;
    doc.levels.push(level_2);
    let wall = Wall::new(
        level_1,
        Point::new(0.0, 0.0),
        Point::new(3000.0, 0.0),
        150.0,
        2500.0,
    );
    let wall_id = wall.id;
    doc.walls.push(wall);

    let host_l1 = make_asset(
        level_1,
        "Table L1",
        [1000.0, 1000.0],
        0.0,
        [1200.0, 800.0],
        750.0,
    );
    let host_l2 = make_asset(
        level_2_id,
        "Table L2",
        [1000.0, 1000.0],
        0.0,
        [1200.0, 800.0],
        750.0,
    );
    doc.asset_instances
        .extend([host_l1.clone(), host_l2.clone()]);

    // 1. Dangling host.
    let mut dangling = make_asset(
        level_1,
        "Bowl",
        [1000.0, 1000.0],
        0.0,
        [200.0, 200.0],
        100.0,
    );
    dangling.set_support_attachment(Some(SupportAttachment {
        host_asset_id: Uuid::now_v7(),
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let mut d1 = doc.clone();
    d1.asset_instances.push(dangling.clone());
    assert!(d1.validate().iter().any(
        |e| matches!(e, ValidationError::Support { id, reason } if *id == dangling.id && reason.contains("unknown host"))
    ));

    // 2. Cross-level host.
    let mut cross = make_asset(
        level_1,
        "Lamp",
        [1000.0, 1000.0],
        0.0,
        [200.0, 200.0],
        300.0,
    );
    cross.set_support_attachment(Some(SupportAttachment {
        host_asset_id: host_l2.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let mut d2 = doc.clone();
    d2.asset_instances.push(cross.clone());
    assert!(d2.validate().iter().any(
        |e| matches!(e, ValidationError::Support { id, reason } if *id == cross.id && reason.contains("same level"))
    ));

    // 3. Conflicting authoritative parent (Wall + supportedBy).
    let mut wall_child = make_asset(
        level_1,
        "Sconce",
        [1000.0, 1000.0],
        0.0,
        [200.0, 150.0],
        250.0,
    );
    wall_child.attachment = Some(AssetAttachment::Wall {
        host_wall_id: wall_id,
        side: Side::Left,
        u: 0.5,
        elevation_mm: 1200.0,
        inset_mm: 0.0,
    });
    wall_child.set_support_attachment(Some(SupportAttachment {
        host_asset_id: host_l1.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let mut d3 = doc.clone();
    d3.asset_instances.push(wall_child.clone());
    assert!(d3.validate().iter().any(
        |e| matches!(e, ValidationError::Support { id, reason } if *id == wall_child.id && reason.contains("authoritative transform parent"))
    ));

    // 4. Conflicting authoritative parent (Ceiling + supportedBy).
    let mut ceil_child = make_asset(
        level_1,
        "Pendant",
        [1000.0, 1000.0],
        0.0,
        [200.0, 200.0],
        300.0,
    );
    ceil_child.attachment = Some(AssetAttachment::Ceiling {
        drop_mm: 200.0,
        ceiling_height_mm: None,
    });
    ceil_child.set_support_attachment(Some(SupportAttachment {
        host_asset_id: host_l1.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let mut d4 = doc.clone();
    d4.asset_instances.push(ceil_child.clone());
    assert!(d4.validate().iter().any(
        |e| matches!(e, ValidationError::Support { id, reason } if *id == ceil_child.id && reason.contains("authoritative transform parent"))
    ));
}

#[test]
fn validate_rejects_self_two_node_and_three_node_cycles() {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;

    // Direct self-cycle A -> A.
    let mut a = make_asset(level_id, "A", [0.0, 0.0], 0.0, [400.0, 400.0], 400.0);
    let a_id = a.id;
    a.set_support_attachment(Some(SupportAttachment {
        host_asset_id: a_id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let mut d_self = doc.clone();
    d_self.asset_instances.push(a);
    assert!(d_self.validate().iter().any(
        |e| matches!(e, ValidationError::Support { id, reason } if *id == a_id && reason.contains("cycle"))
    ));

    // 2-cycle: A -> B -> A.
    let mut a2 = make_asset(level_id, "A2", [0.0, 0.0], 0.0, [400.0, 400.0], 400.0);
    let mut b2 = make_asset(level_id, "B2", [0.0, 0.0], 0.0, [400.0, 400.0], 400.0);
    a2.set_support_attachment(Some(SupportAttachment {
        host_asset_id: b2.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    b2.set_support_attachment(Some(SupportAttachment {
        host_asset_id: a2.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let mut d2 = doc.clone();
    d2.asset_instances.extend([a2.clone(), b2.clone()]);
    let errs2 = d2.validate();
    assert!(errs2.iter().any(
        |e| matches!(e, ValidationError::Support { id, reason } if *id == a2.id && reason.contains("cycle"))
    ));
    assert!(errs2.iter().any(
        |e| matches!(e, ValidationError::Support { id, reason } if *id == b2.id && reason.contains("cycle"))
    ));

    // 3-cycle A -> B -> C -> A, plus tail D -> A.
    let mut x = make_asset(level_id, "X", [0.0, 0.0], 0.0, [400.0, 400.0], 400.0);
    let mut y = make_asset(level_id, "Y", [0.0, 0.0], 0.0, [400.0, 400.0], 400.0);
    let mut z = make_asset(level_id, "Z", [0.0, 0.0], 0.0, [400.0, 400.0], 400.0);
    let mut tail = make_asset(level_id, "Tail", [0.0, 0.0], 0.0, [200.0, 200.0], 200.0);
    x.set_support_attachment(Some(SupportAttachment {
        host_asset_id: y.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    y.set_support_attachment(Some(SupportAttachment {
        host_asset_id: z.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    z.set_support_attachment(Some(SupportAttachment {
        host_asset_id: x.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    tail.set_support_attachment(Some(SupportAttachment {
        host_asset_id: x.id,
        surface: SupportSurface::Top,
        local_position_mm: [0.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    doc.asset_instances
        .extend([tail.clone(), x.clone(), y.clone(), z.clone()]);
    let errs3 = doc.validate();
    for cyc_id in [x.id, y.id, z.id] {
        assert!(
            errs3.iter().any(|e| matches!(
                e,
                ValidationError::Support { id, reason } if *id == cyc_id && reason.contains("cycle")
            )),
            "expected cycle error for {cyc_id}, got {errs3:?}"
        );
    }
    // Topological query must terminate cleanly even on cyclic data.
    let _ = doc.supported_descendants_topological(&[x.id]);
}

#[test]
fn validate_rejects_malformed_and_out_of_bounds_supported_by_values() {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let host = make_asset(level_id, "Host", [0.0, 0.0], 0.0, [1000.0, 600.0], 800.0);
    doc.asset_instances.push(host.clone());

    let bad_payloads = [
        serde_json::Value::Null,
        json!("not-an-object"),
        json!({"hostAssetId": "bad-uuid", "localPositionMm": [0.0, 0.0]}),
        json!({"hostAssetId": host.id, "localPositionMm": [0.0, 0.0], "surface": "bottom"}),
        json!({"hostAssetId": host.id, "localPositionMm": [0.0, 0.0], "extraField": true}),
        json!({"hostAssetId": host.id, "localPositionMm": [0.0, 0.0], "clearanceMm": -1.0}),
        json!({"hostAssetId": host.id, "localPositionMm": [0.0, 0.0], "clearanceMm": DIMENSION_CAP_MM + 1.0}),
        json!({"hostAssetId": host.id, "localPositionMm": [COORD_BOUND_MM + 1.0, 0.0]}),
    ];

    for payload in bad_payloads {
        let mut d = doc.clone();
        let mut child = make_asset(level_id, "Child", [0.0, 0.0], 0.0, [200.0, 200.0], 200.0);
        child
            .unknown
            .insert(SUPPORTED_BY_FIELD.into(), payload.clone());
        let child_id = child.id;
        d.asset_instances.push(child);
        assert!(
            d.validate()
                .iter()
                .any(|e| matches!(e, ValidationError::Support { id, .. } if *id == child_id)),
            "payload {payload:?} must fail validation"
        );
    }

    // Rust-side non-finite validation check (JSON cannot encode NaN/Inf).
    for bad in [
        SupportAttachment {
            host_asset_id: host.id,
            surface: SupportSurface::Top,
            local_position_mm: [f64::NAN, 0.0],
            clearance_mm: 0.0,
            local_rotation_deg: 0.0,
        },
        SupportAttachment {
            host_asset_id: host.id,
            surface: SupportSurface::Top,
            local_position_mm: [0.0, f64::INFINITY],
            clearance_mm: 0.0,
            local_rotation_deg: 0.0,
        },
        SupportAttachment {
            host_asset_id: host.id,
            surface: SupportSurface::Top,
            local_position_mm: [0.0, 0.0],
            clearance_mm: f64::NAN,
            local_rotation_deg: 0.0,
        },
        SupportAttachment {
            host_asset_id: host.id,
            surface: SupportSurface::Top,
            local_position_mm: [0.0, 0.0],
            clearance_mm: -0.1,
            local_rotation_deg: 0.0,
        },
        SupportAttachment {
            host_asset_id: host.id,
            surface: SupportSurface::Top,
            local_position_mm: [0.0, 0.0],
            clearance_mm: 0.0,
            local_rotation_deg: f64::NEG_INFINITY,
        },
    ] {
        assert!(bad.validate_fields().is_err(), "{bad:?} must fail");
    }
}

#[test]
fn local_world_transform_round_trips_exact_at_cardinal_and_arbitrary_angles() {
    let host_pos = [1200.0, 3400.0];
    let child_pos = [1450.0, 3250.0];
    let child_rot = 45.0;

    for host_rot in [0.0, 90.0, 180.0, 270.0, 37.5, -135.0] {
        let (local_pos, local_rot) = world_to_host_local(host_pos, host_rot, child_pos, child_rot);
        let support = SupportAttachment {
            host_asset_id: Uuid::nil(),
            surface: SupportSurface::Top,
            local_position_mm: local_pos,
            clearance_mm: 12.5,
            local_rotation_deg: local_rot,
        };
        let back = host_local_to_world(host_pos, host_rot, 850.0, &support);
        assert!(
            (back.translation_mm[0] - child_pos[0]).abs() < 1e-9,
            "rot={host_rot}"
        );
        assert!(
            (back.translation_mm[1] - child_pos[1]).abs() < 1e-9,
            "rot={host_rot}"
        );
        assert!(
            (back.rotation_deg - child_rot).abs() < 1e-9,
            "rot={host_rot}"
        );
        assert!((back.elevation_mm - 862.5).abs() < 1e-9);
    }

    // Cardinal 90° rotation must be bit-exact without cosine drift.
    let support = SupportAttachment {
        host_asset_id: Uuid::nil(),
        surface: SupportSurface::Top,
        local_position_mm: [200.0, 50.0],
        clearance_mm: 0.0,
        local_rotation_deg: 30.0,
    };
    let pose = host_local_to_world([1000.0, 2000.0], 90.0, 800.0, &support);
    assert_eq!(pose.translation_mm, [950.0, 2200.0]);
    assert_eq!(pose.rotation_deg, 120.0);
    assert_eq!(pose.elevation_mm, 800.0);
}
