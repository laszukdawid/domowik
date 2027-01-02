//! The browser 3D presenter (issue 0088, ADR 0012).
//!
//! [`WebRenderer`] owns one WebGPU device and one canvas surface and wraps the
//! shared [`domowik_renderer::Renderer`]: the same pipelines, shader and
//! scene contract as the macOS presenter. Scenes arrive as
//! `domowik-scene-wire` frames from the core module; camera matrices arrive
//! from the editor in GL depth convention, as on macOS.
//!
//! # Threading and errors
//!
//! Everything runs on the page's thread; JavaScript holds the object and calls
//! it in order. Creation is asynchronous (adapter and device requests are
//! promises) and rejects with a message when WebGPU is missing. Other calls
//! return `Err(message)` and leave the previous scene and frame in place. GPU
//! validation errors are recorded in the statistics' `error` field.

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::WebRenderer;

/// One placed mesh, keyed by mesh name as the renderer takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub mesh: String,
    pub matrix: [f32; 16],
    pub normal_matrix: [f32; 9],
    pub color: [f32; 4],
    pub transparent: bool,
}

/// A decoded frame's instances with their mesh indices resolved to names.
/// Shared by the browser wrapper and its native-run tests.
pub fn instances(frame: &domowik_scene_wire::Frame) -> Vec<Placed> {
    frame
        .instances
        .iter()
        .map(|i| Placed {
            mesh: frame.meshes[i.mesh as usize].0.clone(),
            matrix: i.matrix,
            normal_matrix: i.normal_matrix,
            color: i.color,
            transparent: i.transparent,
        })
        .collect()
}

