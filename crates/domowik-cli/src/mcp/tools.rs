//! Accuracy-tiered MCP tool catalog (10 tools) and dispatcher for local `.domo`
//! floor plans.
//!
//! Design split:
//! - Read-only inspection & visual feedback (`plan_inspect`, `plan_clearance`, `plan_render_png`)
//!   are strictly read-only so MCP clients can auto-approve inspect/review loops.
//! - High-precision, high-frequency structural and placement tools (`wall_edit`,
//!   `furniture_edit`, `plan_place_room`) carry dedicated typed schemas.
//! - Bulk drafting and secondary visually-iterated edits (openings, rooms,
//!   levels, stairs, window sills, colors) go through atomic `plan_edit`, with
//!   full field tables offloaded to `domowik://guide/commands` (0 upfront tokens).
//! - Destructive/file-level actions (`plan_new`, `plan_undo`, `plan_export`) are
//!   separated with explicit `destructiveHint: true` annotations.

use crate::mcp::McpConfig;
use crate::{appearance, check, png, CliError, Plan};
use domowik_commands::edit::{self, RoomPlacementTarget};
use domowik_commands::mcp::{
    execute_batch_command, execute_plan_clearance, parse_asset_role, parse_side, parse_wall_end,
    plan_clearance_tool_properties, BatchCommand, CallToolResult, CheckPlacementArgs,
    PlanClearanceArgs, Tool, ToolAnnotations,
};
use domowik_commands::{levels, refs, CommandError};
use domowik_container::{read_package, AssetRoot};
use domowik_document::operation::Operation;
use domowik_edit::room_placement::{
    parse_room_fragment_json, PlacementAnchor, WallAlign, MAX_FRAGMENT_JSON_BYTES,
};
use domowik_format::appearance::{self as fmt_appearance, RgbColor};
use domowik_format::layout::AssetAttachment;
use domowik_format::{
    AssetDigest, AssetInstance, AssetSource, AutoCount, BaseStyle, DetailLevel, Document,
    DoorMechanism, Entity, FrontStyle, HandleStyle, InstanceTransform, ParametricAsset, Point,
    Side, COORD_BOUND_MM, DISPLAY_STRING_CAP_BYTES,
};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::Path;
use uuid::Uuid;

/// Protocol-level dispatch errors (mapped to JSON-RPC `-32602`).
#[derive(Debug)]
pub enum DispatchError {
    UnknownTool(String),
    InvalidArguments(String),
}

fn path_prop() -> Value {
    json!({
        "type": "string",
        "description": "Path to .domo plan (optional when started with --plan)."
    })
}

fn schema_with_path(has_default_plan: bool, extra_props: Value, extra_required: &[&str]) -> Value {
    let mut props = Map::new();
    props.insert("path".to_owned(), path_prop());
    if let Value::Object(map) = extra_props {
        for (k, v) in map {
            props.insert(k, v);
        }
    }
    let mut required: Vec<Value> = Vec::new();
    if !has_default_plan {
        required.push(json!("path"));
    }
    for &field in extra_required {
        required.push(json!(field));
    }
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false
    })
}

fn point_schema(description: &str) -> Value {
    json!({
        "type": "array",
        "items": { "type": "number" },
        "minItems": 2,
        "maxItems": 2,
        "description": description
    })
}

fn auto_count_schema(description: &str, min: u8, max: u8) -> Value {
    json!({
        "description": description,
        "oneOf": [
            { "type": "string", "const": "auto" },
            { "type": "integer", "minimum": min, "maximum": max }
        ]
    })
}

fn furniture_edit_properties() -> Value {
    let mut props = Map::new();
    let part_a = json!({
        "action": { "type": "string", "enum": ["types", "place", "place_parametric", "update_parametric", "replace", "move", "attach", "remove"] },
        "instance": { "type": "string", "description": "Instance UUID, 6-hex short ID, or unique name (for `update_parametric`, `replace`, `move`, `attach`, `remove`)." },
        "archetype": { "type": "string", "description": "Parametric archetype ID (19 families: wardrobe, sideboard, dresser, nightstand, bookcase, cube-shelf, table, desk, bed, sofa, chair, bench, stool, ottoman, rug, curtain, wall-decor, light-switch, receptacle)." },
        "preset": { "type": "string", "description": "Optional parametric preset ID (run action:'types' to list presets)." },
        "spec": { "type": "object", "description": "Optional full ParametricAsset JSON spec (for `place_parametric`, `update_parametric`, or `replace`)." },
        "width_mm": { "type": "number", "description": "Parametric overall width in mm." },
        "depth_mm": { "type": "number", "description": "Parametric overall depth in mm." },
        "height_mm": { "type": "number", "description": "Parametric overall height in mm." },
        "doors": auto_count_schema("Wardrobe door count: 'auto' or integer 1..=6.", 1, 6),
        "door_mechanism": { "type": "string", "enum": ["hinged", "sliding"], "description": "Wardrobe door mechanism." },
        "bays": auto_count_schema("Sideboard/bookcase bay count: 'auto' or integer 1..=5.", 1, 5),
        "layout": { "type": "string", "enum": ["doors", "centerOpen", "drawersAndDoors"], "description": "Sideboard bay layout." },
        "rows": auto_count_schema("Dresser/cube-shelf row count: 'auto' or integer 1..=6.", 1, 6),
        "columns": auto_count_schema("Dresser/cube-shelf column count: 'auto' or integer 1..=6.", 1, 6),
        "drawers": auto_count_schema("Nightstand drawer count: 'auto' or integer 1..=3.", 1, 3),
        "open_shelf": { "type": "boolean", "description": "Nightstand top open shelf toggle." },
        "shelves": auto_count_schema("Bookcase shelf count: 'auto' or integer 2..=8.", 2, 8),
        "back_panel": { "type": "boolean", "description": "Bookcase/cube-shelf back panel toggle." },
        "decor": { "type": "boolean", "description": "Bookcase decorative books toggle." },
        "front_style": { "type": "string", "enum": ["shaker", "flat", "louvered"], "description": "Door/drawer front style." },
        "handle_style": { "type": "string", "enum": ["bar", "knob", "recessed", "none"], "description": "Hardware handle style." },
        "base_style": { "type": "string", "enum": ["plinth", "legs", "floor"], "description": "Cabinet base style." },
        "bottom_drawers": { "type": "integer", "minimum": 0, "maximum": 3, "description": "Number of wardrobe bottom drawers." },
        "detail": { "type": "string", "enum": ["simple", "standard", "detailed"], "description": "Parametric geometry detail level." }
    });
    let part_c = json!({
        "shape": { "type": "string", "enum": ["rectangular", "round"], "description": "Footprint or frame shape (table, ottoman, rug, wall-decor)." },
        "leg_style": { "type": "string", "enum": ["tapered", "straight", "pedestal", "trestle"], "description": "Table leg style." },
        "lower_shelf": { "type": "boolean", "description": "Table lower shelf toggle." },
        "desk_style": { "type": "string", "enum": ["straight", "standing", "lReturn"], "description": "Desk configuration." },
        "handing": { "type": "string", "enum": ["left", "right"], "description": "L-return desk handedness." },
        "pedestal_drawers": { "type": "boolean", "description": "Desk under-top drawer pedestal toggle." },
        "bed_style": { "type": "string", "enum": ["standard", "daybed", "bunk"], "description": "Bed structural style." },
        "headboard": { "type": "string", "enum": ["panel", "slatted", "upholstered", "none"], "description": "Bed headboard style." },
        "storage_drawers": { "type": "boolean", "description": "Under-bed storage drawers toggle." },
        "seats": auto_count_schema("Sofa seat cushion count: 'auto' or integer 1..=5.", 1, 5),
        "chaise": { "type": "string", "enum": ["none", "left", "right"], "description": "Sofa sectional chaise side." },
        "arm_style": { "type": "string", "enum": ["track", "rolled", "armless"], "description": "Sofa armrest profile." },
        "chair_style": { "type": "string", "enum": ["dining", "slatBack", "upholstered", "armchair", "lounge", "bar", "task"], "description": "Chair style." },
        "bench_style": { "type": "string", "enum": ["plain", "upholstered", "backrest"], "description": "Bench style." },
        "stool_style": { "type": "string", "enum": ["wood", "counter", "footstool"], "description": "Stool style." },
        "tufted": { "type": "boolean", "description": "Ottoman tufted top toggle." },
        "border": { "type": "boolean", "description": "Area rug border toggle." },
        "panels": { "type": "string", "enum": ["double", "single"], "description": "Curtain panel grouping." },
        "wall_decor_style": { "type": "string", "enum": ["framedArt", "mirror"], "description": "Wall decor style." },
        "switch_style": { "type": "string", "enum": ["decora", "toggle", "euRocker", "dimmer"], "description": "Light switch actuator style." },
        "receptacle_style": { "type": "string", "enum": ["duplexNa", "gfciNa", "schukoEu", "usbNa"], "description": "Receptacle standard/preset style." },
        "gangs": auto_count_schema("Wall plate gang count: 'auto' or integer 1..=4 (light-switch, receptacle).", 1, 4)
    });
    let part_b = json!({
        "sizing": { "type": "string", "enum": ["keep_current", "use_model_size", "fit_within_current", "keepCurrent", "useModelSize", "fitWithinCurrent"], "description": "Sizing mode when replacing with a 3D model." },
        "rotation_delta_deg": { "type": "number", "description": "Optional rotation adjustment in degrees for `replace`." },
        "digest": { "type": "string", "description": "Embedded asset digest `sha256:...` (for `place` or `replace`)." },
        "model_path": { "type": "string", "description": "Local .glb/.usdz/.usd/.obj/.zip model file to import and place or replace with." },
        "position_mm": point_schema("Plan [x, y] in mm (required for `place`/`place_parametric`, optional for `move`)."),
        "footprint_mm": point_schema("Optional [width, depth] footprint override in mm (for `place`)."),
        "rotation_deg": { "type": "number", "description": "CCW rotation in degrees (default 0 on `place`/`place_parametric`)." },
        "scale": { "type": "number", "description": "Positive uniform scale factor (model instances only; default 1.0 on `place`)." },
        "name": { "type": ["string", "null"], "description": "Display name (null clears on `move`)." },
        "role": { "type": "string", "description": "Role: furniture, rug, switch, receptacle, lamp-ceiling/wall/floor/table, radiator, thermostat, curtain, decor." },
        "level": { "type": "string", "description": "Target level name for `place`/`place_parametric`." },
        "mount": { "type": "string", "enum": ["floor", "floor_surface", "wall", "ceiling", "none"], "description": "Attachment kind for `attach`." },
        "wall": { "type": "string", "description": "Host wall ref (point/short ID/UUID) for `mount:'wall'`." },
        "u": { "type": "number", "description": "Fractional position 0..1 along host wall (for `mount:'wall'`)." },
        "offset_mm": { "type": "number", "description": "Distance in mm from host wall start (for `mount:'wall'`)." },
        "side": { "type": "string", "enum": ["left", "right"], "description": "Host wall face (default 'left')." },
        "elevation_mm": { "type": "number", "description": "Height above floor in mm (for `mount:'wall'`, default 0)." },
        "inset_mm": { "type": "number", "description": "Recess into wall in mm (for `mount:'wall'`, default 0)." },
        "thickness_mm": { "type": "number", "description": "Thickness in mm (for `mount:'floor_surface'`, default 10)." },
        "drop_mm": { "type": "number", "description": "Drop below ceiling in mm (for `mount:'ceiling'`, default 0)." },
        "ceiling_height_mm": { "type": "number", "description": "Optional ceiling height override (for `mount:'ceiling'`)." }
    });
    if let Value::Object(m) = part_a {
        props.extend(m);
    }
    if let Value::Object(m) = part_b {
        props.extend(m);
    }
    if let Value::Object(m) = part_c {
        props.extend(m);
    }
    Value::Object(props)
}