/// The JSON the presenter hands back after a scene loads: the frame header's
/// camera framing and diagnostics, plus its producer extras.
pub fn scene_summary(frame: &domowik_scene_wire::Frame) -> String {
    let h = &frame.header;
    let mut out = serde_json::json!({
        "originMm": h.origin_mm,
        "center": h.center,
        "radius": h.radius,
        "diagnostics": h.diagnostics,
        "instances": frame.instances.len(),
        "meshes": frame.meshes.len(),
    });
    for (key, value) in &h.extra {
        out[key] = value.clone();
    }
    out.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_scene_wire::{
        decode, encode, encode_textured, encode_with_materials, Header, Instance, Texture,
        MATERIAL_MAGIC,
    };
    use std::collections::BTreeMap;

    #[test]
    fn a_frame_maps_to_renderer_instances_and_a_summary() {
        let wall: Vec<f32> = vec![0.5; 30];
        let bytes = encode(
            Header {
                origin_mm: [1000.0, 2000.0],
                radius: 4.0,
                extra: serde_json::Map::from_iter([("modelDecodes".into(), 2.into())]),
                ..Header::default()
            },
            [("wall", wall.as_slice())],
            &[Instance {
                mesh: 0,
                transparent: true,
                matrix: [1.0; 16],
                normal_matrix: [0.0; 9],
                color: [0.1, 0.2, 0.3, 0.4],
            }],
        )
        .unwrap();
        let frame = decode(&bytes).unwrap();
        let mapped = instances(&frame);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].mesh, "wall");
        assert!(mapped[0].transparent);
        let summary: serde_json::Value = serde_json::from_str(&scene_summary(&frame)).unwrap();
        assert_eq!(summary["originMm"], serde_json::json!([1000.0, 2000.0]));
        assert_eq!(summary["modelDecodes"], 2);
        assert_eq!(summary["instances"], 1);
    }

    #[test]
    fn textured_frame_preserves_single_multi_and_untextured_meshes_in_draw_order() {
        let tri: Vec<f32> = vec![0.0; 30];
        let single_rgba = vec![
            255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
        ];
        let multi_rgba = vec![
            0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, // layer 0
            0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, // layer 1
        ];
        let coords_l0 = [0.5, 0.5, 0.0, 0.0, 0.0].repeat(3);
        let coords_l1 = [0.5, 0.5, 1.0, 0.0, 0.0].repeat(3);

        let mut textures = BTreeMap::new();
        textures.insert(
            "single".to_owned(),
            Texture {
                width: 2,
                height: 2,
                layers: 1,
                rgba: single_rgba.clone(),
                coordinates: coords_l0.clone(),
            },
        );
        textures.insert(
            "multi".to_owned(),
            Texture {
                width: 2,
                height: 2,
                layers: 2,
                rgba: multi_rgba.clone(),
                coordinates: coords_l1.clone(),
            },
        );

        let make_instance = |mesh: u32| Instance {
            mesh,
            transparent: false,
            matrix: [1.0; 16],
            normal_matrix: [1.0; 9],
            color: [1.0; 4],
        };

        for (order_indices, expected_names) in [
            (
                vec![0, 1, 2, 0],
                vec!["multi", "single", "untextured", "multi"],
            ),
            (vec![1, 0, 1], vec!["single", "multi", "single"]),
        ] {
            let wire_instances: Vec<Instance> =
                order_indices.into_iter().map(make_instance).collect();
            let bytes = encode_textured(
                Header::default(),
                [
                    ("multi", tri.as_slice()),
                    ("single", tri.as_slice()),
                    ("untextured", tri.as_slice()),
                ],
                &wire_instances,
                &textures,
            )
            .unwrap();
            let frame = decode(&bytes).unwrap();
            let mapped = instances(&frame);
            let names: Vec<&str> = mapped.iter().map(|p| p.mesh.as_str()).collect();
            assert_eq!(names, expected_names);
            assert_eq!(frame.textures["single"].layers, 1);
            assert_eq!(frame.textures["single"].rgba, single_rgba);
            assert_eq!(frame.textures["multi"].layers, 2);
            assert_eq!(frame.textures["multi"].rgba, multi_rgba);
            assert!(!frame.textures.contains_key("untextured"));
            let summary: serde_json::Value = serde_json::from_str(&scene_summary(&frame)).unwrap();
            assert_eq!(summary["meshes"], 3);
            assert_eq!(summary["instances"], expected_names.len());
        }
    }

    #[test]
    fn dsw3_frame_carries_pbr_materials_for_textured_and_untextured_meshes() {
        let tri: Vec<f32> = vec![0.0; 30];
        let chrome_mat = [245u8, 33, 0, 1, 0, 0, 0, 0].repeat(3);
        let emissive_mat = [0u8, 128, 0, 1, 255, 180, 64, 0].repeat(3);
        let rgba = vec![
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        ];
        let coords = [0.5, 0.5, 0.0, 0.0, 0.0].repeat(3);
        let textures = BTreeMap::from([(
            "textured_pbr".to_owned(),
            Texture {
                width: 2,
                height: 2,
                layers: 1,
                rgba,
                coordinates: coords,
            },
        )]);
        let materials = BTreeMap::from([
            ("textured_pbr".to_owned(), emissive_mat.clone()),
            ("untextured_chrome".to_owned(), chrome_mat.clone()),
        ]);
        let wire_instances = vec![
            Instance {
                mesh: 0,
                transparent: false,
                matrix: [1.0; 16],
                normal_matrix: [1.0; 9],
                color: [1.0; 4],
            },
            Instance {
                mesh: 1,
                transparent: false,
                matrix: [1.0; 16],
                normal_matrix: [1.0; 9],
                color: [1.0; 4],
            },
        ];
        let bytes = encode_with_materials(
            Header::default(),
            [
                ("textured_pbr", tri.as_slice()),
                ("untextured_chrome", tri.as_slice()),
            ],
            &wire_instances,
            &textures,
            &materials,
        )
        .unwrap();
        assert_eq!(&bytes[..4], &MATERIAL_MAGIC);
        let frame = decode(&bytes).unwrap();
        assert_eq!(frame.materials["untextured_chrome"], chrome_mat);
        assert_eq!(frame.materials["textured_pbr"], emissive_mat);
        assert!(frame.textures.contains_key("textured_pbr"));
        assert!(!frame.textures.contains_key("untextured_chrome"));
        let mapped = instances(&frame);
        assert_eq!(mapped.len(), 2);
        assert_eq!(mapped[0].mesh, "textured_pbr");
        assert_eq!(mapped[1].mesh, "untextured_chrome");
    }

    #[test]
    fn resident_omitted_frame_and_surface_finish_round_trip_with_fail_closed_validation() {
        use domowik_scene_wire::{
            encode_frame, EncodeOptions, SurfaceFinish, SurfaceFinishPattern,
        };
        use std::collections::BTreeSet;

        let tri: Vec<f32> = vec![0.0; 30];
        let floor_finish = SurfaceFinish {
            pattern: SurfaceFinishPattern::WoodPlank,
            module_m: [0.18, 1.2],
            grout_m: 0.002,
            grout_color: [0.22, 0.16, 0.11],
            secondary_color: None,
            rotation_rad: 0.0,
            roughness: 0.45,
            seed: 7,
            floor_top_only: true,
            uv_origin: [0.0, 0.0, 0.0],
            uv_u_axis: [1.0, 0.0, 0.0],
            uv_v_axis: [0.0, 0.0, -1.0],
        };
        let finishes = BTreeMap::from([(
            "geometry:finish:floor:l0:z0".to_owned(),
            floor_finish.clone(),
        )]);
        let resident = BTreeSet::from(["sha256:sofa".to_owned()]);
        let wire_instances = vec![
            Instance {
                mesh: 0,
                transparent: false,
                matrix: [1.0; 16],
                normal_matrix: [1.0; 9],
                color: [0.65, 0.48, 0.32, 1.0],
            },
            Instance {
                mesh: 1,
                transparent: false,
                matrix: [1.0; 16],
                normal_matrix: [1.0; 9],
                color: [1.0; 4],
            },
        ];
        let bytes = encode_frame(
            Header::default(),
            [
                ("geometry:finish:floor:l0:z0", tri.as_slice()),
                ("sha256:sofa", tri.as_slice()),
            ],
            &wire_instances,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &EncodeOptions {
                resident_meshes: Some(&resident),
                finishes: Some(&finishes),
            },
        )
        .unwrap();
        let frame = decode(&bytes).unwrap();
        assert_eq!(
            frame.finishes.get("geometry:finish:floor:l0:z0"),
            Some(&floor_finish)
        );
        assert!(frame.resident_meshes.contains("sha256:sofa"));
        let incoming: Vec<&str> = frame.incoming_meshes().map(|(k, _)| k).collect();
        assert_eq!(incoming, vec!["geometry:finish:floor:l0:z0"]);
        // Fail-closed validation catches missing resident mesh (e.g. after WebGPU reset).
        let empty_resident = BTreeSet::new();
        assert!(frame.validate_resident_keys(&resident).is_ok());
        assert_eq!(
            frame.validate_resident_keys(&empty_resident).unwrap_err(),
            vec!["sha256:sofa".to_owned()]
        );
        let mapped = instances(&frame);
        assert_eq!(mapped.len(), 2);
        assert_eq!(mapped[0].mesh, "geometry:finish:floor:l0:z0");
        assert_eq!(mapped[1].mesh, "sha256:sofa");
    }
}