/// Returns the compact 10-tool catalog advertised by `tools/list`.
pub fn list_tools(has_default_plan: bool) -> Vec<Tool> {
    vec![
        Tool {
            name: "plan_inspect".to_owned(),
            description: "Read-only JSON inspection: `info` (levels, walls, openings, rooms, stairs), `check` (drafting diagnostics + fix candidates), `validate` (format check), `colors` (wall/door/asset palette), or `furniture` (placed furniture/appliances + embedded asset digests)."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                json!({
                    "kind": {
                        "type": "string",
                        "enum": ["info", "check", "validate", "colors", "furniture"],
                        "description": "Report kind (default 'info')."
                    },
                    "level": {
                        "type": "string",
                        "description": "Optional level filter (for `check` or `furniture`)."
                    }
                }),
                &[],
            ),
            annotations: Some(ToolAnnotations::read_only()),
        },
        Tool {
            name: "plan_clearance".to_owned(),
            description: "Read-only deterministic 2D/2.5D spatial clearance and candidate fit check over walls, hinged door swings, and walking-height furniture. Supports level-wide report (default), single placed asset (`asset_id`/`asset_ref`), or hypothetical candidate (`check_placement`) without mutating the plan. Always returns measurement provenance, threshold, summary, and exact witness coordinates."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                plan_clearance_tool_properties(),
                &[],
            ),
            annotations: Some(ToolAnnotations::read_only()),
        },
        Tool {
            name: "plan_render_png".to_owned(),
            description: "Read-only in-memory PNG render returned inline for visual review. Review mode (default true) labels wall numbers, short IDs, lengths, opening widths, and a 1 m scale bar."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                json!({
                    "level": { "type": "string", "description": "Level name (default first level)." },
                    "review": { "type": "boolean", "description": "Include review labels and scale bar (default true)." },
                    "scale": { "type": "number", "description": "Pixels per mm (default 0.1)." },
                    "view": { "type": "string", "enum": ["architecture", "furnished", "kitchen", "overhead", "detailed", "custom"], "description": "Optional height-aware 2D visibility preset." },
                    "labels": { "type": "string", "enum": ["auto", "all", "none"], "description": "Optional label placement mode (auto = collision-free)." }
                }),
                &[],
            ),
            annotations: Some(ToolAnnotations::read_only()),
        },
        Tool {
            name: "wall_edit".to_owned(),
            description: "High-precision wall editor along centre lines (mm). `add` auto-joins corners and splits crossed walls; `set` moves endpoints (joined walls follow) or changes thickness/height; `remove` cascades hosted openings; `reverse` flips direction keeping openings in place; `detach` unjoins an endpoint."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                json!({
                    "action": { "type": "string", "enum": ["add", "set", "remove", "reverse", "detach"] },
                    "wall": { "type": "string", "description": "Wall ref: point 'X,Y', 6-hex short ID, or UUID (required except `add`)." },
                    "start_mm": point_schema("Start [x, y] in mm (required for `add`, optional for `set`)."),
                    "end_mm": point_schema("End [x, y] in mm (required for `add`, optional for `set`)."),
                    "thickness_mm": { "type": "number", "description": "Wall thickness in mm (default 120 on `add`)." },
                    "height_mm": { "type": "number", "description": "Optional explicit wall height in mm." },
                    "level": { "type": "string", "description": "Target level name for `add`." },
                    "end": { "type": "string", "enum": ["start", "end"], "description": "Endpoint to unjoin for `detach`." }
                }),
                &["action"],
            ),
            annotations: Some(ToolAnnotations::destructive()),
        },
        Tool {
            name: "furniture_edit".to_owned(),
            description: "Discover parametric furniture (`types`), place/customize parametric items (`place_parametric`, `update_parametric`), place 3D models (`place`), replace sources atomically (`replace`), move/rotate/scale (`move`), mount (`attach`), or remove (`remove`). Use `plan_inspect(kind:'furniture')` to list placed instances, parametric specs, and embedded model digests."
                .to_owned(),
            input_schema: schema_with_path(has_default_plan, furniture_edit_properties(), &["action"]),
            annotations: Some(ToolAnnotations::destructive()),
        },
        Tool {
            name: "plan_edit".to_owned(),
            description: "Apply 1 or more tagged commands atomically (levels, walls, openings, window sills, rooms, stairs, colors, within-batch undo/redo). When `stop_on_error` is true (default), any failure leaves the .domo untouched. Read `domowik://guide/commands` for the full field table."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                json!({
                    "commands": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Tagged camelCase commands, e.g. {\"type\":\"wall.add\",\"startMm\":[0,0],\"endMm\":[4000,0],\"thicknessMm\":200}, {\"type\":\"opening.add\",\"wall\":\"2000,0\",\"kind\":\"door\",\"widthMm\":900}, {\"type\":\"room.add\",\"seedMm\":[2000,1500],\"name\":\"Living\"}.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "type": {
                                    "type": "string",
                                    "enum": [
                                        "level.add", "level.set", "level.order", "level.remove",
                                        "wall.add", "wall.set", "wall.remove", "wall.reverse", "wall.detach",
                                        "opening.add", "opening.set", "opening.remove", "window_sill.set",
                                        "room.add", "room.set", "room.remove",
                                        "stair.add", "stair.from_room", "stair.set", "stair.remove",
                                        "construction.add_bulkhead",
                                        "color.wall", "color.room", "color.door", "color.asset",
                                        "undo", "redo"
                                    ]
                                }
                            },
                            "required": ["type"]
                        }
                    },
                    "stop_on_error": {
                        "type": "boolean",
                        "description": "Abort atomically without saving if any step fails (default true)."
                    }
                }),
                &["commands"],
            ),
            annotations: Some(ToolAnnotations::destructive()),
        },
        Tool {
            name: "plan_place_room".to_owned(),
            description: "Place a RoomFragment (.domo-room.json) atomically via free pose, wall-face snap (`attach_wall`), or door-to-door snap (`attach_opening`). Supports `dry_run: true` preview."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                json!({
                    "fragment_path": { "type": "string", "description": "Path to .domo-room.json (mutually exclusive with `fragment`)." },
                    "fragment": { "type": "object", "description": "Inline RoomFragment JSON (schemaVersion: 1|2|3, verticesMm, walls, openings using nearJambMm)." },
                    "level": { "type": "string", "description": "Target level name (required on multi-level plans)." },
                    "x_mm": { "type": "number" },
                    "y_mm": { "type": "number" },
                    "rotate_deg": { "type": "number" },
                    "anchor": { "type": "string", "enum": ["bbox-center", "origin"] },
                    "attach_wall": { "type": "string", "description": "Host wall ref to snap flush to." },
                    "fragment_wall_index": { "type": "integer", "minimum": 0 },
                    "align": { "type": "string", "enum": ["start", "center", "end"] },
                    "slide_mm": { "type": "number" },
                    "attach_opening": { "type": "string", "description": "Host opening ref for door-to-door snap." },
                    "fragment_opening_index": { "type": "integer", "minimum": 0 },
                    "host_side": { "type": "string", "enum": ["left", "right"] },
                    "dry_run": { "type": "boolean", "description": "Validate and preview without saving (default false)." },
                    "prefer_parametric": { "type": "boolean", "description": "Convert recognized first-party catalogId items to parametric furniture at exact measured dimensions (default false)." }
                }),
                &[],
            ),
            annotations: Some(ToolAnnotations::additive()),
        },
        Tool {
            name: "plan_new".to_owned(),
            description: "Create a new empty .domo floor plan with one 'Level 1' ground level."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                json!({
                    "force": { "type": "boolean", "description": "Overwrite existing file at path (default false)." }
                }),
                &[],
            ),
            annotations: Some(ToolAnnotations::destructive()),
        },
        Tool {
            name: "plan_undo".to_owned(),
            description: "Append a compensating batch undoing the latest persisted batch in the plan log (calling twice undoes then redoes)."
                .to_owned(),
            input_schema: schema_with_path(has_default_plan, json!({}), &[]),
            annotations: Some(ToolAnnotations::destructive()),
        },
        Tool {
            name: "plan_export".to_owned(),
            description: "Export a plan to disk as `svg`, `png`, or `usdz` (3D). Refuses to overwrite the source .domo file."
                .to_owned(),
            input_schema: schema_with_path(
                has_default_plan,
                json!({
                    "format": { "type": "string", "enum": ["svg", "png", "usdz"] },
                    "out_path": { "type": "string", "description": "Destination file path." },
                    "level": { "type": "string", "description": "Level name (svg/png)." },
                    "review": { "type": "boolean", "description": "Review overlay (png only, default false)." },
                    "scale": { "type": "number", "description": "Pixels per mm (png only, default 0.1)." },
                    "view": { "type": "string", "enum": ["architecture", "furnished", "kitchen", "overhead", "detailed", "custom"], "description": "Optional height-aware 2D visibility preset (svg/png)." },
                    "labels": { "type": "string", "enum": ["auto", "all", "none"], "description": "Optional label placement mode (svg/png)." }
                }),
                &["format", "out_path"],
            ),
            annotations: Some(ToolAnnotations::destructive_idempotent()),
        },
    ]
}

// ------------------------------------------------------------------ Dispatch

fn parse_args<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T, DispatchError> {
    serde_json::from_value(args)
        .map_err(|e| DispatchError::InvalidArguments(format!("invalid tool arguments: {e}")))
}

fn cli_err_result(err: CliError) -> CallToolResult {
    CallToolResult::error(err.message())
}

fn warnings_list(plan: &Plan) -> Vec<String> {
    domowik_document::warnings::validation_warnings(plan.document())
        .into_iter()
        .map(|w| w.to_string())
        .collect()
}

fn with_warnings(mut payload: Value, plan: &Plan) -> CallToolResult {
    let warnings = warnings_list(plan);
    if !warnings.is_empty() {
        if let Value::Object(ref mut map) = payload {
            map.insert("warnings".to_owned(), json!(warnings));
        }
    }
    CallToolResult::json(&payload)
}

fn open_plan(path: &Path) -> std::result::Result<Plan, CallToolResult> {
    Plan::open(path).map_err(|e| CallToolResult::error(e.to_string()))
}

fn save_plan(plan: &mut Plan) -> std::result::Result<(), CallToolResult> {
    plan.save()
        .map_err(|e| CallToolResult::error(e.to_string()))
}

fn resolve_plan_path(
    config: &McpConfig,
    path: Option<&str>,
) -> std::result::Result<std::path::PathBuf, CallToolResult> {
    config.resolve_path(path, true).map_err(cli_err_result)
}

fn resolve_explicit_path(
    config: &McpConfig,
    path: &str,
) -> std::result::Result<std::path::PathBuf, CallToolResult> {
    config
        .resolve_path(Some(path), false)
        .map_err(cli_err_result)
}

fn deserialize_nullable_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

/// Dispatches an MCP `tools/call` invocation.
pub fn dispatch(
    config: &McpConfig,
    name: &str,
    args: Value,
) -> Result<CallToolResult, DispatchError> {
    if let Some(Value::Null) = args.get("path") {
        return Err(DispatchError::InvalidArguments(
            "`path` must be a string, not null (omit `path` to use --plan)".to_owned(),
        ));
    }
    match name {
        "plan_inspect" => tool_plan_inspect(config, args),
        "plan_clearance" => tool_plan_clearance(config, args),
        "plan_render_png" => tool_plan_render_png(config, args),
        "wall_edit" => tool_wall_edit(config, args),
        "furniture_edit" => tool_furniture_edit(config, args),
        "plan_edit" => tool_plan_edit(config, args),
        "plan_place_room" => tool_plan_place_room(config, args),
        "plan_new" => tool_plan_new(config, args),
        "plan_undo" => tool_plan_undo(config, args),
        "plan_export" => tool_plan_export(config, args),
        other => Err(DispatchError::UnknownTool(other.to_owned())),
    }
}

// ------------------------------------------------------------ plan_clearance

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalPlanClearanceArgs {
    path: Option<String>,
    level: Option<String>,
    asset_id: Option<String>,
    asset_ref: Option<String>,
    min_walkway_mm: Option<f64>,
    check_placement: Option<CheckPlacementArgs>,
}

fn tool_plan_clearance(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: LocalPlanClearanceArgs = parse_args(args)?;
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let plan = match open_plan(&path) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let shared_args = PlanClearanceArgs {
        level: a.level,
        asset_id: a.asset_id,
        asset_ref: a.asset_ref,
        min_walkway_mm: a.min_walkway_mm,
        check_placement: a.check_placement,
    };
    match execute_plan_clearance(plan.document(), &shared_args, &path.display().to_string()) {
        Ok(report) => Ok(CallToolResult::json(&report)),
        Err(err) => Ok(CallToolResult::command_error(&err)),
    }
}

// ------------------------------------------------------------ plan_inspect

fn default_inspect_kind() -> String {
    "info".to_owned()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanInspectArgs {
    path: Option<String>,
    #[serde(default = "default_inspect_kind")]
    kind: String,
    level: Option<String>,
}

fn tool_plan_inspect(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: PlanInspectArgs = parse_args(args)?;
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    match a.kind.as_str() {
        "info" => match crate::cmd_info_json(&path) {
            Ok(s) => Ok(CallToolResult::text(s)),
            Err(e) => Ok(cli_err_result(e)),
        },
        "check" => match check::cmd_check(&path, a.level.as_deref(), true, false) {
            Ok(s) => Ok(CallToolResult::text(s)),
            Err(e) => Ok(cli_err_result(e)),
        },
        "validate" => match crate::cmd_validate_json(&path) {
            Ok(s) => Ok(CallToolResult::text(s)),
            Err(CliError::Report(s)) => Ok(CallToolResult {
                content: vec![domowik_commands::mcp::ContentBlock::Text { text: s }],
                is_error: Some(true),
            }),
            Err(e) => Ok(cli_err_result(e)),
        },
        "colors" => match appearance::list(&path) {
            Ok(s) => Ok(CallToolResult::text(s)),
            Err(e) => Ok(cli_err_result(e)),
        },
        "furniture" => {
            let plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let doc = plan.document();
            let level_filter = match a.level.as_deref() {
                Some(lvl) => match crate::resolve_level(doc, Some(lvl), &path) {
                    Ok(id) => Some(id),
                    Err(e) => return Ok(cli_err_result(e)),
                },
                None => None,
            };
            let mut dim_cache = std::collections::HashMap::new();
            let instances: Vec<Value> = doc
                .asset_instances
                .iter()
                .filter(|inst| level_filter.is_none_or(|id| inst.level_id == id))
                .map(|inst| {
                    let level_name = doc.level(inst.level_id).map(|l| l.name.as_str());
                    let (pos_mm, rot_deg, footprint_mm, height_mm) =
                        png::resolved_asset_2d_pose_cached(doc, inst, &plan.assets, &mut dim_cache);
                    let source_kind = match &inst.source {
                        AssetSource::Parametric { .. } => "parametric",
                        AssetSource::Model { .. } => "model",
                        AssetSource::Placeholder => "placeholder",
                    };
                    json!({
                        "id": inst.id,
                        "shortId": refs::short_id(inst.id),
                        "name": inst.display_name,
                        "levelId": inst.level_id,
                        "level": level_name,
                        "sourceKind": source_kind,
                        "digest": inst.model_digest(),
                        "parametric": inst.parametric(),
                        "resolved": inst.parametric().map(|s| s.resolved_summary()),
                        "translationMm": pos_mm,
                        "rotationDeg": rot_deg,
                        "footprintMm": footprint_mm,
                        "heightMm": height_mm,
                        "scaleUniform": inst.transform.scale_uniform,
                        "attachment": inst.attachment,
                        "role": inst.role,
                    })
                })
                .collect();
            let embedded_assets: Vec<Value> = plan
                .assets
                .iter()
                .filter_map(|(digest, bytes)| {
                    let dims = *dim_cache.entry(digest.clone()).or_insert_with(|| {
                        domowik_models::dimensions(bytes)
                            .ok()
                            .map(|d| d.dimensions_mm)
                    });
                    // Only list valid 3D model blobs as placeable furniture assets
                    // (skipping background scan PNGs or undecodable blobs).
                    let dims = dims?;
                    Some(json!({
                        "digest": digest,
                        "bytes": bytes.len(),
                        "dimensionsMm": dims,
                        "descriptor": plan.descriptors().get(digest),
                    }))
                })
                .collect();
            Ok(CallToolResult::json(&json!({
                "instances": instances,
                "embeddedAssets": embedded_assets,
                "parametricArchetypes": domowik_format::parametric_archetypes(),
            })))
        }
        other => Err(DispatchError::InvalidArguments(format!(
            "unknown inspect kind {other:?}; expected info, check, validate, colors, or furniture"
        ))),
    }
}

// ------------------------------------------------------------ plan_render_png

fn default_true() -> bool {
    true
}

fn default_png_scale() -> f64 {
    0.1
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanRenderPngArgs {
    path: Option<String>,
    level: Option<String>,
    #[serde(default = "default_true")]
    review: bool,
    #[serde(default = "default_png_scale")]
    scale: f64,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    labels: Option<String>,
}

fn parse_mcp_view_options(
    view: Option<&str>,
    labels: Option<&str>,
) -> Result<crate::view_preset::ExportViewOptions, DispatchError> {
    let preset = match view {
        Some(raw) => Some(
            crate::view_preset::PlanViewPreset::parse(raw).ok_or_else(|| {
                DispatchError::InvalidArguments(format!(
                    "unknown view preset {raw:?}; expected architecture, furnished, kitchen, overhead, detailed, or custom"
                ))
            })?,
        ),
        None => None,
    };
    let label_mode = match labels {
        Some(raw) => Some(crate::view_preset::LabelMode::parse(raw).ok_or_else(|| {
            DispatchError::InvalidArguments(format!(
                "unknown label mode {raw:?}; expected auto, all, or none"
            ))
        })?),
        None => None,
    };
    Ok(crate::view_preset::ExportViewOptions {
        preset,
        labels: label_mode,
        custom_range: None,
    })
}

fn tool_plan_render_png(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: PlanRenderPngArgs = parse_args(args)?;
    let options = parse_mcp_view_options(a.view.as_deref(), a.labels.as_deref())?;
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };

    let pkg = match read_package(&path) {
        Ok(p) => p,
        Err(e) => return Ok(CallToolResult::error(e.to_string())),
    };
    let projection = match pkg.project() {
        Ok(p) => p,
        Err(e) => return Ok(CallToolResult::error(e.to_string())),
    };
    let doc = &projection.document;
    let level_id = match crate::resolve_level(doc, a.level.as_deref(), &path) {
        Ok(id) => id,
        Err(e) => return Ok(cli_err_result(e)),
    };

    let raster =
        png::render_level_with_options(doc, level_id, a.scale, &pkg.assets, a.review, &options);
    let raster = match raster {
        Ok(r) => r,
        Err(e) => return Ok(cli_err_result(e)),
    };

    let level_name = doc
        .level(level_id)
        .map(|l| l.name.as_str())
        .unwrap_or("unknown");
    let summary = serde_json::to_string_pretty(&json!({
        "level": level_name,
        "widthPx": raster.width,
        "heightPx": raster.height,
        "scalePxPerMm": raster.scale,
        "review": a.review,
        "bytes": raster.png.len(),
        "labelWarnings": raster.label_warnings.iter().map(|w| w.to_string()).collect::<Vec<_>>(),
        "constructionDiagnostics": raster.construction_diagnostics,
    }))
    .unwrap_or_else(|_| "Rendered PNG.".to_owned());

    Ok(CallToolResult::image_with_summary(&raster.png, summary))
}

// ------------------------------------------------------------ wall_edit

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WallEditArgs {
    path: Option<String>,
    action: String,
    wall: Option<String>,
    start_mm: Option<[f64; 2]>,
    end_mm: Option<[f64; 2]>,
    thickness_mm: Option<f64>,
    height_mm: Option<f64>,
    level: Option<String>,
    end: Option<String>,
}

fn tool_wall_edit(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: WallEditArgs = parse_args(args)?;
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let label = crate::label(&path);
    match a.action.as_str() {
        "add" => {
            let (Some(start), Some(end)) = (a.start_mm, a.end_mm) else {
                return Err(DispatchError::InvalidArguments(
                    "`wall_edit(action:'add')` requires `start_mm` and `end_mm`".to_owned(),
                ));
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let added = match edit::add_wall(
                &mut plan,
                Point::new(start[0], start[1]),
                Point::new(end[0], end[1]),
                a.thickness_mm.unwrap_or(edit::DEFAULT_WALL_THICKNESS_MM),
                a.height_mm,
                a.level.as_deref(),
                &label,
            ) {
                Ok(v) => v,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            Ok(with_warnings(json!(added), &plan))
        }
        "set" => {
            let Some(wall) = a.wall.as_deref() else {
                return Err(DispatchError::InvalidArguments(
                    "`wall_edit(action:'set')` requires `wall`".to_owned(),
                ));
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let updated = match edit::set_wall(
                &mut plan,
                wall,
                a.start_mm.map(|p| Point::new(p[0], p[1])),
                a.end_mm.map(|p| Point::new(p[0], p[1])),
                a.thickness_mm,
                a.height_mm,
                &label,
            ) {
                Ok(v) => v,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if updated.batch_id.is_some() {
                if let Err(r) = save_plan(&mut plan) {
                    return Ok(r);
                }
            }
            Ok(with_warnings(json!(updated), &plan))
        }
        "remove" => {
            let Some(wall) = a.wall.as_deref() else {
                return Err(DispatchError::InvalidArguments(
                    "`wall_edit(action:'remove')` requires `wall`".to_owned(),
                ));
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let removed = match edit::remove_wall(&mut plan, wall, &label) {
                Ok(v) => v,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            Ok(with_warnings(json!(removed), &plan))
        }
        "reverse" => {
            let Some(wall) = a.wall.as_deref() else {
                return Err(DispatchError::InvalidArguments(
                    "`wall_edit(action:'reverse')` requires `wall`".to_owned(),
                ));
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let reversed = match edit::reverse_wall(&mut plan, wall, &label) {
                Ok(v) => v,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            Ok(with_warnings(json!(reversed), &plan))
        }
        "detach" => {
            let (Some(wall), Some(end)) = (a.wall.as_deref(), a.end.as_deref()) else {
                return Err(DispatchError::InvalidArguments(
                    "`wall_edit(action:'detach')` requires `wall` and `end` ('start' or 'end')"
                        .to_owned(),
                ));
            };
            let is_end = match parse_wall_end(end) {
                Ok(v) => v,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let detached = match edit::detach(&mut plan, wall, is_end, &label) {
                Ok(v) => v,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            Ok(with_warnings(json!(detached), &plan))
        }
        other => Err(DispatchError::InvalidArguments(format!(
            "unknown wall_edit action {other:?}; expected add, set, remove, reverse, or detach"
        ))),
    }
}

// ------------------------------------------------------------ furniture_edit

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FurnitureEditArgs {
    path: Option<String>,
    action: String,
    instance: Option<String>,
    archetype: Option<String>,
    preset: Option<String>,
    spec: Option<Value>,
    width_mm: Option<f64>,
    depth_mm: Option<f64>,
    height_mm: Option<f64>,
    doors: Option<Value>,
    door_mechanism: Option<String>,
    bays: Option<Value>,
    layout: Option<String>,
    rows: Option<Value>,
    columns: Option<Value>,
    drawers: Option<Value>,
    open_shelf: Option<bool>,
    shelves: Option<Value>,
    back_panel: Option<bool>,
    decor: Option<bool>,
    front_style: Option<String>,
    handle_style: Option<String>,
    base_style: Option<String>,
    bottom_drawers: Option<u8>,
    detail: Option<String>,
    shape: Option<String>,
    leg_style: Option<String>,
    lower_shelf: Option<bool>,
    desk_style: Option<String>,
    handing: Option<String>,
    pedestal_drawers: Option<bool>,
    bed_style: Option<String>,
    headboard: Option<String>,
    storage_drawers: Option<bool>,
    seats: Option<Value>,
    chaise: Option<String>,
    arm_style: Option<String>,
    chair_style: Option<String>,
    bench_style: Option<String>,
    stool_style: Option<String>,
    tufted: Option<bool>,
    border: Option<bool>,
    panels: Option<String>,
    wall_decor_style: Option<String>,
    switch_style: Option<String>,
    receptacle_style: Option<String>,
    gangs: Option<Value>,
    sizing: Option<String>,
    rotation_delta_deg: Option<f64>,
    digest: Option<String>,
    model_path: Option<String>,
    position_mm: Option<[f64; 2]>,
    footprint_mm: Option<[f64; 2]>,
    rotation_deg: Option<f64>,
    scale: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    name: Option<Option<String>>,
    role: Option<String>,
    level: Option<String>,
    mount: Option<String>,
    wall: Option<String>,
    u: Option<f64>,
    offset_mm: Option<f64>,
    side: Option<String>,
    elevation_mm: Option<f64>,
    inset_mm: Option<f64>,
    thickness_mm: Option<f64>,
    drop_mm: Option<f64>,
    ceiling_height_mm: Option<f64>,
}

fn parse_mcp_auto_count(
    field: &str,
    raw: &Option<Value>,
) -> std::result::Result<Option<AutoCount>, CommandError> {
    match raw {
        None => Ok(None),
        Some(Value::String(s)) if s == "auto" => Ok(Some(AutoCount::Auto)),
        Some(Value::Number(n)) => {
            let v = n
                .as_u64()
                .and_then(|u| u8::try_from(u).ok())
                .ok_or_else(|| {
                    CommandError::usage(format!("`{field}` must be 'auto' or a positive integer"))
                })?;
            Ok(Some(AutoCount::Fixed(v)))
        }
        Some(_) => Err(CommandError::usage(format!(
            "`{field}` must be 'auto' or a positive integer"
        ))),
    }
}

fn parse_mcp_parametric_patch(
    a: &FurnitureEditArgs,
) -> std::result::Result<crate::furniture::ParametricPatch, CommandError> {
    let doors = parse_mcp_auto_count("doors", &a.doors)?;
    let bays = parse_mcp_auto_count("bays", &a.bays)?;
    let rows = parse_mcp_auto_count("rows", &a.rows)?;
    let columns = parse_mcp_auto_count("columns", &a.columns)?;
    let drawers = parse_mcp_auto_count("drawers", &a.drawers)?;
    let shelves = parse_mcp_auto_count("shelves", &a.shelves)?;
    let seats = parse_mcp_auto_count("seats", &a.seats)?;
    let gangs = parse_mcp_auto_count("gangs", &a.gangs)?;
    let layout = match a.layout.as_deref() {
        None => None,
        Some("doors") => Some(domowik_format::SideboardLayout::Doors),
        Some("centerOpen" | "center-open") => Some(domowik_format::SideboardLayout::CenterOpen),
        Some("drawersAndDoors" | "drawers-and-doors") => {
            Some(domowik_format::SideboardLayout::DrawersAndDoors)
        }
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown layout {other:?}; expected 'doors', 'centerOpen', or 'drawersAndDoors'"
            )))
        }
    };
    let door_mechanism = match a.door_mechanism.as_deref() {
        None => None,
        Some("hinged") => Some(DoorMechanism::Hinged),
        Some("sliding") => Some(DoorMechanism::Sliding),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown door_mechanism {other:?}; expected 'hinged' or 'sliding'"
            )))
        }
    };
    let front_style = match a.front_style.as_deref() {
        None => None,
        Some("shaker") => Some(FrontStyle::Shaker),
        Some("flat") => Some(FrontStyle::Flat),
        Some("louvered") => Some(FrontStyle::Louvered),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown front_style {other:?}; expected 'shaker', 'flat', or 'louvered'"
            )))
        }
    };
    let handle_style = match a.handle_style.as_deref() {
        None => None,
        Some("bar") => Some(HandleStyle::Bar),
        Some("knob") => Some(HandleStyle::Knob),
        Some("recessed") => Some(HandleStyle::Recessed),
        Some("none") => Some(HandleStyle::None),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown handle_style {other:?}; expected 'bar', 'knob', 'recessed', or 'none'"
            )))
        }
    };
    let base_style = match a.base_style.as_deref() {
        None => None,
        Some("plinth") => Some(BaseStyle::Plinth),
        Some("legs") => Some(BaseStyle::Legs),
        Some("floor") => Some(BaseStyle::Floor),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown base_style {other:?}; expected 'plinth', 'legs', or 'floor'"
            )))
        }
    };
    let detail = match a.detail.as_deref() {
        None => None,
        Some("simple") => Some(DetailLevel::Simple),
        Some("standard") => Some(DetailLevel::Standard),
        Some("detailed") => Some(DetailLevel::Detailed),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown detail {other:?}; expected 'simple', 'standard', or 'detailed'"
            )))
        }
    };
    let shape = match a.shape.as_deref() {
        None => None,
        Some("rectangular") => Some(domowik_format::FootprintShape::Rectangular),
        Some("round") => Some(domowik_format::FootprintShape::Round),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown shape {other:?}; expected 'rectangular' or 'round'"
            )))
        }
    };
    let leg_style = match a.leg_style.as_deref() {
        None => None,
        Some("tapered") => Some(domowik_format::TableLegStyle::Tapered),
        Some("straight") => Some(domowik_format::TableLegStyle::Straight),
        Some("pedestal") => Some(domowik_format::TableLegStyle::Pedestal),
        Some("trestle") => Some(domowik_format::TableLegStyle::Trestle),
        Some(other) => {
            return Err(CommandError::usage(format!(
            "unknown leg_style {other:?}; expected 'tapered', 'straight', 'pedestal', or 'trestle'"
        )))
        }
    };
    let desk_style = match a.desk_style.as_deref() {
        None => None,
        Some("straight") => Some(domowik_format::DeskStyle::Straight),
        Some("standing") => Some(domowik_format::DeskStyle::Standing),
        Some("lReturn" | "l-return") => Some(domowik_format::DeskStyle::LReturn),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown desk_style {other:?}; expected 'straight', 'standing', or 'lReturn'"
            )))
        }
    };
    let handing = match a.handing.as_deref() {
        None => None,
        Some("left") => Some(domowik_format::Handing::Left),
        Some("right") => Some(domowik_format::Handing::Right),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown handing {other:?}; expected 'left' or 'right'"
            )))
        }
    };
    let bed_style = match a.bed_style.as_deref() {
        None => None,
        Some("standard") => Some(domowik_format::BedStyle::Standard),
        Some("daybed") => Some(domowik_format::BedStyle::Daybed),
        Some("bunk") => Some(domowik_format::BedStyle::Bunk),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown bed_style {other:?}; expected 'standard', 'daybed', or 'bunk'"
            )))
        }
    };
    let headboard = match a.headboard.as_deref() {
        None => None,
        Some("panel") => Some(domowik_format::HeadboardStyle::Panel),
        Some("slatted") => Some(domowik_format::HeadboardStyle::Slatted),
        Some("upholstered") => Some(domowik_format::HeadboardStyle::Upholstered),
        Some("none") => Some(domowik_format::HeadboardStyle::None),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown headboard {other:?}; expected 'panel', 'slatted', 'upholstered', or 'none'"
            )))
        }
    };
    let chaise = match a.chaise.as_deref() {
        None => None,
        Some("none") => Some(domowik_format::ChaiseSide::None),
        Some("left") => Some(domowik_format::ChaiseSide::Left),
        Some("right") => Some(domowik_format::ChaiseSide::Right),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown chaise {other:?}; expected 'none', 'left', or 'right'"
            )))
        }
    };
    let arm_style = match a.arm_style.as_deref() {
        None => None,
        Some("track") => Some(domowik_format::SofaArmStyle::Track),
        Some("rolled") => Some(domowik_format::SofaArmStyle::Rolled),
        Some("armless") => Some(domowik_format::SofaArmStyle::Armless),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown arm_style {other:?}; expected 'track', 'rolled', or 'armless'"
            )))
        }
    };
    let chair_style = match a.chair_style.as_deref() {
        None => None,
        Some("dining") => Some(domowik_format::ChairStyle::Dining),
        Some("slatBack" | "slat-back") => Some(domowik_format::ChairStyle::SlatBack),
        Some("upholstered") => Some(domowik_format::ChairStyle::Upholstered),
        Some("armchair") => Some(domowik_format::ChairStyle::Armchair),
        Some("lounge") => Some(domowik_format::ChairStyle::Lounge),
        Some("bar") => Some(domowik_format::ChairStyle::Bar),
        Some("task") => Some(domowik_format::ChairStyle::Task),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown chair_style {other:?}"
            )))
        }
    };
    let bench_style = match a.bench_style.as_deref() {
        None => None,
        Some("plain") => Some(domowik_format::BenchStyle::Plain),
        Some("upholstered") => Some(domowik_format::BenchStyle::Upholstered),
        Some("backrest") => Some(domowik_format::BenchStyle::Backrest),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown bench_style {other:?}; expected 'plain', 'upholstered', or 'backrest'"
            )))
        }
    };
    let stool_style = match a.stool_style.as_deref() {
        None => None,
        Some("wood") => Some(domowik_format::StoolStyle::Wood),
        Some("counter") => Some(domowik_format::StoolStyle::Counter),
        Some("footstool") => Some(domowik_format::StoolStyle::Footstool),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown stool_style {other:?}; expected 'wood', 'counter', or 'footstool'"
            )))
        }
    };
    let panels = match a.panels.as_deref() {
        None => None,
        Some("double") => Some(domowik_format::CurtainPanels::Double),
        Some("single") => Some(domowik_format::CurtainPanels::Single),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown panels {other:?}; expected 'double' or 'single'"
            )))
        }
    };
    let wall_decor_style = match a.wall_decor_style.as_deref() {
        None => None,
        Some("framedArt" | "framed-art") => Some(domowik_format::WallDecorStyle::FramedArt),
        Some("mirror") => Some(domowik_format::WallDecorStyle::Mirror),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown wall_decor_style {other:?}; expected 'framedArt' or 'mirror'"
            )))
        }
    };
    let switch_style = match a.switch_style.as_deref() {
        None => None,
        Some("decora") => Some(domowik_format::SwitchStyle::Decora),
        Some("toggle") => Some(domowik_format::SwitchStyle::Toggle),
        Some("euRocker" | "eu-rocker") => Some(domowik_format::SwitchStyle::EuRocker),
        Some("dimmer") => Some(domowik_format::SwitchStyle::Dimmer),
        Some(other) => {
            return Err(CommandError::usage(format!(
            "unknown switch_style {other:?}; expected 'decora', 'toggle', 'euRocker', or 'dimmer'"
        )))
        }
    };
    let receptacle_style = match a.receptacle_style.as_deref() {
        None => None,
        Some("duplexNa" | "duplex-na") => Some(domowik_format::ReceptacleStyle::DuplexNa),
        Some("gfciNa" | "gfci-na") => Some(domowik_format::ReceptacleStyle::GfciNa),
        Some("schukoEu" | "schuko-eu") => Some(domowik_format::ReceptacleStyle::SchukoEu),
        Some("usbNa" | "usb-na") => Some(domowik_format::ReceptacleStyle::UsbNa),
        Some(other) => {
            return Err(CommandError::usage(format!(
                "unknown receptacle_style {other:?}; expected 'duplexNa', 'gfciNa', 'schukoEu', or 'usbNa'"
            )))
        }
    };
    Ok(crate::furniture::ParametricPatch {
        preset: a.preset.clone(),
        width_mm: a.width_mm,
        depth_mm: a.depth_mm,
        height_mm: a.height_mm,
        doors,
        door_mechanism,
        bays,
        layout,
        rows,
        columns,
        drawers,
        open_shelf: a.open_shelf,
        shelves,
        back_panel: a.back_panel,
        decor: a.decor,
        front_style,
        handle_style,
        base_style,
        bottom_drawers: a.bottom_drawers,
        detail,
        shape,
        leg_style,
        lower_shelf: a.lower_shelf,
        desk_style,
        handing,
        pedestal_drawers: a.pedestal_drawers,
        bed_style,
        headboard,
        storage_drawers: a.storage_drawers,
        seats,
        chaise,
        arm_style,
        chair_style,
        bench_style,
        stool_style,
        tufted: a.tufted,
        border: a.border,
        panels,
        wall_decor_style,
        switch_style,
        receptacle_style,
        gangs,
    })
}

fn parse_mcp_sizing(
    raw: Option<&str>,
) -> std::result::Result<domowik_edit::furniture::ReplaceSizingMode, CommandError> {
    use domowik_edit::furniture::ReplaceSizingMode;
    match raw {
        None | Some("keep_current") | Some("keepCurrent") => Ok(ReplaceSizingMode::KeepCurrent),
        Some("use_model_size") | Some("useModelSize") => Ok(ReplaceSizingMode::UseModelSize),
        Some("fit_within_current") | Some("fitWithinCurrent") => {
            Ok(ReplaceSizingMode::FitWithinCurrent)
        }
        Some(other) => Err(CommandError::usage(format!(
            "unknown sizing {other:?}; expected keep_current, use_model_size, or fit_within_current"
        ))),
    }
}

fn resolve_asset_instance<'a>(
    doc: &'a Document,
    reference: &str,
) -> std::result::Result<&'a AssetInstance, CommandError> {
    let matches: Vec<_> = doc
        .asset_instances
        .iter()
        .filter(|a| {
            a.id.to_string() == reference
                || refs::short_id(a.id) == reference
                || a.display_name.as_deref() == Some(reference)
        })
        .collect();
    match matches.as_slice() {
        [a] => Ok(a),
        [] => Err(CommandError::not_found(format!(
            "furniture/asset instance {reference:?} not found"
        ))),
        many => Err(CommandError::ambiguous(
            format!("instance {reference:?} is ambiguous; use its short ID or UUID"),
            many.iter()
                .map(|a| domowik_commands::Candidate {
                    id: a.id,
                    label: a
                        .display_name
                        .clone()
                        .unwrap_or_else(|| refs::short_id(a.id)),
                    level: doc.level(a.level_id).map(|l| l.name.clone()),
                })
                .collect(),
        )),
    }
}

fn validate_point(p: [f64; 2], field: &str) -> std::result::Result<(), CommandError> {
    if !p[0].is_finite()
        || !p[1].is_finite()
        || p[0].abs() > COORD_BOUND_MM
        || p[1].abs() > COORD_BOUND_MM
    {
        return Err(CommandError::usage(format!(
            "`{field}` coordinates must be finite and within ±{COORD_BOUND_MM} mm"
        )));
    }
    Ok(())
}

fn validate_scale(scale: f64) -> std::result::Result<(), CommandError> {
    if !scale.is_finite() || scale <= 0.0 || scale > 1_000.0 {
        return Err(CommandError::usage(format!(
            "`scale` must be finite and in (0, 1000], got {scale}"
        )));
    }
    Ok(())
}

fn validate_rotation(rot: f64) -> std::result::Result<(), CommandError> {
    if !rot.is_finite() {
        return Err(CommandError::usage(
            "`rotation_deg` must be a finite number",
        ));
    }
    Ok(())
}

fn validate_display_name(name: &str) -> std::result::Result<(), CommandError> {
    if name.len() > DISPLAY_STRING_CAP_BYTES {
        return Err(CommandError::usage(format!(
            "`name` is {} bytes; maximum is {DISPLAY_STRING_CAP_BYTES} bytes",
            name.len()
        )));
    }
    Ok(())
}

fn tool_furniture_edit(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: FurnitureEditArgs = parse_args(args)?;
    if a.action == "types" {
        return Ok(CallToolResult::json(&json!({
            "archetypes": domowik_format::parametric_archetypes(),
        })));
    }
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let label = crate::label(&path);

    match a.action.as_str() {
        "place_parametric" => {
            let Some(pos) = a.position_mm else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'place_parametric')` requires `position_mm` and `archetype` (or `spec`)"
                        .to_owned(),
                ));
            };
            if let Err(e) = validate_point(pos, "position_mm") {
                return Ok(CallToolResult::command_error(&e));
            }
            let rotation_deg = a.rotation_deg.unwrap_or(0.0);
            if let Err(e) = validate_rotation(rotation_deg) {
                return Ok(CallToolResult::command_error(&e));
            }
            let role = match a.role.as_deref().map(parse_asset_role).transpose() {
                Ok(r) => r,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let display_name = match a.name {
                Some(Some(ref n)) => {
                    if let Err(e) = validate_display_name(n) {
                        return Ok(CallToolResult::command_error(&e));
                    }
                    Some(n.clone())
                }
                _ => None,
            };
            let patch = match parse_mcp_parametric_patch(&a) {
                Ok(p) => p,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if a.spec.is_some() && (a.archetype.is_some() || a.preset.is_some()) {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'place_parametric')`: pass either `spec` or `archetype`/`preset`, not both"
                        .to_owned(),
                ));
            }
            let mut spec = if let Some(ref spec_val) = a.spec {
                match serde_json::from_value::<ParametricAsset>(spec_val.clone()) {
                    Ok(s) => s,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!("invalid parametric `spec`: {e}")))
                    }
                }
            } else if let Some(arch) = a.archetype.as_deref() {
                match ParametricAsset::from_archetype(arch, patch.preset.as_deref()) {
                    Some(s) => s,
                    None => {
                        return Ok(CallToolResult::error(format!(
                            "unknown parametric archetype {arch:?} or preset {:?}",
                            patch.preset
                        )))
                    }
                }
            } else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'place_parametric')` requires `archetype` or `spec`"
                        .to_owned(),
                ));
            };
            if let Err(e) = crate::furniture::apply_patch(&mut spec, &patch) {
                return Ok(cli_err_result(e));
            }

            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let level_id = match levels::resolve_level(plan.document(), a.level.as_deref(), &label)
            {
                Ok(id) => id,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let (id, ops) = match domowik_edit::furniture::place_parametric(
                plan.document(),
                level_id,
                spec.clone(),
                pos,
                rotation_deg,
                display_name,
                None,
                role,
            ) {
                Ok(v) => v,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            let batch_id = match plan.session().map_err(|e| e.to_string()).and_then(|s| {
                s.commit(ops).map_err(|e| e.to_string())
            }) {
                Ok(b) => b,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            let placed = plan.document().asset_instance(id).expect("placed");
            let (resolved_pos, resolved_rot, resolved_fp, resolved_h) =
                png::resolved_asset_2d_pose(plan.document(), placed, &plan.assets);
            Ok(with_warnings(
                json!({
                    "batchId": batch_id,
                    "instanceId": id,
                    "shortId": refs::short_id(id),
                    "name": placed.display_name,
                    "sourceKind": "parametric",
                    "parametric": spec,
                    "resolved": spec.resolved_summary(),
                    "geometryKey": spec.geometry_key(),
                    "translationMm": resolved_pos,
                    "rotationDeg": resolved_rot,
                    "footprintMm": resolved_fp,
                    "heightMm": resolved_h,
                    "role": placed.role,
                }),
                &plan,
            ))
        }
        "update_parametric" => {
            let Some(inst_ref) = a.instance.as_deref() else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'update_parametric')` requires `instance`".to_owned(),
                ));
            };
            let display_name = match a.name {
                Some(Some(ref n)) => {
                    if let Err(e) = validate_display_name(n) {
                        return Ok(CallToolResult::command_error(&e));
                    }
                    Some(n.clone())
                }
                _ => None,
            };
            let patch = match parse_mcp_parametric_patch(&a) {
                Ok(p) => p,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if a.spec.is_some() && a.preset.is_some() {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'update_parametric')`: pass either `spec` or `preset`, not both"
                        .to_owned(),
                ));
            }
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let inst = match resolve_asset_instance(plan.document(), inst_ref) {
                Ok(i) => i.clone(),
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let Some(existing) = inst.parametric() else {
                return Ok(CallToolResult::error(
                    "instance is not parametric; use `furniture_edit(action:'replace')` to convert it",
                ));
            };
            let mut spec = if let Some(ref spec_val) = a.spec {
                match serde_json::from_value::<ParametricAsset>(spec_val.clone()) {
                    Ok(s) => s,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!("invalid parametric `spec`: {e}")))
                    }
                }
            } else if let Some(ref preset) = patch.preset {
                match ParametricAsset::from_archetype(existing.archetype_id(), Some(preset)) {
                    Some(s) => s,
                    None => {
                        return Ok(CallToolResult::error(format!(
                            "unknown preset {preset:?} for {}",
                            existing.archetype_id()
                        )))
                    }
                }
            } else {
                existing.clone()
            };
            if let Err(e) = crate::furniture::apply_patch(&mut spec, &patch) {
                return Ok(cli_err_result(e));
            }
            let ops = match domowik_edit::furniture::update_parametric(
                plan.document(),
                inst.id,
                spec.clone(),
                display_name,
            ) {
                Ok(o) => o,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            let batch_id = if ops.is_empty() {
                None
            } else {
                let id = match plan
                    .session()
                    .map_err(|e| e.to_string())
                    .and_then(|s| s.commit(ops).map_err(|e| e.to_string()))
                {
                    Ok(b) => b,
                    Err(e) => return Ok(CallToolResult::error(e)),
                };
                if let Err(r) = save_plan(&mut plan) {
                    return Ok(r);
                }
                Some(id)
            };
            let updated = plan.document().asset_instance(inst.id).unwrap_or(&inst);
            let (resolved_pos, resolved_rot, resolved_fp, resolved_h) =
                png::resolved_asset_2d_pose(plan.document(), updated, &plan.assets);
            Ok(with_warnings(
                json!({
                    "batchId": batch_id,
                    "instanceId": updated.id,
                    "shortId": refs::short_id(updated.id),
                    "name": updated.display_name,
                    "sourceKind": "parametric",
                    "parametric": spec,
                    "resolved": spec.resolved_summary(),
                    "geometryKey": spec.geometry_key(),
                    "translationMm": resolved_pos,
                    "rotationDeg": resolved_rot,
                    "footprintMm": resolved_fp,
                    "heightMm": resolved_h,
                }),
                &plan,
            ))
        }
        "replace" => {
            const MAX_MODEL_IMPORT_BYTES: u64 = 32 * 1024 * 1024;
            let Some(inst_ref) = a.instance.as_deref() else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'replace')` requires `instance`".to_owned(),
                ));
            };
            let sizing = match parse_mcp_sizing(a.sizing.as_deref()) {
                Ok(s) => s,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let rotation_delta_deg = a.rotation_delta_deg.unwrap_or(0.0);
            if let Err(e) = validate_rotation(rotation_delta_deg) {
                return Ok(CallToolResult::command_error(&e));
            }
            let display_name = match a.name {
                Some(Some(ref n)) => {
                    if let Err(e) = validate_display_name(n) {
                        return Ok(CallToolResult::command_error(&e));
                    }
                    Some(n.clone())
                }
                _ => None,
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let inst = match resolve_asset_instance(plan.document(), inst_ref) {
                Ok(i) => i.clone(),
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let has_model = a.model_path.is_some();
            let has_digest = a.digest.is_some();
            let has_param = a.archetype.is_some() || a.spec.is_some();
            if usize::from(has_model) + usize::from(has_digest) + usize::from(has_param) != 1 {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'replace')` requires exactly one of `model_path`, `digest`, or `archetype`/`spec`"
                        .to_owned(),
                ));
            }
            let patch = match parse_mcp_parametric_patch(&a) {
                Ok(p) => p,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if (has_model || has_digest) && !patch.is_empty() {
                return Err(DispatchError::InvalidArguments(
                    "parametric options (`preset`, `width_mm`, `rows`, etc.) cannot be combined with `model_path` or `digest`"
                        .to_owned(),
                ));
            }
            if has_param && a.sizing.is_some() {
                return Err(DispatchError::InvalidArguments(
                    "`sizing` is only valid when replacing with `model_path` or `digest`"
                        .to_owned(),
                ));
            }
            if has_param && a.spec.is_some() && (a.archetype.is_some() || a.preset.is_some()) {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'replace')`: pass either `spec` or `archetype`/`preset`, not both"
                        .to_owned(),
                ));
            }
            let target = if let Some(raw_model_path) = a.model_path.as_deref() {
                let mpath = match resolve_explicit_path(config, raw_model_path) {
                    Ok(p) => p,
                    Err(r) => return Ok(r),
                };
                let file = match std::fs::File::open(&mpath) {
                    Ok(f) => f,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!(
                            "cannot open model {}: {e}",
                            mpath.display()
                        )));
                    }
                };
                let mut bytes = Vec::new();
                if let Err(e) = file
                    .take(MAX_MODEL_IMPORT_BYTES + 1)
                    .read_to_end(&mut bytes)
                {
                    return Ok(CallToolResult::error(format!(
                        "cannot read model {}: {e}",
                        mpath.display()
                    )));
                }
                if bytes.is_empty() || bytes.len() as u64 > MAX_MODEL_IMPORT_BYTES {
                    return Ok(CallToolResult::error(format!(
                        "model {} is empty or exceeds {MAX_MODEL_IMPORT_BYTES} bytes",
                        mpath.display()
                    )));
                }
                let dims = match domowik_models::dimensions(&bytes) {
                    Ok(d) => d,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!(
                            "invalid or unsupported 3D model {}: {e}",
                            mpath.display()
                        )));
                    }
                };
                let digest = domowik_container::digest_of(&bytes);
                let file_name = mpath.file_name().map(|n| n.to_string_lossy().into_owned());
                let stem_name = mpath.file_stem().map(|n| n.to_string_lossy().into_owned());
                if !plan.descriptors().contains_key(&digest) {
                    let glb_asset = domowik_models::inspect_glb(&bytes).ok();
                    let Some(descriptor) = domowik_assets::AssetDescriptor::for_model_import(
                        digest.clone(),
                        &bytes,
                        file_name.as_deref(),
                        stem_name.clone().or(file_name.clone()),
                        Some("user import".to_owned()),
                        Some(crate::rfc3339_now()),
                        glb_asset.as_ref(),
                    ) else {
                        return Ok(CallToolResult::error(format!(
                            "unsupported 3D model format for {}",
                            mpath.display()
                        )));
                    };
                    let desc_val =
                        serde_json::to_value(&descriptor).expect("asset descriptor serializes");
                    if let Err(e) = plan.insert_descriptor(&digest, desc_val) {
                        return Ok(CallToolResult::error(e.to_string()));
                    }
                }
                plan.assets.entry(digest.clone()).or_insert(bytes);
                if !plan.manifest.asset_root.iter().any(|r| r.digest == digest) {
                    plan.manifest
                        .asset_root
                        .push(AssetRoot::new(digest.clone()));
                    plan.manifest
                        .asset_root
                        .sort_by(|a, b| a.digest.cmp(&b.digest));
                }
                let parsed_digest = match AssetDigest::new(digest) {
                    Ok(d) => d,
                    Err(e) => return Ok(CallToolResult::error(e)),
                };
                domowik_edit::furniture::ReplaceSourceTarget::Model {
                    digest: parsed_digest,
                    model_dimensions_mm: dims.dimensions_mm,
                    sizing,
                    rotation_delta_deg,
                    display_name: display_name.or(stem_name),
                }
            } else if let Some(digest) = a.digest.clone() {
                let Some(bytes) = plan.assets.get(&digest) else {
                    return Ok(CallToolResult::error(format!(
                        "asset digest {digest:?} has no embedded model bytes in this plan"
                    )));
                };
                let dims = match domowik_models::dimensions(bytes) {
                    Ok(d) => d.dimensions_mm,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!(
                            "embedded asset {digest:?} is not a supported 3D model: {e}"
                        )));
                    }
                };
                if !plan.manifest.asset_root.iter().any(|r| r.digest == digest) {
                    plan.manifest
                        .asset_root
                        .push(AssetRoot::new(digest.clone()));
                    plan.manifest
                        .asset_root
                        .sort_by(|a, b| a.digest.cmp(&b.digest));
                }
                let parsed_digest = match AssetDigest::new(digest) {
                    Ok(d) => d,
                    Err(e) => return Ok(CallToolResult::error(e)),
                };
                domowik_edit::furniture::ReplaceSourceTarget::Model {
                    digest: parsed_digest,
                    model_dimensions_mm: dims,
                    sizing,
                    rotation_delta_deg,
                    display_name,
                }
            } else {
                let mut spec = if let Some(ref spec_val) = a.spec {
                    match serde_json::from_value::<ParametricAsset>(spec_val.clone()) {
                        Ok(s) => s,
                        Err(e) => {
                            return Ok(CallToolResult::error(format!(
                                "invalid parametric `spec`: {e}"
                            )))
                        }
                    }
                } else {
                    let arch = a.archetype.as_deref().expect("checked above");
                    match ParametricAsset::from_archetype(arch, patch.preset.as_deref()) {
                        Some(s) => s,
                        None => {
                            return Ok(CallToolResult::error(format!(
                                "unknown parametric archetype {arch:?} or preset {:?}",
                                patch.preset
                            )))
                        }
                    }
                };
                if let Err(e) = crate::furniture::apply_patch(&mut spec, &patch) {
                    return Ok(cli_err_result(e));
                }
                domowik_edit::furniture::ReplaceSourceTarget::Parametric {
                    spec,
                    rotation_delta_deg,
                    display_name,
                }
            };

            let current_measured = inst
                .model_digest()
                .and_then(|d| plan.assets.get(d))
                .and_then(|bytes| domowik_models::dimensions(bytes).ok())
                .map(|d| d.dimensions_mm);
            let ops = match domowik_edit::furniture::replace_asset_source(
                plan.document(),
                inst.id,
                current_measured,
                target,
            ) {
                Ok(o) => o,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            let batch_id = match plan
                .session()
                .map_err(|e| e.to_string())
                .and_then(|s| s.commit(ops).map_err(|e| e.to_string()))
            {
                Ok(b) => b,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            let updated = plan.document().asset_instance(inst.id).unwrap_or(&inst);
            let (resolved_pos, resolved_rot, resolved_fp, resolved_h) =
                png::resolved_asset_2d_pose(plan.document(), updated, &plan.assets);
            Ok(with_warnings(
                json!({
                    "batchId": batch_id,
                    "instanceId": updated.id,
                    "shortId": refs::short_id(updated.id),
                    "name": updated.display_name,
                    "isParametric": updated.is_parametric(),
                    "digest": updated.model_digest(),
                    "parametric": updated.parametric(),
                    "translationMm": resolved_pos,
                    "rotationDeg": resolved_rot,
                    "footprintMm": resolved_fp,
                    "heightMm": resolved_h,
                }),
                &plan,
            ))
        }
        "place" => {
            const MAX_MODEL_IMPORT_BYTES: u64 = 32 * 1024 * 1024;
            let Some(pos) = a.position_mm else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'place')` requires `position_mm` and either `digest` or `model_path`"
                        .to_owned(),
                ));
            };
            if a.digest.is_some() == a.model_path.is_some() {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'place')` requires exactly one of `digest` or `model_path`"
                        .to_owned(),
                ));
            }
            if let Err(e) = validate_point(pos, "position_mm") {
                return Ok(CallToolResult::command_error(&e));
            }
            if let Some(fp) = a.footprint_mm {
                if !fp[0].is_finite()
                    || !fp[1].is_finite()
                    || fp[0] <= 0.0
                    || fp[1] <= 0.0
                    || fp[0] > domowik_format::DIMENSION_CAP_MM
                    || fp[1] > domowik_format::DIMENSION_CAP_MM
                {
                    return Ok(CallToolResult::error(
                        "`footprint_mm` values must be finite and positive within bounds",
                    ));
                }
            }
            let rotation_deg = a.rotation_deg.unwrap_or(0.0);
            if let Err(e) = validate_rotation(rotation_deg) {
                return Ok(CallToolResult::command_error(&e));
            }
            let scale_uniform = a.scale.unwrap_or(1.0);
            if let Err(e) = validate_scale(scale_uniform) {
                return Ok(CallToolResult::command_error(&e));
            }
            let role = match a.role.as_deref().map(parse_asset_role).transpose() {
                Ok(r) => r,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let display_name = match a.name {
                Some(Some(n)) => {
                    if let Err(e) = validate_display_name(&n) {
                        return Ok(CallToolResult::command_error(&e));
                    }
                    Some(n)
                }
                _ => None,
            };

            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };

            let (digest, decoded_dims, fallback_name) = if let Some(raw_model_path) =
                a.model_path.as_deref()
            {
                let mpath = match resolve_explicit_path(config, raw_model_path) {
                    Ok(p) => p,
                    Err(r) => return Ok(r),
                };
                let file = match std::fs::File::open(&mpath) {
                    Ok(f) => f,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!(
                            "cannot open model {}: {e}",
                            mpath.display()
                        )));
                    }
                };
                let mut bytes = Vec::new();
                if let Err(e) = file
                    .take(MAX_MODEL_IMPORT_BYTES + 1)
                    .read_to_end(&mut bytes)
                {
                    return Ok(CallToolResult::error(format!(
                        "cannot read model {}: {e}",
                        mpath.display()
                    )));
                }
                if bytes.is_empty() {
                    return Ok(CallToolResult::error(format!(
                        "model {} is empty",
                        mpath.display()
                    )));
                }
                if bytes.len() as u64 > MAX_MODEL_IMPORT_BYTES {
                    return Ok(CallToolResult::error(format!(
                        "model {} exceeds maximum import size of {MAX_MODEL_IMPORT_BYTES} bytes",
                        mpath.display()
                    )));
                }
                let dims = match domowik_models::dimensions(&bytes) {
                    Ok(d) => d,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!(
                            "invalid or unsupported 3D model {}: {e}",
                            mpath.display()
                        )));
                    }
                };
                let digest = domowik_container::digest_of(&bytes);
                let file_name = mpath.file_name().map(|n| n.to_string_lossy().into_owned());
                let stem_name = mpath.file_stem().map(|n| n.to_string_lossy().into_owned());
                if !plan.descriptors().contains_key(&digest) {
                    let glb_asset = domowik_models::inspect_glb(&bytes).ok();
                    let Some(descriptor) = domowik_assets::AssetDescriptor::for_model_import(
                        digest.clone(),
                        &bytes,
                        file_name.as_deref(),
                        stem_name.clone().or(file_name.clone()),
                        Some("user import".to_owned()),
                        Some(crate::rfc3339_now()),
                        glb_asset.as_ref(),
                    ) else {
                        return Ok(CallToolResult::error(format!(
                            "unsupported 3D model format for {}",
                            mpath.display()
                        )));
                    };
                    let faults = descriptor.validate();
                    if !faults.is_empty() {
                        return Ok(CallToolResult::error(format!(
                            "model descriptor validation failed: {}",
                            faults
                                .iter()
                                .map(|f| f.to_string())
                                .collect::<Vec<_>>()
                                .join("; ")
                        )));
                    }
                    let desc_val =
                        serde_json::to_value(&descriptor).expect("asset descriptor serializes");
                    if let Err(e) = plan.insert_descriptor(&digest, desc_val) {
                        return Ok(CallToolResult::error(e.to_string()));
                    }
                }
                plan.assets.insert(digest.clone(), bytes);
                (digest, Some(dims.dimensions_mm), stem_name)
            } else {
                let digest = a.digest.expect("checked above");
                let Some(bytes) = plan.assets.get(&digest) else {
                    return Ok(CallToolResult::error(format!(
                        "asset digest {digest:?} has no embedded model bytes in this plan; run plan_inspect(kind:'furniture') to list embeddedAssets or pass `model_path`"
                    )));
                };
                let dims = match domowik_models::dimensions(bytes) {
                    Ok(d) => d.dimensions_mm,
                    Err(e) => {
                        return Ok(CallToolResult::error(format!(
                            "embedded asset {digest:?} is not a supported 3D model: {e}"
                        )));
                    }
                };
                (digest, Some(dims), None)
            };

            if !plan.manifest.asset_root.iter().any(|r| r.digest == digest) {
                plan.manifest
                    .asset_root
                    .push(AssetRoot::new(digest.clone()));
                plan.manifest
                    .asset_root
                    .sort_by(|a, b| a.digest.cmp(&b.digest));
            }
            let level_id = match levels::resolve_level(plan.document(), a.level.as_deref(), &label)
            {
                Ok(id) => id,
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let id = Uuid::now_v7();
            let final_name = display_name.or(fallback_name);
            let mut unknown = Map::new();
            let eff_footprint = a
                .footprint_mm
                .or_else(|| decoded_dims.map(|d| [d[0], d[1]]));
            if let Some(fp) = eff_footprint {
                unknown.insert("editorFootprintMm".into(), json!(fp));
            }
            if let Some(d) = decoded_dims {
                unknown.insert("editorHeightMm".into(), json!(d[2]));
            }
            let instance = AssetInstance {
                id,
                level_id,
                source: AssetSource::from_legacy_digest(digest.clone()),
                transform: InstanceTransform {
                    translation_mm: pos,
                    scale_uniform,
                    rotation_deg,
                    unknown: Default::default(),
                },
                display_name: final_name.clone(),
                attachment: None,
                role,
                unknown,
            };
            let batch_id = match plan.session().map_err(|e| e.to_string()).and_then(|s| {
                s.commit(vec![Operation::create(Entity::AssetInstance(instance))])
                    .map_err(|e| e.to_string())
            }) {
                Ok(b) => b,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            let placed_inst = plan.document().asset_instance(id).expect("placed instance");
            let (resolved_pos, resolved_rot, resolved_fp, resolved_h) =
                png::resolved_asset_2d_pose(plan.document(), placed_inst, &plan.assets);
            Ok(with_warnings(
                json!({
                    "batchId": batch_id,
                    "instanceId": id,
                    "shortId": refs::short_id(id),
                    "name": final_name,
                    "digest": digest,
                    "translationMm": resolved_pos,
                    "rotationDeg": resolved_rot,
                    "footprintMm": resolved_fp,
                    "heightMm": resolved_h,
                    "scaleUniform": scale_uniform,
                    "role": role,
                }),
                &plan,
            ))
        }
        "move" => {
            let Some(inst_ref) = a.instance.as_deref() else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'move')` requires `instance`".to_owned(),
                ));
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let inst = match resolve_asset_instance(plan.document(), inst_ref) {
                Ok(i) => i.clone(),
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            if (a.position_mm.is_some() || a.rotation_deg.is_some())
                && matches!(inst.attachment, Some(AssetAttachment::Wall { .. }))
            {
                return Ok(CallToolResult::error(
                    "instance is wall-mounted; use `furniture_edit(action:'attach', mount:'wall', ...)` to reposition it along a wall, or `mount:'floor'` first to detach it",
                ));
            }
            let mut ops: Vec<Operation> = Vec::new();
            let mut fields = Map::new();

            let mut transform = inst.transform.clone();
            let mut transform_changed = false;
            if let Some(pos) = a.position_mm {
                if let Err(e) = validate_point(pos, "position_mm") {
                    return Ok(CallToolResult::command_error(&e));
                }
                if transform.translation_mm != pos {
                    transform.translation_mm = pos;
                    transform_changed = true;
                }
            }
            if let Some(rot) = a.rotation_deg {
                if let Err(e) = validate_rotation(rot) {
                    return Ok(CallToolResult::command_error(&e));
                }
                if transform.rotation_deg != rot {
                    transform.rotation_deg = rot;
                    transform_changed = true;
                }
            }
            if let Some(sc) = a.scale {
                if let Err(e) = validate_scale(sc) {
                    return Ok(CallToolResult::command_error(&e));
                }
                if inst.is_parametric() && (sc - 1.0).abs() > 1e-9 {
                    return Ok(CallToolResult::error(
                        "parametric furniture cannot use uniform `scale`; resize via `furniture_edit(action:'update_parametric', width_mm, depth_mm, height_mm)`",
                    ));
                }
                if transform.scale_uniform != sc {
                    transform.scale_uniform = sc;
                    transform_changed = true;
                }
            }
            if transform_changed {
                fields.insert("transform".into(), json!(transform));
            }
            if let Some(name_edit) = a.name {
                if let Some(ref n) = name_edit {
                    if let Err(e) = validate_display_name(n) {
                        return Ok(CallToolResult::command_error(&e));
                    }
                }
                if inst.display_name != name_edit {
                    fields.insert(
                        "displayName".into(),
                        match name_edit {
                            Some(n) => Value::String(n),
                            None => Value::Null,
                        },
                    );
                }
            }
            if !fields.is_empty() {
                ops.push(Operation::set_fields(inst.id, fields));
            }
            if let Some(role_raw) = a.role.as_deref() {
                let parsed_role = match parse_asset_role(role_raw) {
                    Ok(r) => r,
                    Err(e) => return Ok(CallToolResult::command_error(&e)),
                };
                let role_ops = match domowik_edit::layout::set_asset_role(
                    plan.document(),
                    inst.id,
                    Some(parsed_role),
                ) {
                    Ok(o) => o,
                    Err(e) => return Ok(CallToolResult::error(e)),
                };
                ops.extend(role_ops);
            }

            let batch_id = if ops.is_empty() {
                None
            } else {
                let id = match plan
                    .session()
                    .map_err(|e| e.to_string())
                    .and_then(|s| s.commit(ops).map_err(|e| e.to_string()))
                {
                    Ok(b) => b,
                    Err(e) => return Ok(CallToolResult::error(e)),
                };
                if let Err(r) = save_plan(&mut plan) {
                    return Ok(r);
                }
                Some(id)
            };
            let updated = plan.document().asset_instance(inst.id).unwrap_or(&inst);
            let (resolved_pos, resolved_rot, resolved_fp, resolved_h) =
                png::resolved_asset_2d_pose(plan.document(), updated, &plan.assets);
            Ok(with_warnings(
                json!({
                    "batchId": batch_id,
                    "instanceId": updated.id,
                    "shortId": refs::short_id(updated.id),
                    "name": updated.display_name,
                    "translationMm": resolved_pos,
                    "rotationDeg": resolved_rot,
                    "footprintMm": resolved_fp,
                    "heightMm": resolved_h,
                    "scaleUniform": updated.transform.scale_uniform,
                    "role": updated.role,
                }),
                &plan,
            ))
        }
        "attach" => {
            let (Some(inst_ref), Some(mount)) = (a.instance.as_deref(), a.mount.as_deref()) else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'attach')` requires `instance` and `mount`".to_owned(),
                ));
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let inst = match resolve_asset_instance(plan.document(), inst_ref) {
                Ok(i) => i.clone(),
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let attachment = match mount {
                "none" => None,
                "floor" => Some(AssetAttachment::Floor),
                "floor_surface" => Some(AssetAttachment::FloorSurface {
                    thickness_mm: a.thickness_mm.unwrap_or(10.0),
                }),
                "ceiling" => Some(AssetAttachment::Ceiling {
                    drop_mm: a.drop_mm.unwrap_or(0.0),
                    ceiling_height_mm: a.ceiling_height_mm,
                }),
                "wall" => {
                    let Some(wall_ref) = a.wall.as_deref() else {
                        return Err(DispatchError::InvalidArguments(
                            "`mount:'wall'` requires `wall`".to_owned(),
                        ));
                    };
                    if a.u.is_some() && a.offset_mm.is_some() {
                        return Ok(CallToolResult::error(
                            "pass either `u` or `offset_mm`, not both",
                        ));
                    }
                    let wall = match refs::resolve_wall(plan.document(), wall_ref, &label) {
                        Ok(w) => w.clone(),
                        Err(e) => return Ok(CallToolResult::command_error(&e)),
                    };
                    let u = if let Some(u) = a.u {
                        u
                    } else if let Some(mm) = a.offset_mm {
                        let len = wall.length_mm();
                        if len <= 0.0 {
                            return Ok(CallToolResult::error("host wall has zero length"));
                        }
                        mm / len
                    } else if let Some(pt) = refs::parse_point(wall_ref) {
                        let len = wall.length_mm();
                        if len <= 0.0 {
                            return Ok(CallToolResult::error("host wall has zero length"));
                        }
                        (refs::project(&wall, pt).0 / len).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    let side = match a.side.as_deref() {
                        Some(s) => match parse_side(s) {
                            Ok(v) => v,
                            Err(e) => return Ok(CallToolResult::command_error(&e)),
                        },
                        None => Side::Left,
                    };
                    Some(AssetAttachment::Wall {
                        host_wall_id: wall.id,
                        side,
                        u,
                        elevation_mm: a.elevation_mm.unwrap_or(0.0),
                        inset_mm: a.inset_mm.unwrap_or(0.0),
                    })
                }
                other => {
                    return Err(DispatchError::InvalidArguments(format!(
                        "unknown mount {other:?}; expected floor, floor_surface, wall, ceiling, or none"
                    )));
                }
            };

            let ops = match domowik_edit::layout::set_asset_attachment(
                plan.document(),
                inst.id,
                attachment,
            ) {
                Ok(o) => o,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            let batch_id = if ops.is_empty() {
                None
            } else {
                let id = match plan
                    .session()
                    .map_err(|e| e.to_string())
                    .and_then(|s| s.commit(ops).map_err(|e| e.to_string()))
                {
                    Ok(b) => b,
                    Err(e) => return Ok(CallToolResult::error(e)),
                };
                if let Err(r) = save_plan(&mut plan) {
                    return Ok(r);
                }
                Some(id)
            };
            let updated = plan.document().asset_instance(inst.id).unwrap_or(&inst);
            Ok(with_warnings(
                json!({
                    "batchId": batch_id,
                    "instanceId": updated.id,
                    "shortId": refs::short_id(updated.id),
                    "attachment": updated.attachment,
                    "translationMm": updated.transform.translation_mm,
                    "rotationDeg": updated.transform.rotation_deg,
                }),
                &plan,
            ))
        }
        "remove" => {
            let Some(inst_ref) = a.instance.as_deref() else {
                return Err(DispatchError::InvalidArguments(
                    "`furniture_edit(action:'remove')` requires `instance`".to_owned(),
                ));
            };
            let mut plan = match open_plan(&path) {
                Ok(p) => p,
                Err(r) => return Ok(r),
            };
            let inst = match resolve_asset_instance(plan.document(), inst_ref) {
                Ok(i) => i.clone(),
                Err(e) => return Ok(CallToolResult::command_error(&e)),
            };
            let batch_id = match plan.session().map_err(|e| e.to_string()).and_then(|s| {
                s.commit(vec![Operation::delete(inst.id)])
                    .map_err(|e| e.to_string())
            }) {
                Ok(b) => b,
                Err(e) => return Ok(CallToolResult::error(e)),
            };
            if let Err(r) = save_plan(&mut plan) {
                return Ok(r);
            }
            Ok(with_warnings(
                json!({
                    "batchId": batch_id,
                    "removedInstanceId": inst.id,
                    "shortId": refs::short_id(inst.id),
                }),
                &plan,
            ))
        }
        other => Err(DispatchError::InvalidArguments(format!(
            "unknown furniture_edit action {other:?}; expected types, place, place_parametric, update_parametric, replace, move, attach, or remove"
        ))),
    }
}

// ------------------------------------------------------------ plan_edit

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ColorAssetCmd {
    #[serde(rename = "type")]
    _cmd_type: String,
    asset: String,
    #[serde(default)]
    materials: Vec<String>,
    #[serde(default)]
    reset: bool,
}

fn execute_color_asset(
    plan: &mut Plan,
    cmd: ColorAssetCmd,
) -> std::result::Result<Value, CommandError> {
    if !cmd.reset && cmd.materials.is_empty() {
        return Err(CommandError::usage(
            "pass `materials` (e.g. ['gltf:0=#F2F0E8']) or `reset: true` for color.asset",
        ));
    }
    let inst = resolve_asset_instance(plan.document(), &cmd.asset)?.clone();
    let mut colors = fmt_appearance::material_colors(&inst).map_err(CommandError::usage)?;
    if cmd.reset {
        colors.clear();
    }
    if !cmd.materials.is_empty() {
        let materials = if let Some(spec) = inst.parametric() {
            domowik_models::parametric::materials(spec).map_err(CommandError::refused)?
        } else {
            let digest = inst
                .model_digest()
                .ok_or_else(|| CommandError::refused("model bytes unavailable"))?;
            let bytes = plan
                .assets
                .get(digest)
                .ok_or_else(|| CommandError::refused("model bytes unavailable"))?;
            domowik_models::appearance::materials(bytes).map_err(CommandError::refused)?
        };
        let is_parametric = inst.is_parametric();
        for entry in &cmd.materials {
            let (key, value) = entry.rsplit_once('=').ok_or_else(|| {
                CommandError::usage("each material entry must be 'KEY=#RRGGBB' or 'KEY=original'")
            })?;
            let valid_key =
                materials.iter().any(|m| m.key == key) || (is_parametric && key == "default");
            if !valid_key {
                return Err(CommandError::usage(format!(
                    "unknown material {key:?}; run plan_inspect(kind:'colors')"
                )));
            }
            if value == "original" {
                colors.remove(key);
            } else {
                colors.insert(
                    key.to_owned(),
                    RgbColor::parse(value).map_err(CommandError::usage)?,
                );
            }
        }
    }
    let ops = domowik_edit::appearance::asset(plan.document(), inst.id, &colors)
        .map_err(CommandError::usage)?;
    let batch_id = if ops.is_empty() {
        None
    } else {
        Some(
            plan.session()
                .map_err(|e| CommandError::refused(e.to_string()))?
                .commit(ops)
                .map_err(|e| CommandError::refused(e.to_string()))?,
        )
    };
    Ok(json!({
        "batchId": batch_id,
        "instanceId": inst.id,
        "shortId": refs::short_id(inst.id),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanEditArgs {
    path: Option<String>,
    commands: Vec<Value>,
    #[serde(default = "default_true")]
    stop_on_error: bool,
}

fn tool_plan_edit(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: PlanEditArgs = parse_args(args)?;
    if a.commands.is_empty() {
        return Err(DispatchError::InvalidArguments(
            "`commands` must contain at least one command".to_owned(),
        ));
    }

    // Parse every command up front so malformed shapes fail cleanly with -32602
    // before touching the plan file.
    enum ParsedCmd {
        Shared(Box<BatchCommand>),
        ColorAsset(ColorAssetCmd),
    }
    let mut parsed_cmds = Vec::with_capacity(a.commands.len());
    for (idx, raw) in a.commands.into_iter().enumerate() {
        let cmd_type = raw
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                DispatchError::InvalidArguments(format!(
                    "commands[{idx}] is missing string field `type`"
                ))
            })?
            .to_owned();
        if cmd_type == "color.asset" {
            let c: ColorAssetCmd = serde_json::from_value(raw).map_err(|e| {
                DispatchError::InvalidArguments(format!(
                    "invalid commands[{idx}] (color.asset): {e}"
                ))
            })?;
            parsed_cmds.push(ParsedCmd::ColorAsset(c));
        } else {
            let c: BatchCommand = serde_json::from_value(raw).map_err(|e| {
                DispatchError::InvalidArguments(format!(
                    "invalid commands[{idx}] ({cmd_type}): {e}"
                ))
            })?;
            parsed_cmds.push(ParsedCmd::Shared(Box::new(c)));
        }
    }

    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let mut plan = match open_plan(&path) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let label = crate::label(&path);

    let initial_batches = plan.session_ref().log().batches().len();
    let mut steps: Vec<Value> = Vec::with_capacity(parsed_cmds.len());
    let mut succeeded = 0usize;
    let mut applied_count = 0usize;
    let mut failed = 0usize;

    for (index, cmd) in parsed_cmds.into_iter().enumerate() {
        let before_step_batches = plan.session_ref().log().batches().len();
        let (cmd_type, outcome) = match cmd {
            ParsedCmd::Shared(c) => {
                let t = c.command_type();
                (t, execute_batch_command(&mut plan, *c, &label))
            }
            ParsedCmd::ColorAsset(c) => ("color.asset", execute_color_asset(&mut plan, c)),
        };
        match outcome {
            Ok(result) => {
                let applied = plan.session_ref().log().batches().len() != before_step_batches;
                succeeded += 1;
                if applied {
                    applied_count += 1;
                }
                steps.push(json!({
                    "index": index,
                    "type": cmd_type,
                    "ok": true,
                    "applied": applied,
                    "result": result,
                }));
            }
            Err(err) => {
                failed += 1;
                let mut err_obj = json!({
                    "index": index,
                    "type": cmd_type,
                    "ok": false,
                    "applied": false,
                    "error": err.kind,
                    "message": err.message,
                });
                if !err.candidates.is_empty() {
                    if let Value::Object(ref mut m) = err_obj {
                        m.insert("candidates".to_owned(), json!(err.candidates));
                    }
                }
                steps.push(err_obj);
                if a.stop_on_error {
                    let payload = json!({
                        "saved": false,
                        "succeeded": succeeded,
                        "applied": applied_count,
                        "failed": failed,
                        "failedAt": index,
                        "steps": steps,
                    });
                    return Ok(CallToolResult {
                        content: vec![domowik_commands::mcp::ContentBlock::Text {
                            text: serde_json::to_string_pretty(&payload).unwrap_or_default(),
                        }],
                        is_error: Some(true),
                    });
                }
            }
        }
    }

    let saved = if plan.session_ref().log().batches().len() != initial_batches {
        if let Err(r) = save_plan(&mut plan) {
            return Ok(r);
        }
        true
    } else {
        false
    };

    let payload = json!({
        "saved": saved,
        "succeeded": succeeded,
        "applied": applied_count,
        "failed": failed,
        "steps": steps,
        "warnings": warnings_list(&plan),
    });
    if failed > 0 {
        Ok(CallToolResult {
            content: vec![domowik_commands::mcp::ContentBlock::Text {
                text: serde_json::to_string_pretty(&payload).unwrap_or_default(),
            }],
            is_error: Some(true),
        })
    } else {
        Ok(CallToolResult::json(&payload))
    }
}

// ------------------------------------------------------------ plan_place_room

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanPlaceRoomArgs {
    path: Option<String>,
    fragment_path: Option<String>,
    fragment: Option<Value>,
    level: Option<String>,
    #[serde(default)]
    x_mm: f64,
    #[serde(default)]
    y_mm: f64,
    #[serde(default)]
    rotate_deg: f64,
    anchor: Option<String>,
    attach_wall: Option<String>,
    #[serde(default)]
    fragment_wall_index: usize,
    align: Option<String>,
    #[serde(default)]
    slide_mm: f64,
    attach_opening: Option<String>,
    #[serde(default)]
    fragment_opening_index: usize,
    host_side: Option<String>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    prefer_parametric: bool,
}

fn tool_plan_place_room(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: PlanPlaceRoomArgs = parse_args(args)?;
    if a.fragment_path.is_some() && a.fragment.is_some() {
        return Ok(CallToolResult::error(
            "pass either `fragment_path` or inline `fragment`, not both",
        ));
    }
    if a.attach_wall.is_some() && a.attach_opening.is_some() {
        return Ok(CallToolResult::error(
            "pass either `attach_wall` or `attach_opening`, not both",
        ));
    }

    let fragment_bytes = if let Some(raw_path) = a.fragment_path.as_deref() {
        let fpath = match resolve_explicit_path(config, raw_path) {
            Ok(p) => p,
            Err(r) => return Ok(r),
        };
        let file = match std::fs::File::open(&fpath) {
            Ok(f) => f,
            Err(e) => {
                return Ok(CallToolResult::error(format!(
                    "cannot read room fragment {}: {e}",
                    fpath.display()
                )));
            }
        };
        let mut bytes = Vec::new();
        if let Err(e) = file
            .take((MAX_FRAGMENT_JSON_BYTES as u64) + 1)
            .read_to_end(&mut bytes)
        {
            return Ok(CallToolResult::error(format!(
                "cannot read room fragment {}: {e}",
                fpath.display()
            )));
        }
        bytes
    } else if let Some(val) = a.fragment {
        match serde_json::to_vec(&val) {
            Ok(b) => b,
            Err(e) => {
                return Ok(CallToolResult::error(format!(
                    "failed to serialize inline fragment: {e}"
                )));
            }
        }
    } else {
        return Ok(CallToolResult::error(
            "pass either `fragment_path` or inline `fragment`",
        ));
    };

    let fragment = match parse_room_fragment_json(&fragment_bytes) {
        Ok(f) => f,
        Err(e) => {
            let cmd_err: CommandError = e.into();
            return Ok(CallToolResult::command_error(&cmd_err));
        }
    };

    let host_side = match a.host_side.as_deref().map(parse_side).transpose() {
        Ok(s) => s,
        Err(e) => return Ok(CallToolResult::command_error(&e)),
    };

    let target = if let Some(host_wall) = a.attach_wall {
        let align = match a.align.as_deref().unwrap_or("center") {
            "start" => WallAlign::Start,
            "center" => WallAlign::Center,
            "end" => WallAlign::End,
            other => {
                return Ok(CallToolResult::error(format!(
                    "unknown align {other:?}; expected start, center, or end"
                )));
            }
        };
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: a.fragment_wall_index,
            host_wall,
            host_side,
            align,
            slide_mm: a.slide_mm,
        }
    } else if let Some(host_opening) = a.attach_opening {
        RoomPlacementTarget::AttachOpening {
            fragment_opening_index: a.fragment_opening_index,
            host_opening,
            host_side,
        }
    } else {
        let anchor = match a.anchor.as_deref().unwrap_or("bbox-center") {
            "bbox-center" => PlacementAnchor::BboxCenter,
            "origin" => PlacementAnchor::Origin,
            other => {
                return Ok(CallToolResult::error(format!(
                    "unknown anchor {other:?}; expected bbox-center or origin"
                )));
            }
        };
        RoomPlacementTarget::Free {
            x_mm: a.x_mm,
            y_mm: a.y_mm,
            rotation_deg: a.rotate_deg,
            anchor,
        }
    };

    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let mut plan = match open_plan(&path) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let placed = match edit::place_room_with_assets_and_options(
        &mut plan,
        fragment,
        a.level.as_deref(),
        target,
        a.dry_run,
        &crate::label(&path),
        None,
        a.prefer_parametric,
    ) {
        Ok(p) => p,
        Err(e) => return Ok(CallToolResult::command_error(&e)),
    };
    if !a.dry_run {
        if let Err(r) = save_plan(&mut plan) {
            return Ok(r);
        }
    }
    Ok(with_warnings(json!(placed), &plan))
}

// ------------------------------------------------------------ plan_new / plan_undo / plan_export

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathOnlyArgs {
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanNewArgs {
    path: Option<String>,
    #[serde(default)]
    force: bool,
}

fn tool_plan_new(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: PlanNewArgs = parse_args(args)?;
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    match crate::cmd_new(&path, a.force) {
        Ok(msg) => Ok(CallToolResult::json(&json!({
            "path": path.display().to_string(),
            "message": msg,
        }))),
        Err(e) => Ok(cli_err_result(e)),
    }
}

fn tool_plan_undo(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: PathOnlyArgs = parse_args(args)?;
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    match crate::cmd_undo(&path) {
        Ok(msg) => Ok(CallToolResult::json(&json!({ "message": msg }))),
        Err(e) => Ok(cli_err_result(e)),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanExportArgs {
    path: Option<String>,
    format: String,
    out_path: String,
    level: Option<String>,
    #[serde(default)]
    review: bool,
    #[serde(default = "default_png_scale")]
    scale: f64,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    labels: Option<String>,
}

/// Refuses when `out_path` points to the same file as `source_path` (directly,
/// through symlinks, or via hard links), preventing exports from destroying the
/// editable `.domo` source plan.
fn refuse_same_file(
    source_path: &Path,
    out_path: &Path,
) -> std::result::Result<(), CallToolResult> {
    if source_path == out_path {
        return Err(CallToolResult::error(format!(
            "refusing to overwrite source plan {} with exported output",
            source_path.display()
        )));
    }
    if let (Ok(src_canon), Ok(out_canon)) = (
        std::fs::canonicalize(source_path),
        std::fs::canonicalize(out_path),
    ) {
        if src_canon == out_canon {
            return Err(CallToolResult::error(format!(
                "refusing to overwrite source plan {} via alias {}",
                source_path.display(),
                out_path.display()
            )));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(src_meta), Ok(out_meta)) =
            (std::fs::metadata(source_path), std::fs::metadata(out_path))
        {
            if src_meta.dev() == out_meta.dev() && src_meta.ino() == out_meta.ino() {
                return Err(CallToolResult::error(format!(
                    "refusing to overwrite source plan {} via linked path {}",
                    source_path.display(),
                    out_path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Allocates a unique sibling temporary path in `out`'s parent directory so
/// exports can be written safely and atomically renamed into place without
/// truncating any hard-linked source file on any platform. Rejects directory or
/// symlink destinations and verifies the temp path stays inside `config.root`.
fn sibling_temp_path(
    config: &McpConfig,
    out: &Path,
) -> std::result::Result<std::path::PathBuf, CallToolResult> {
    if let Ok(meta) = std::fs::symlink_metadata(out) {
        if meta.is_dir() {
            return Err(CallToolResult::error(format!(
                "export destination {} is a directory",
                out.display()
            )));
        }
        if meta.file_type().is_symlink() {
            return Err(CallToolResult::error(format!(
                "refusing to export onto symlink destination {}",
                out.display()
            )));
        }
    }
    let Some(stem) = out.file_name().and_then(|n| n.to_str()) else {
        return Err(CallToolResult::error(format!(
            "export destination {} must name a file",
            out.display()
        )));
    };
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let unique = Uuid::now_v7();
    let candidate = parent.join(format!(".{stem}.{unique}.tmp"));
    if let Some(root) = &config.root {
        let Some(candidate_str) = candidate.to_str() else {
            return Err(CallToolResult::error(
                "export temporary path is not valid UTF-8",
            ));
        };
        let checked = config
            .resolve_path(Some(candidate_str), false)
            .map_err(cli_err_result)?;
        if !checked.starts_with(root) {
            return Err(CallToolResult::error(format!(
                "export destination {} must reside inside configured --root",
                out.display()
            )));
        }
        return Ok(checked);
    }
    Ok(candidate)
}

fn tool_plan_export(config: &McpConfig, args: Value) -> Result<CallToolResult, DispatchError> {
    let a: PlanExportArgs = parse_args(args)?;
    let options = parse_mcp_view_options(a.view.as_deref(), a.labels.as_deref())?;
    let path = match resolve_plan_path(config, a.path.as_deref()) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let out = match resolve_explicit_path(config, &a.out_path) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    if let Err(r) = refuse_same_file(&path, &out) {
        return Ok(r);
    }
    let tmp = match sibling_temp_path(config, &out) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let result = match a.format.as_str() {
        "svg" => crate::cmd_export_svg_with_options(&path, &tmp, a.level.as_deref(), &options),
        "png" => crate::cmd_export_png_with_options(
            &path,
            &tmp,
            a.level.as_deref(),
            a.scale,
            a.review,
            &options,
        ),
        "usdz" => crate::cmd_export_usdz(&path, &tmp),
        other => {
            return Err(DispatchError::InvalidArguments(format!(
                "unsupported export format {other:?}; expected svg, png, or usdz"
            )));
        }
    };
    match result {
        Ok(msg) => {
            if let Err(e) = std::fs::rename(&tmp, &out) {
                let _ = std::fs::remove_file(&tmp);
                return Ok(CallToolResult::error(format!(
                    "could not move exported output to {}: {e}",
                    out.display()
                )));
            }
            Ok(CallToolResult::json(&json!({
                "format": a.format,
                "outPath": out.display().to_string(),
                "message": msg.replace(&tmp.display().to_string(), &out.display().to_string()),
            })))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(cli_err_result(e))
        }
    }
}
