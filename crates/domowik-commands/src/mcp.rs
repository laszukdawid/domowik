//! Transport-agnostic Model Context Protocol (MCP) types, JSON-RPC 2.0 framing,
//! shared semantic batch execution, and drafting prompts.
//!
//! Shared between the local stdio server (`domowik mcp` in `domowik-cli`) and
//! any hosted MCP transport (such as Streamable HTTP in a plan service).
//! Keeps zero external dependencies beyond `serde` and `serde_json`.

use crate::clearance::{self, ClearanceReport};
use crate::edit::{
    self, NewOpening, NewRoom, OpeningChanges, Orientation, Placement, RoomChanges,
    WallFinishRegionChanges,
};
use crate::{levels, refs, CommandError, Result};
use domowik_container::Plan;
use domowik_edit::architecture::{self as arch_edit, StairFields, StairRequest, UpperEdge};
use domowik_edit::level_align::{AlignLevelCorrespondence, AlignLevelRequest};
use domowik_edit::{FieldEdit, LevelFields};
use domowik_format::appearance::{self as fmt_appearance, DoorStyle, RgbColor};
use domowik_format::finishes::{SurfaceFinishSpec, WallFinishRegion};
use domowik_format::layout::AssetRole;
use domowik_format::{
    ConnectionEndpoint, Document, Hinge, OpeningKind, OpeningMechanism, Point, Side, WindowSill,
};
use domowik_geometry::clearance::{
    CandidatePlacement, DEFAULT_ASSET_HEIGHT_MM, DEFAULT_WALKWAY_THRESHOLD_MM,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

/// Latest MCP protocol revision this server advertises.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";

/// MCP protocol revisions accepted during `initialize` negotiation (newest first).
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Negotiates a protocol version with the client per MCP lifecycle rules:
/// echo back the client's requested version when supported, otherwise reply
/// with [`LATEST_PROTOCOL_VERSION`].
pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested {
        for &supported in SUPPORTED_PROTOCOL_VERSIONS {
            if supported == req {
                return supported;
            }
        }
    }
    LATEST_PROTOCOL_VERSION
}

// ----------------------------------------------------------------- JSON-RPC 2.0

pub const JSONRPC_VERSION: &str = "2.0";

pub const PARSE_ERROR: i32 = -32700;
pub const INVALID_REQUEST: i32 = -32600;
pub const METHOD_NOT_FOUND: i32 = -32601;
pub const INVALID_PARAMS: i32 = -32602;
pub const INTERNAL_ERROR: i32 = -32603;

/// Incoming JSON-RPC 2.0 request or notification.
#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

/// Outgoing JSON-RPC 2.0 response.
#[derive(Debug, Clone, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

/// JSON-RPC 2.0 error object.
#[derive(Debug, Clone, Serialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION,
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, code: i32, message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION,
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data,
            }),
        }
    }
}

// ----------------------------------------------------------------- MCP payloads

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmptyCapability {}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCapabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<EmptyCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompts: Option<EmptyCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resources: Option<EmptyCapability>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: &'static str,
    pub capabilities: ServerCapabilities,
    pub server_info: ServerInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolAnnotations {
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

impl ToolAnnotations {
    pub const fn read_only() -> Self {
        Self {
            read_only_hint: true,
            destructive_hint: false,
            idempotent_hint: true,
            open_world_hint: false,
        }
    }

    pub const fn additive() -> Self {
        Self {
            read_only_hint: false,
            destructive_hint: false,
            idempotent_hint: false,
            open_world_hint: false,
        }
    }

    pub const fn mutating() -> Self {
        Self {
            read_only_hint: false,
            destructive_hint: false,
            idempotent_hint: true,
            open_world_hint: false,
        }
    }

    pub const fn destructive() -> Self {
        Self {
            read_only_hint: false,
            destructive_hint: true,
            idempotent_hint: false,
            open_world_hint: false,
        }
    }

    pub const fn destructive_idempotent() -> Self {
        Self {
            read_only_hint: false,
            destructive_hint: true,
            idempotent_hint: true,
            open_world_hint: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ToolAnnotations>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallToolResult {
    pub content: Vec<ContentBlock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

impl CallToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::Text { text: text.into() }],
            is_error: None,
        }
    }

    pub fn json<T: Serialize>(value: &T) -> Self {
        let text = serde_json::to_string_pretty(value)
            .unwrap_or_else(|e| format!("{{\"error\":\"serialization failed: {e}\"}}"));
        Self::text(text)
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::Text {
                text: message.into(),
            }],
            is_error: Some(true),
        }
    }

    pub fn command_error(err: &CommandError) -> Self {
        let payload = if err.candidates.is_empty() {
            json!({
                "error": err.kind,
                "message": err.message,
            })
        } else {
            json!({
                "error": err.kind,
                "message": err.message,
                "candidates": err.candidates,
            })
        };
        Self {
            content: vec![ContentBlock::Text {
                text: serde_json::to_string_pretty(&payload)
                    .unwrap_or_else(|_| err.message.clone()),
            }],
            is_error: Some(true),
        }
    }

    pub fn image_with_summary(png_bytes: &[u8], summary: impl Into<String>) -> Self {
        Self {
            content: vec![
                ContentBlock::Text {
                    text: summary.into(),
                },
                ContentBlock::Image {
                    data: encode_base64(png_bytes),
                    mime_type: "image/png".to_owned(),
                },
            ],
            is_error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptArgument {
    pub name: String,
    pub description: String,
    pub required: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<PromptArgument>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptMessage {
    pub role: &'static str,
    pub content: ContentBlock,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetPromptResult {
    pub description: String,
    pub messages: Vec<PromptMessage>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub uri: String,
    pub name: String,
    pub description: String,
    pub mime_type: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceContents {
    pub uri: String,
    pub mime_type: String,
    pub text: String,
}

// ------------------------------------------------------------ Drafting prompts

/// Concise server instructions returned in `initialize`.
pub fn drafting_instructions() -> &'static str {
    "Domowik floor-plan MCP server. Rules: \
     (1) Millimetres everywhere (+X east, +Y north). \
     (2) Walls use centre lines: add half of each bounding wall's thickness to clear interior spans (defaults: 200 mm outer, 120 mm interior). \
     (3) Touching walls auto-join/split; closed rings auto-detect rooms. \
     (4) Reference walls/openings by point 'X,Y', 6-hex short ID (no '#'), or UUID (never reuse positional numbers after splits). \
     (5) Use wall_edit for precise wall moves, furniture_edit for furniture/appliances, plan_edit for atomic multi-step edits, and plan_inspect + plan_render_png (review mode) to verify visually. \
     (6) Read resource domowik://guide/commands for the full plan_edit command field table."
}

/// Complete field reference for `plan_edit` commands, served on demand via the
/// `domowik://guide/commands` MCP resource (zero upfront token cost).
pub fn command_reference_markdown() -> &'static str {
    "# Domowik `plan_edit` Command Reference\n\
\n\
Pass an ordered `commands` array to `plan_edit`. Every object has a `type` field\n\
and camelCase fields. When `stop_on_error` is `true` (default), any failure leaves\n\
the plan untouched.\n\
\n\
## Levels\n\
- `level.add`: `{ \"type\": \"level.add\", \"name\": \"Upper\", \"elevationMm\": 2800 }`\n\
- `level.set`: `{ \"type\": \"level.set\", \"level\": \"Level 1\", \"name\"?, \"elevationMm\"?, \"floorThicknessMm\"?, \"wallHeightMm\"?, \"ceilingHeightMm\"? }`\n\
- `level.order`: `{ \"type\": \"level.order\", \"levels\": [\"Upper\", \"Level 1\"] }`\n\
- `level.align`: `{ \"type\": \"level.align\", \"movingLevel\": \"Level 2\", \"referenceLevel\": \"Level 1\", \"correspondence\": { \"kind\": \"twoPoint\", \"movingAMm\": [x,y], \"movingBMm\": [x,y], \"referenceAMm\": [x,y], \"referenceBMm\": [x,y] }, \"elevationDeltaMm\": 2700, \"dryRun\": false }`\n\
- `level.remove`: `{ \"type\": \"level.remove\", \"level\": \"Upper\" }` (empty, unreferenced, non-last level only)\n\
\n\
## Walls (prefer `wall_edit` for single high-precision moves)\n\
- `wall.add`: `{ \"type\": \"wall.add\", \"startMm\": [0,0], \"endMm\": [4000,0], \"thicknessMm\"?: 120, \"heightMm\"?, \"level\"? }`\n\
- `wall.set`: `{ \"type\": \"wall.set\", \"wall\": \"2000,0\", \"startMm\"?, \"endMm\"?, \"thicknessMm\"?, \"heightMm\"? }`\n\
- `wall.remove`: `{ \"type\": \"wall.remove\", \"wall\": \"2000,0\" }`\n\
- `wall.reverse`: `{ \"type\": \"wall.reverse\", \"wall\": \"2000,0\" }`\n\
- `wall.detach`: `{ \"type\": \"wall.detach\", \"wall\": \"2000,0\", \"end\": \"start\"|\"end\" }`\n\
\n\
## Openings & Window Sills\n\
- `opening.add`: `{ \"type\": \"opening.add\", \"wall\": \"2000,0\", \"kind\": \"door\"|\"window\", \"offsetMm\"?, \"at\"?, \"widthMm\"?: 900, \"heightMm\"?, \"sillMm\"?: 900, \"hinge\"?: \"near-start\"|\"near-end\", \"opensToward\"?: \"left\"|\"right\", \"swingDeg\"?, \"mechanism\"?: \"hinged\"|\"sliding\"|\"side-hung\"|\"double-swing\"|\"lift\" }`\n\
- `opening.set`: `{ \"type\": \"opening.set\", \"opening\": \"...\", ...same optional fields }`\n\
- `opening.remove`: `{ \"type\": \"opening.remove\", \"opening\": \"...\" }`\n\
- `window_sill.set`: `{ \"type\": \"window_sill.set\", \"window\": \"...\", \"clear\"?: false, \"leftMm\"?: 50, \"rightMm\"?: 50, \"sideExtensionMm\"?: 30, \"thicknessMm\"?: 30, \"color\"?: \"#EFECE6\" }`\n\
\n\
## Rooms\n\
- `room.add`: `{ \"type\": \"room.add\", \"seedMm\": [2000,1500], \"name\"?: \"Kitchen\", \"level\"?, \"floorStyle\"?, \"ceilingStyle\"? }`\n\
- `room.set`: `{ \"type\": \"room.set\", \"room\": \"<shortId|uuid|recordNumber>\", \"seedMm\"?, \"name\"?: string|null, \"floorStyle\"?: string|null, \"ceilingStyle\"?: string|null, \"level\"? }`\n\
- `room.remove`: `{ \"type\": \"room.remove\", \"room\": \"<shortId|uuid|recordNumber>\" }`\n\
\n\
## Stairs\n\
- `stair.add`: `{ \"type\": \"stair.add\", \"name\"?: \"Stairs\", \"lowerLevel\": \"Level 1\", \"upperLevel\": \"Upper\", \"lowerMm\": [1000,1000], \"upperMm\": [3600,1000], \"widthMm\": 1000, \"risers\": 14, \"guardHeightMm\"?: 0, \"cutUpperFloor\"?: false }`\n\
- `stair.from_room`: `{ \"type\": \"stair.from_room\", \"room\": \"Stairwell\", \"lowerLevel\": \"Level 1\", \"upperEdge\": \"east\"|\"west\"|\"north\"|\"south\", \"goingMm\": 260, \"risers\": 14, \"guardHeightMm\"?: 0 }`\n\
- `stair.set`: `{ \"type\": \"stair.set\", \"staircase\": \"Stairs\", \"name\"?, \"widthMm\"?, \"risers\"?, \"guardHeightMm\"?, \"startElevationMm\"?, \"endElevationMm\"? }`\n\
- `stair.remove`: `{ \"type\": \"stair.remove\", \"staircase\": \"Stairs\" }`\n\
\n\
## Construction\n\
- `construction.add_bulkhead`: `{ \"type\": \"construction.add_bulkhead\", \"name\": \"Kitchen bulkhead\", \"level\"?, \"startMm\": [0,0], \"endMm\": [3000,0], \"widthMm\": 600, \"dropMm\": 300, \"ceilingHeightMm\"?, \"color\"?: \"#F2F0EB\" }`\n\
\n\
## Support Attachments\n\
- `asset.attach_support`: `{ \"type\": \"asset.attach_support\", \"child\": \"...\", \"host\": \"...\", \"surface\"?: \"top\", \"clearanceMm\"?: 0, \"localPositionMm\"?: [x,y], \"localRotationDeg\"?: 0 }`\n\
- `asset.detach_support`: `{ \"type\": \"asset.detach_support\", \"child\": \"...\" }`\n\
\n\
## Appearance & Colors\n\
- `color.wall`: `{ \"type\": \"color.wall\", \"wall\": \"2000,0\", \"color\"?: \"#D8CDB7\", \"side\"?: \"left\"|\"right\", \"reset\"?: false }`\n\
- `color.room`: `{ \"type\": \"color.room\", \"room\": \"Kitchen\", \"color\"?: \"#D8CDB7\", \"reset\"?: false }`\n\
- `color.door`: `{ \"type\": \"color.door\", \"door\": \"...\", \"color\"?: \"#F2F0E8\"|\"original\", \"style\"?: \"solid\"|\"glass\", \"reset\"?: false }`\n\
- `color.asset`: `{ \"type\": \"color.asset\", \"asset\": \"...\", \"materials\"?: [\"gltf:0=#F2F0E8\"], \"reset\"?: false }` (local CLI MCP)\n\
\n\
## Native Floor & Wall Finishes\n\
- `floor_finish_zone.add`: `{ \"type\": \"floor_finish_zone.add\", \"room\": \"Kitchen\", \"id\"?: \"<uuid>\", \"verticesMm\": [[0,0],[2400,0],[2400,3000],[0,3000]], \"finish\": { \"pattern\": \"ceramic-tile\", \"baseColor\": \"#DCD8CE\", \"moduleMm\"?: [600,600], \"groutMm\"?: 3, \"groutColor\"?: \"#B8B4AA\", \"rotationDeg\"?: 0, \"roughness\"?: 0.32, \"seed\"?: 0, \"palette\"?: [] } }`\n\
- `floor_finish_zone.update`: `{ \"type\": \"floor_finish_zone.update\", \"room\": \"Kitchen\", \"zone\": \"<shortId|uuid>\", \"verticesMm\"?, \"finish\"? }`\n\
- `floor_finish_zone.remove`: `{ \"type\": \"floor_finish_zone.remove\", \"room\": \"Kitchen\", \"zone\": \"<shortId|uuid>\" }`\n\
- `wall_finish_region.add`: `{ \"type\": \"wall_finish_region.add\", \"wall\": \"2000,0\", \"id\"?: \"<uuid>\", \"side\": \"left\"|\"right\", \"startMm\": 300, \"endMm\": 2850, \"bottomMm\": 915, \"topMm\": 1450, \"finish\": { \"pattern\": \"mosaic-linear\", \"baseColor\": \"#D9CFC1\", ... } }`\n\
- `wall_finish_region.update`: `{ \"type\": \"wall_finish_region.update\", \"wall\": \"2000,0\", \"region\": \"<shortId|uuid>\", \"side\"?, \"startMm\"?, \"endMm\"?, \"bottomMm\"?, \"topMm\"?, \"finish\"? }`\n\
- `wall_finish_region.remove`: `{ \"type\": \"wall_finish_region.remove\", \"wall\": \"2000,0\", \"region\": \"<shortId|uuid>\" }`\n\
\n\
## Within-Batch History\n\
- `undo` / `redo`: `{ \"type\": \"undo\" }` / `{ \"type\": \"redo\" }` (session-local to earlier steps in the same `plan_edit` call; use `plan_undo` to undo the last persisted batch).\n"
}

/// Full structured prompt for drafting a floor plan from measurements or photos.
pub fn draft_floor_plan_prompt(plan_ref: Option<&str>) -> GetPromptResult {
    let target = match plan_ref {
        Some(p) if !p.trim().is_empty() => format!("Target plan: `{}`.\n\n", p.trim()),
        _ => String::new(),
    };
    let text = format!(
        "{target}Follow this Domowik drafting workflow:\n\
         1. Units & coordinates: millimetres everywhere (+X east, +Y north; origin at one outer corner).\n\
         2. Centre lines: owners measure clear interior spans. Convert to centre-line distance by adding \
            half of each bounding wall's thickness (default assumptions if unknown: 200 mm outer, 120 mm interior, \
            2500 mm ceiling height). Never present assumed values as measured.\n\
         3. Opening centres: convert corner-to-frame distances to a centre point on the wall centre line: \
            centre = corner wall interior face + measured distance + opening width / 2.\n\
         4. Stable references: wall/opening numbers change after splits. Reference walls and openings by \
            a point \"X,Y\" on them, their 6-hex-char short ID (without '#'), or full UUID.\n\
         5. Draft order: create plan (if new) -> outer walls -> interior walls -> openings -> door swing/hinge -> \
            room labels. Prefer `plan_batch` to apply a cohesive set of edits atomically.\n\
         6. Verify: run `plan_check` (resolve warnings intentionally; do not blindly apply candidates), \
            verify room areas and opening centres in `plan_info`, then call `plan_render_png` (review=true) \
            to visually inspect wall IDs, lengths, openings, and scale bar.\n\
         7. Report clearly which dimensions were measured by the owner vs. assumed."
    );
    GetPromptResult {
        description: "Domowik floor-plan drafting conventions and verification workflow".to_owned(),
        messages: vec![PromptMessage {
            role: "user",
            content: ContentBlock::Text { text },
        }],
    }
}

// --------------------------------------------------- Flexible enum parsers

/// Parses a wall/opening side (`left`, `right`, `Left`, `Right`).
pub fn parse_side(raw: &str) -> Result<Side> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" => Ok(Side::Left),
        "right" => Ok(Side::Right),
        other => Err(CommandError::usage(format!(
            "unknown side {other:?}; expected \"left\" or \"right\""
        ))),
    }
}

/// Parses a door/window hinge (`near-start`, `nearStart`, `near-end`, `nearEnd`).
pub fn parse_hinge(raw: &str) -> Result<Hinge> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "near-start" | "nearstart" | "near_start" => Ok(Hinge::NearStart),
        "near-end" | "nearend" | "near_end" => Ok(Hinge::NearEnd),
        other => Err(CommandError::usage(format!(
            "unknown hinge {other:?}; expected \"near-start\" or \"near-end\""
        ))),
    }
}

/// Parses an opening kind (`door` or `window`).
pub fn parse_opening_kind(raw: &str) -> Result<OpeningKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "door" => Ok(OpeningKind::Door),
        "window" => Ok(OpeningKind::Window),
        other => Err(CommandError::usage(format!(
            "unknown opening kind {other:?}; expected \"door\" or \"window\""
        ))),
    }
}

/// Parses an opening mechanism, accepting both CLI spellings (`hinged`, `sliding`,
/// `garage`, `side-hung`, `double-swing`, `lift`) and format camelCase spellings
/// (`doorHinged`, `doorSliding`, `doorGarage`, `windowSideHung`, `windowDoubleSwing`, `windowLift`).
pub fn parse_mechanism(raw: &str) -> Result<OpeningMechanism> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "hinged" | "doorhinged" | "door-hinged" | "door_hinged" => Ok(OpeningMechanism::DoorHinged),
        "sliding" | "doorsliding" | "door-sliding" | "door_sliding" => {
            Ok(OpeningMechanism::DoorSliding)
        }
        "garage" | "doorgarage" | "door-garage" | "door_garage" | "overhead" | "dooroverhead"
        | "door-overhead" | "door_overhead" => Ok(OpeningMechanism::DoorGarage),
        "side-hung" | "sidehung" | "windowsidehung" | "window-side-hung" | "window_side_hung" => {
            Ok(OpeningMechanism::WindowSideHung)
        }
        "double-swing" | "doubleswing" | "windowdoubleswing" | "window-double-swing"
        | "window_double_swing" => Ok(OpeningMechanism::WindowDoubleSwing),
        "lift" | "windowlift" | "window-lift" | "window_lift" => Ok(OpeningMechanism::WindowLift),
        other => Err(CommandError::usage(format!(
            "unknown mechanism {other:?}; expected hinged, sliding, garage, side-hung, double-swing, or lift"
        ))),
    }
}

/// Parses wall endpoint (`start` or `end`) into `is_end: bool`.
pub fn parse_wall_end(raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "start" => Ok(false),
        "end" => Ok(true),
        other => Err(CommandError::usage(format!(
            "unknown wall end {other:?}; expected \"start\" or \"end\""
        ))),
    }
}

/// Parses a semantic [`AssetRole`] (accepts camelCase and kebab/snake-case).
pub fn parse_asset_role(raw: &str) -> Result<AssetRole> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "furniture" => Ok(AssetRole::Furniture),
        "rug" => Ok(AssetRole::Rug),
        "switch" => Ok(AssetRole::Switch),
        "receptacle" | "outlet" => Ok(AssetRole::Receptacle),
        "lampceiling" | "lamp-ceiling" | "lamp_ceiling" => Ok(AssetRole::LampCeiling),
        "lampwall" | "lamp-wall" | "lamp_wall" => Ok(AssetRole::LampWall),
        "lampfloor" | "lamp-floor" | "lamp_floor" => Ok(AssetRole::LampFloor),
        "lamptable" | "lamp-table" | "lamp_table" => Ok(AssetRole::LampTable),
        "radiator" => Ok(AssetRole::Radiator),
        "thermostat" => Ok(AssetRole::Thermostat),
        "curtain" => Ok(AssetRole::Curtain),
        "decor" => Ok(AssetRole::Decor),
        other => Err(CommandError::usage(format!(
            "unknown asset role {other:?}; expected furniture, rug, switch, receptacle, \
             lamp-ceiling, lamp-wall, lamp-floor, lamp-table, radiator, thermostat, curtain, or decor"
        ))),
    }
}

// --------------------------------------------------- Shared semantic batch API

/// FORMAT-SPEC §9.3 row L19: display strings are at most 1,024 bytes.
const MAX_STRING_BYTES: usize = 1024;

/// `null` clears, absent keeps, a value sets.
fn deserialize_nullable_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

fn field_edit(value: Option<Option<String>>) -> FieldEdit<String> {
    match value {
        None => FieldEdit::Keep,
        Some(None) => FieldEdit::Clear,
        Some(Some(v)) => FieldEdit::Set(v),
    }
}

/// Tagged semantic drafting command used by `plan_batch` (and compatible with
/// the hosted service's command vocabulary).
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum BatchCommand {
    #[serde(rename = "level.add")]
    LevelAdd { name: String, elevation_mm: f64 },
    #[serde(rename = "level.set")]
    LevelSet {
        level: String,
        name: Option<String>,
        elevation_mm: Option<f64>,
        floor_thickness_mm: Option<f64>,
        wall_height_mm: Option<f64>,
        ceiling_height_mm: Option<f64>,
    },
    #[serde(rename = "level.order")]
    LevelOrder { levels: Vec<String> },
    #[serde(rename = "level.remove")]
    LevelRemove { level: String },
    #[serde(rename = "level.align")]
    LevelAlign {
        moving_level: String,
        reference_level: String,
        correspondence: AlignLevelCorrespondence,
        elevation_delta_mm: Option<f64>,
        #[serde(default)]
        dry_run: bool,
    },
    #[serde(rename = "wall.add")]
    WallAdd {
        start_mm: [f64; 2],
        end_mm: [f64; 2],
        thickness_mm: Option<f64>,
        height_mm: Option<f64>,
        level: Option<String>,
    },
    #[serde(rename = "wall.set")]
    WallSet {
        wall: String,
        start_mm: Option<[f64; 2]>,
        end_mm: Option<[f64; 2]>,
        thickness_mm: Option<f64>,
        height_mm: Option<f64>,
    },
    #[serde(rename = "wall.remove")]
    WallRemove { wall: String },
    #[serde(rename = "wall.reverse")]
    WallReverse { wall: String },
    #[serde(rename = "wall.detach")]
    WallDetach { wall: String, end: String },
    #[serde(rename = "opening.add")]
    OpeningAdd {
        wall: String,
        kind: String,
        offset_mm: Option<f64>,
        at: Option<f64>,
        width_mm: Option<f64>,
        height_mm: Option<f64>,
        sill_mm: Option<f64>,
        hinge: Option<String>,
        opens_toward: Option<String>,
        swing_deg: Option<f64>,
        mechanism: Option<String>,
    },
    #[serde(rename = "opening.set")]
    OpeningSet {
        opening: String,
        offset_mm: Option<f64>,
        at: Option<f64>,
        width_mm: Option<f64>,
        height_mm: Option<f64>,
        sill_mm: Option<f64>,
        hinge: Option<String>,
        opens_toward: Option<String>,
        swing_deg: Option<f64>,
        mechanism: Option<String>,
    },
    #[serde(rename = "opening.remove")]
    OpeningRemove { opening: String },
    #[serde(rename = "window_sill.set")]
    WindowSillSet {
        window: String,
        #[serde(default)]
        clear: bool,
        left_mm: Option<f64>,
        right_mm: Option<f64>,
        side_extension_mm: Option<f64>,
        thickness_mm: Option<f64>,
        color: Option<String>,
    },
    #[serde(rename = "room.add")]
    RoomAdd {
        seed_mm: [f64; 2],
        name: Option<String>,
        level: Option<String>,
        floor_style: Option<String>,
        ceiling_style: Option<String>,
    },
    #[serde(rename = "room.set")]
    RoomSet {
        room: String,
        seed_mm: Option<[f64; 2]>,
        #[serde(default, deserialize_with = "deserialize_nullable_string")]
        name: Option<Option<String>>,
        #[serde(default, deserialize_with = "deserialize_nullable_string")]
        floor_style: Option<Option<String>>,
        #[serde(default, deserialize_with = "deserialize_nullable_string")]
        ceiling_style: Option<Option<String>>,
        level: Option<String>,
    },
    #[serde(rename = "room.remove")]
    RoomRemove { room: String },
    #[serde(rename = "stair.add")]
    StairAdd {
        name: Option<String>,
        lower_level: String,
        upper_level: String,
        lower_mm: [f64; 2],
        upper_mm: [f64; 2],
        width_mm: f64,
        risers: u16,
        #[serde(default)]
        guard_height_mm: f64,
        #[serde(default)]
        cut_upper_floor: bool,
    },
    #[serde(rename = "stair.from_room")]
    StairFromRoom {
        room: String,
        lower_level: String,
        upper_edge: String,
        going_mm: f64,
        risers: u16,
        #[serde(default)]
        guard_height_mm: f64,
    },
    #[serde(rename = "stair.set")]
    StairSet {
        staircase: String,
        name: Option<String>,
        width_mm: Option<f64>,
        risers: Option<u16>,
        guard_height_mm: Option<f64>,
        start_elevation_mm: Option<f64>,
        end_elevation_mm: Option<f64>,
    },
    #[serde(rename = "stair.remove")]
    StairRemove { staircase: String },
    #[serde(rename = "construction.add_bulkhead")]
    ConstructionAddBulkhead {
        name: String,
        level: Option<String>,
        start_mm: [f64; 2],
        end_mm: [f64; 2],
        width_mm: f64,
        drop_mm: f64,
        ceiling_height_mm: Option<f64>,
        color: Option<String>,
    },
    #[serde(rename = "color.wall")]
    ColorWall {
        wall: String,
        color: Option<String>,
        side: Option<String>,
        #[serde(default)]
        reset: bool,
    },
    #[serde(rename = "color.room")]
    ColorRoom {
        room: String,
        color: Option<String>,
        #[serde(default)]
        reset: bool,
    },
    #[serde(rename = "color.door")]
    ColorDoor {
        door: String,
        color: Option<String>,
        style: Option<String>,
        #[serde(default)]
        reset: bool,
    },
    #[serde(rename = "asset.attach_support")]
    AssetAttachSupport {
        child: String,
        host: String,
        surface: Option<String>,
        #[serde(default)]
        clearance_mm: f64,
        local_position_mm: Option<[f64; 2]>,
        local_rotation_deg: Option<f64>,
    },
    #[serde(rename = "asset.detach_support")]
    AssetDetachSupport { child: String },
    #[serde(rename = "floor_finish_zone.add")]
    FloorFinishZoneAdd {
        room: String,
        id: Option<Uuid>,
        vertices_mm: Vec<[f64; 2]>,
        finish: SurfaceFinishSpec,
    },
    #[serde(rename = "floor_finish_zone.update")]
    FloorFinishZoneUpdate {
        room: String,
        zone: String,
        vertices_mm: Option<Vec<[f64; 2]>>,
        finish: Option<SurfaceFinishSpec>,
    },
    #[serde(rename = "floor_finish_zone.remove")]
    FloorFinishZoneRemove { room: String, zone: String },
    #[serde(rename = "wall_finish_region.add")]
    WallFinishRegionAdd {
        wall: String,
        id: Option<Uuid>,
        side: String,
        start_mm: f64,
        end_mm: f64,
        bottom_mm: f64,
        top_mm: f64,
        finish: SurfaceFinishSpec,
    },
    #[serde(rename = "wall_finish_region.update")]
    WallFinishRegionUpdate {
        wall: String,
        region: String,
        side: Option<String>,
        start_mm: Option<f64>,
        end_mm: Option<f64>,
        bottom_mm: Option<f64>,
        top_mm: Option<f64>,
        finish: Option<SurfaceFinishSpec>,
    },
    #[serde(rename = "wall_finish_region.remove")]
    WallFinishRegionRemove { wall: String, region: String },
    #[serde(rename = "undo")]
    Undo {},
    #[serde(rename = "redo")]
    Redo {},
}

impl BatchCommand {
    fn check_string_bounds(&self) -> Result<()> {
        let mut strings: Vec<&str> = Vec::new();
        match self {
            Self::LevelAdd { name, .. } => strings.push(name),
            Self::LevelSet { level, name, .. } => {
                strings.push(level);
                strings.extend(name.as_deref());
            }
            Self::LevelOrder { levels } => strings.extend(levels.iter().map(String::as_str)),
            Self::LevelRemove { level } => strings.push(level),
            Self::LevelAlign {
                moving_level,
                reference_level,
                ..
            } => {
                strings.push(moving_level);
                strings.push(reference_level);
            }
            Self::WallAdd { level, .. } => strings.extend(level.as_deref()),
            Self::WallSet { wall, .. } | Self::WallRemove { wall } | Self::WallReverse { wall } => {
                strings.push(wall)
            }
            Self::WallDetach { wall, end } => {
                strings.push(wall);
                strings.push(end);
            }
            Self::OpeningAdd {
                wall,
                kind,
                hinge,
                opens_toward,
                mechanism,
                ..
            } => {
                strings.push(wall);
                strings.push(kind);
                strings.extend(hinge.as_deref());
                strings.extend(opens_toward.as_deref());
                strings.extend(mechanism.as_deref());
            }
            Self::OpeningSet {
                opening,
                hinge,
                opens_toward,
                mechanism,
                ..
            } => {
                strings.push(opening);
                strings.extend(hinge.as_deref());
                strings.extend(opens_toward.as_deref());
                strings.extend(mechanism.as_deref());
            }
            Self::OpeningRemove { opening } => strings.push(opening),
            Self::WindowSillSet { window, color, .. } => {
                strings.push(window);
                strings.extend(color.as_deref());
            }
            Self::RoomAdd {
                name,
                level,
                floor_style,
                ceiling_style,
                ..
            } => {
                for s in [name, level, floor_style, ceiling_style] {
                    strings.extend(s.as_deref());
                }
            }
            Self::RoomSet {
                room,
                name,
                floor_style,
                ceiling_style,
                level,
                ..
            } => {
                strings.push(room);
                strings.extend(level.as_deref());
                for s in [name, floor_style, ceiling_style] {
                    if let Some(Some(v)) = s {
                        strings.push(v);
                    }
                }
            }
            Self::RoomRemove { room } => strings.push(room),
            Self::StairAdd {
                name,
                lower_level,
                upper_level,
                ..
            } => {
                strings.extend(name.as_deref());
                strings.push(lower_level);
                strings.push(upper_level);
            }
            Self::StairFromRoom {
                room,
                lower_level,
                upper_edge,
                ..
            } => {
                strings.push(room);
                strings.push(lower_level);
                strings.push(upper_edge);
            }
            Self::StairSet {
                staircase, name, ..
            } => {
                strings.push(staircase);
                strings.extend(name.as_deref());
            }
            Self::StairRemove { staircase } => strings.push(staircase),
            Self::ConstructionAddBulkhead {
                name, level, color, ..
            } => {
                strings.push(name);
                strings.extend(level.as_deref());
                strings.extend(color.as_deref());
            }
            Self::ColorWall {
                wall, color, side, ..
            } => {
                strings.push(wall);
                strings.extend(color.as_deref());
                strings.extend(side.as_deref());
            }
            Self::ColorRoom { room, color, .. } => {
                strings.push(room);
                strings.extend(color.as_deref());
            }
            Self::ColorDoor {
                door, color, style, ..
            } => {
                strings.push(door);
                strings.extend(color.as_deref());
                strings.extend(style.as_deref());
            }
            Self::AssetAttachSupport {
                child,
                host,
                surface,
                ..
            } => {
                strings.push(child);
                strings.push(host);
                strings.extend(surface.as_deref());
            }
            Self::AssetDetachSupport { child } => {
                strings.push(child);
            }
            Self::FloorFinishZoneAdd { room, finish, .. } => {
                strings.push(room);
                strings.push(&finish.base_color);
                strings.extend(finish.grout_color.as_deref());
                strings.extend(finish.palette.iter().map(String::as_str));
            }
            Self::FloorFinishZoneUpdate {
                room, zone, finish, ..
            } => {
                strings.push(room);
                strings.push(zone);
                if let Some(f) = finish {
                    strings.push(&f.base_color);
                    strings.extend(f.grout_color.as_deref());
                    strings.extend(f.palette.iter().map(String::as_str));
                }
            }
            Self::FloorFinishZoneRemove { room, zone } => {
                strings.push(room);
                strings.push(zone);
            }
            Self::WallFinishRegionAdd {
                wall, side, finish, ..
            } => {
                strings.push(wall);
                strings.push(side);
                strings.push(&finish.base_color);
                strings.extend(finish.grout_color.as_deref());
                strings.extend(finish.palette.iter().map(String::as_str));
            }
            Self::WallFinishRegionUpdate {
                wall,
                region,
                side,
                finish,
                ..
            } => {
                strings.push(wall);
                strings.push(region);
                strings.extend(side.as_deref());
                if let Some(f) = finish {
                    strings.push(&f.base_color);
                    strings.extend(f.grout_color.as_deref());
                    strings.extend(f.palette.iter().map(String::as_str));
                }
            }
            Self::WallFinishRegionRemove { wall, region } => {
                strings.push(wall);
                strings.push(region);
            }
            Self::Undo {} | Self::Redo {} => {}
        }
        if let Some(too_long) = strings.into_iter().find(|s| s.len() > MAX_STRING_BYTES) {
            return Err(CommandError::usage(format!(
                "string argument is {} bytes; maximum is {MAX_STRING_BYTES} bytes",
                too_long.len()
            )));
        }
        Ok(())
    }

    pub fn command_type(&self) -> &'static str {
        match self {
            Self::LevelAdd { .. } => "level.add",
            Self::LevelSet { .. } => "level.set",
            Self::LevelOrder { .. } => "level.order",
            Self::LevelRemove { .. } => "level.remove",
            Self::LevelAlign { .. } => "level.align",
            Self::WallAdd { .. } => "wall.add",
            Self::WallSet { .. } => "wall.set",
            Self::WallRemove { .. } => "wall.remove",
            Self::WallReverse { .. } => "wall.reverse",
            Self::WallDetach { .. } => "wall.detach",
            Self::OpeningAdd { .. } => "opening.add",
            Self::OpeningSet { .. } => "opening.set",
            Self::OpeningRemove { .. } => "opening.remove",
            Self::WindowSillSet { .. } => "window_sill.set",
            Self::RoomAdd { .. } => "room.add",
            Self::RoomSet { .. } => "room.set",
            Self::RoomRemove { .. } => "room.remove",
            Self::StairAdd { .. } => "stair.add",
            Self::StairFromRoom { .. } => "stair.from_room",
            Self::StairSet { .. } => "stair.set",
            Self::StairRemove { .. } => "stair.remove",
            Self::ConstructionAddBulkhead { .. } => "construction.add_bulkhead",
            Self::ColorWall { .. } => "color.wall",
            Self::ColorRoom { .. } => "color.room",
            Self::ColorDoor { .. } => "color.door",
            Self::AssetAttachSupport { .. } => "asset.attach_support",
            Self::AssetDetachSupport { .. } => "asset.detach_support",
            Self::FloorFinishZoneAdd { .. } => "floor_finish_zone.add",
            Self::FloorFinishZoneUpdate { .. } => "floor_finish_zone.update",
            Self::FloorFinishZoneRemove { .. } => "floor_finish_zone.remove",
            Self::WallFinishRegionAdd { .. } => "wall_finish_region.add",
            Self::WallFinishRegionUpdate { .. } => "wall_finish_region.update",
            Self::WallFinishRegionRemove { .. } => "wall_finish_region.remove",
            Self::Undo {} => "undo",
            Self::Redo {} => "redo",
        }
    }
}

fn placement_from(offset_mm: Option<f64>, at: Option<f64>) -> Result<Option<Placement>> {
    match (offset_mm, at) {
        (Some(_), Some(_)) => Err(CommandError::usage("pass either offsetMm or at, not both")),
        (Some(mm), None) => Ok(Some(Placement::OffsetMm(mm))),
        (None, Some(u)) => Ok(Some(Placement::Fraction(u))),
        (None, None) => Ok(None),
    }
}

fn orientation_from(
    hinge: Option<&str>,
    opens_toward: Option<&str>,
    swing_deg: Option<f64>,
    mechanism: Option<&str>,
) -> Result<Orientation> {
    Ok(Orientation {
        hinge: hinge.map(parse_hinge).transpose()?,
        opens_toward: opens_toward.map(parse_side).transpose()?,
        swing_deg,
        mechanism: mechanism.map(parse_mechanism).transpose()?,
    })
}

/// Executes one [`BatchCommand`] on an open [`Plan`], returning its structured
/// JSON result. Does not save the plan.
pub fn execute_batch_command(
    plan: &mut Plan,
    cmd: BatchCommand,
    plan_label: &str,
) -> Result<Value> {
    cmd.check_string_bounds()?;
    let value = match cmd {
        BatchCommand::LevelAdd { name, elevation_mm } => {
            serde_json::to_value(edit::add_level(plan, &name, elevation_mm, plan_label)?)
        }
        BatchCommand::LevelSet {
            level,
            name,
            elevation_mm,
            floor_thickness_mm,
            wall_height_mm,
            ceiling_height_mm,
        } => {
            let fields = LevelFields {
                name,
                elevation_mm,
                floor_thickness_mm,
                default_wall_height_mm: wall_height_mm,
                default_ceiling_height_mm: ceiling_height_mm,
            };
            serde_json::to_value(edit::set_level(plan, &level, &fields, plan_label)?)
        }
        BatchCommand::LevelOrder { levels: names } => {
            if names.is_empty() {
                return Err(CommandError::usage(
                    "give every level name, top of the list first",
                ));
            }
            let ids = {
                let doc = plan.document();
                let mut ids = Vec::with_capacity(names.len());
                for name in &names {
                    let count = doc.levels.iter().filter(|l| &l.name == name).count();
                    let id = match count {
                        1 => doc.levels.iter().find(|l| &l.name == name).unwrap().id,
                        0 => {
                            return Err(CommandError::not_found(format!(
                                "no level named {name:?} in {plan_label}; available: {}",
                                levels::level_list(doc)
                            )));
                        }
                        _ => {
                            return Err(CommandError::usage(format!(
                                "multiple levels are named {name:?}; rename one first"
                            )));
                        }
                    };
                    if ids.contains(&id) {
                        return Err(CommandError::usage(format!(
                            "level {name:?} is listed more than once"
                        )));
                    }
                    ids.push(id);
                }
                ids
            };
            let ops = domowik_edit::reorder_levels_operations(plan.document(), &ids)?;
            let batch_id = commit_ops(plan, ops)?;
            Ok(json!({ "batchId": batch_id, "levels": names }))
        }
        BatchCommand::LevelRemove { level } => {
            serde_json::to_value(edit::remove_level(plan, &level, plan_label)?)
        }
        BatchCommand::LevelAlign {
            moving_level,
            reference_level,
            correspondence,
            elevation_delta_mm,
            dry_run,
        } => {
            let resolve_level_ref = |raw: &str| -> Result<Uuid> {
                if let Ok(id) = Uuid::parse_str(raw) {
                    if plan.document().level(id).is_some() {
                        return Ok(id);
                    }
                    return Err(CommandError::not_found(format!(
                        "no level {id} in {plan_label}"
                    )));
                }
                levels::resolve_level(plan.document(), Some(raw), plan_label)
            };
            let moving_level_id = resolve_level_ref(&moving_level)?;
            let reference_level_id = resolve_level_ref(&reference_level)?;
            let req = AlignLevelRequest {
                moving_level_id,
                reference_level_id,
                correspondence,
                elevation_delta_mm,
            };
            if dry_run {
                serde_json::to_value(edit::align_level_preview(plan, &req)?)
            } else {
                serde_json::to_value(edit::align_level(plan, &req)?)
            }
        }
        BatchCommand::WallAdd {
            start_mm,
            end_mm,
            thickness_mm,
            height_mm,
            level,
        } => serde_json::to_value(edit::add_wall(
            plan,
            Point::new(start_mm[0], start_mm[1]),
            Point::new(end_mm[0], end_mm[1]),
            thickness_mm.unwrap_or(edit::DEFAULT_WALL_THICKNESS_MM),
            height_mm,
            level.as_deref(),
            plan_label,
        )?),
        BatchCommand::WallSet {
            wall,
            start_mm,
            end_mm,
            thickness_mm,
            height_mm,
        } => serde_json::to_value(edit::set_wall(
            plan,
            &wall,
            start_mm.map(|p| Point::new(p[0], p[1])),
            end_mm.map(|p| Point::new(p[0], p[1])),
            thickness_mm,
            height_mm,
            plan_label,
        )?),
        BatchCommand::WallRemove { wall } => {
            serde_json::to_value(edit::remove_wall(plan, &wall, plan_label)?)
        }
        BatchCommand::WallReverse { wall } => {
            serde_json::to_value(edit::reverse_wall(plan, &wall, plan_label)?)
        }
        BatchCommand::WallDetach { wall, end } => {
            let is_end = parse_wall_end(&end)?;
            serde_json::to_value(edit::detach(plan, &wall, is_end, plan_label)?)
        }
        BatchCommand::OpeningAdd {
            wall,
            kind,
            offset_mm,
            at,
            width_mm,
            height_mm,
            sill_mm,
            hinge,
            opens_toward,
            swing_deg,
            mechanism,
        } => {
            let kind = parse_opening_kind(&kind)?;
            let placement = placement_from(offset_mm, at)?;
            let orientation = orientation_from(
                hinge.as_deref(),
                opens_toward.as_deref(),
                swing_deg,
                mechanism.as_deref(),
            )?;
            serde_json::to_value(edit::add_opening(
                plan,
                &wall,
                NewOpening {
                    kind,
                    placement,
                    width_mm: width_mm.unwrap_or(edit::DEFAULT_OPENING_WIDTH_MM),
                    height_mm: height_mm.unwrap_or_else(|| edit::default_opening_height(kind)),
                    sill_mm: sill_mm.unwrap_or(edit::DEFAULT_SILL_MM),
                    orientation,
                },
                plan_label,
            )?)
        }
        BatchCommand::OpeningSet {
            opening,
            offset_mm,
            at,
            width_mm,
            height_mm,
            sill_mm,
            hinge,
            opens_toward,
            swing_deg,
            mechanism,
        } => {
            let placement = placement_from(offset_mm, at)?;
            let orientation = orientation_from(
                hinge.as_deref(),
                opens_toward.as_deref(),
                swing_deg,
                mechanism.as_deref(),
            )?;
            serde_json::to_value(edit::set_opening(
                plan,
                &opening,
                OpeningChanges {
                    placement,
                    width_mm,
                    height_mm,
                    sill_mm,
                    orientation,
                },
                plan_label,
            )?)
        }
        BatchCommand::OpeningRemove { opening } => {
            serde_json::to_value(edit::remove_opening(plan, &opening, plan_label)?)
        }
        BatchCommand::WindowSillSet {
            window,
            clear,
            left_mm,
            right_mm,
            side_extension_mm,
            thickness_mm,
            color,
        } => {
            let opening_id = refs::resolve_opening(plan.document(), &window, plan_label)?.id;
            let sill = if clear {
                None
            } else {
                let parsed_color = color
                    .as_deref()
                    .map(RgbColor::parse)
                    .transpose()
                    .map_err(CommandError::usage)?;
                Some(WindowSill {
                    left_projection_mm: left_mm.unwrap_or(50.0),
                    right_projection_mm: right_mm.unwrap_or(50.0),
                    overhang_mm: side_extension_mm.unwrap_or(30.0),
                    thickness_mm: thickness_mm.unwrap_or(30.0),
                    color: parsed_color,
                })
            };
            let ops = domowik_edit::layout::set_window_sill(plan.document(), opening_id, sill)
                .map_err(CommandError::usage)?;
            let batch_id = commit_ops(plan, ops)?;
            Ok(json!({
                "batchId": batch_id,
                "openingId": opening_id,
                "shortId": refs::short_id(opening_id),
                "cleared": clear,
            }))
        }
        BatchCommand::RoomAdd {
            seed_mm,
            name,
            level,
            floor_style,
            ceiling_style,
        } => serde_json::to_value(edit::room_add(
            plan,
            NewRoom {
                seed: seed_mm,
                name,
                id: None,
                level,
                floor_style,
                ceiling_style,
            },
            plan_label,
        )?),
        BatchCommand::RoomSet {
            room,
            seed_mm,
            name,
            floor_style,
            ceiling_style,
            level,
        } => serde_json::to_value(edit::room_set(
            plan,
            &room,
            RoomChanges {
                seed: seed_mm,
                name: field_edit(name),
                floor_style: field_edit(floor_style),
                ceiling_style: field_edit(ceiling_style),
                level,
            },
            plan_label,
        )?),
        BatchCommand::RoomRemove { room } => serde_json::to_value(edit::room_remove(plan, &room)?),
        BatchCommand::StairAdd {
            name,
            lower_level,
            upper_level,
            lower_mm,
            upper_mm,
            width_mm,
            risers,
            guard_height_mm,
            cut_upper_floor,
        } => {
            let lower_id = levels::resolve_level(plan.document(), Some(&lower_level), plan_label)?;
            let upper_id = levels::resolve_level(plan.document(), Some(&upper_level), plan_label)?;
            let request = StairRequest {
                name: name.unwrap_or_else(|| "Stairs".to_owned()),
                from: ConnectionEndpoint {
                    level_id: lower_id,
                    position_mm: lower_mm,
                    offset_mm: 0.0,
                },
                to: ConnectionEndpoint {
                    level_id: upper_id,
                    position_mm: upper_mm,
                    offset_mm: 0.0,
                },
                width_mm,
                risers,
                guard_height_mm,
                cut_upper_floor,
            };
            let ops = arch_edit::add_stair_operations(plan.document(), &request)
                .map_err(|e| CommandError::refused(e.to_string()))?;
            let batch_id = commit_ops(plan, ops)?;
            let stair =
                plan.document().staircases.last().ok_or_else(|| {
                    CommandError::refused("created staircase missing from document")
                })?;
            Ok(json!({
                "batchId": batch_id,
                "staircaseId": stair.id,
                "shortId": refs::short_id(stair.id),
                "name": stair.name,
                "risers": stair.risers,
                "widthMm": stair.width_mm,
            }))
        }
        BatchCommand::StairFromRoom {
            room,
            lower_level,
            upper_edge,
            going_mm,
            risers,
            guard_height_mm,
        } => {
            let room_id = resolve_room_by_name_or_id(plan.document(), &room)?;
            let lower_id = levels::resolve_level(plan.document(), Some(&lower_level), plan_label)?;
            let edge = match upper_edge.trim().to_ascii_lowercase().as_str() {
                "east" => UpperEdge::East,
                "west" => UpperEdge::West,
                "north" => UpperEdge::North,
                "south" => UpperEdge::South,
                other => {
                    return Err(CommandError::usage(format!(
                        "unknown upperEdge {other:?}; expected east, west, north, or south"
                    )));
                }
            };
            let ops = arch_edit::room_to_stair_operations(
                plan.document(),
                room_id,
                lower_id,
                edge,
                going_mm,
                risers,
                guard_height_mm,
            )
            .map_err(|e| CommandError::refused(e.to_string()))?;
            let batch_id = commit_ops(plan, ops)?;
            let stair =
                plan.document().staircases.last().ok_or_else(|| {
                    CommandError::refused("created staircase missing from document")
                })?;
            Ok(json!({
                "batchId": batch_id,
                "staircaseId": stair.id,
                "shortId": refs::short_id(stair.id),
                "name": stair.name,
                "risers": stair.risers,
                "widthMm": stair.width_mm,
            }))
        }
        BatchCommand::StairSet {
            staircase,
            name,
            width_mm,
            risers,
            guard_height_mm,
            start_elevation_mm,
            end_elevation_mm,
        } => {
            let stair_id = resolve_stair_id(plan.document(), &staircase)?;
            let fields = StairFields {
                name,
                width_mm,
                risers,
                guard_height_mm,
                start_elevation_mm,
                end_elevation_mm,
            };
            let ops = arch_edit::set_stair_fields_operations(plan.document(), stair_id, &fields)
                .map_err(|e| CommandError::refused(e.to_string()))?;
            let batch_id = commit_ops(plan, ops)?;
            Ok(json!({
                "batchId": batch_id,
                "staircaseId": stair_id,
                "shortId": refs::short_id(stair_id),
            }))
        }
        BatchCommand::StairRemove { staircase } => {
            let stair_id = resolve_stair_id(plan.document(), &staircase)?;
            let ops = arch_edit::delete_stair_operations(plan.document(), stair_id)
                .map_err(|e| CommandError::refused(e.to_string()))?;
            let batch_id = commit_ops(plan, ops)?;
            Ok(json!({
                "batchId": batch_id,
                "staircaseId": stair_id,
                "shortId": refs::short_id(stair_id),
            }))
        }
        BatchCommand::ConstructionAddBulkhead {
            name,
            level,
            start_mm,
            end_mm,
            width_mm,
            drop_mm,
            ceiling_height_mm,
            color,
        } => {
            let parsed_color = color
                .as_deref()
                .map(RgbColor::parse)
                .transpose()
                .map_err(CommandError::usage)?;
            serde_json::to_value(edit::add_bulkhead(
                plan,
                edit::NewBulkhead {
                    name: &name,
                    level: level.as_deref(),
                    footprint: domowik_format::RectFootprint {
                        start_mm,
                        end_mm,
                        width_mm,
                    },
                    drop_mm,
                    ceiling_height_mm,
                    color: parsed_color,
                },
                plan_label,
            )?)
        }
        BatchCommand::ColorWall {
            wall,
            color,
            side,
            reset,
        } => {
            let wall_id = refs::resolve_wall(plan.document(), &wall, plan_label)?.id;
            let parsed_side = side.as_deref().map(parse_side).transpose()?;
            let parsed_color = if reset {
                None
            } else {
                let raw = color.as_deref().ok_or_else(|| {
                    CommandError::usage("pass `color` ('#RRGGBB') or `reset: true` for color.wall")
                })?;
                Some(RgbColor::parse(raw).map_err(CommandError::usage)?)
            };
            let ops = domowik_edit::appearance::walls(
                plan.document(),
                &[wall_id],
                parsed_side,
                parsed_color,
            )
            .map_err(CommandError::usage)?;
            let batch_id = commit_ops(plan, ops)?;
            Ok(json!({
                "batchId": batch_id,
                "wallId": wall_id,
                "shortId": refs::short_id(wall_id),
            }))
        }
        BatchCommand::ColorRoom { room, color, reset } => {
            let room_id = resolve_room_by_name_or_id(plan.document(), &room)?;
            let parsed_color = if reset {
                None
            } else {
                let raw = color.as_deref().ok_or_else(|| {
                    CommandError::usage("pass `color` ('#RRGGBB') or `reset: true` for color.room")
                })?;
                Some(RgbColor::parse(raw).map_err(CommandError::usage)?)
            };
            let ops = domowik_edit::appearance::room(plan.document(), room_id, parsed_color)
                .map_err(CommandError::usage)?;
            let walls_updated = ops.len();
            let batch_id = commit_ops(plan, ops)?;
            Ok(json!({
                "batchId": batch_id,
                "roomId": room_id,
                "wallsUpdated": walls_updated,
            }))
        }
        BatchCommand::ColorDoor {
            door,
            color,
            style,
            reset,
        } => {
            if !reset && color.is_none() && style.is_none() {
                return Err(CommandError::usage(
                    "pass `color`, `style`, or `reset: true` for color.door",
                ));
            }
            let opening = refs::resolve_opening(plan.document(), &door, plan_label)?;
            let opening_id = opening.id;
            let resolved_color = if reset || color.as_deref() == Some("original") {
                None
            } else {
                color
                    .as_deref()
                    .map(RgbColor::parse)
                    .transpose()
                    .map_err(CommandError::usage)?
                    .or(fmt_appearance::door_color(opening).map_err(CommandError::usage)?)
            };
            let resolved_style = if reset {
                DoorStyle::Solid
            } else {
                match style.as_deref() {
                    None => fmt_appearance::door_style(opening).map_err(CommandError::usage)?,
                    Some("solid") => DoorStyle::Solid,
                    Some("glass") => DoorStyle::Glass,
                    Some(other) => {
                        return Err(CommandError::usage(format!(
                            "unknown door style {other:?}; expected solid or glass"
                        )));
                    }
                }
            };
            let ops = domowik_edit::appearance::door(
                plan.document(),
                opening_id,
                resolved_color,
                resolved_style,
            )
            .map_err(CommandError::usage)?;
            let batch_id = commit_ops(plan, ops)?;
            Ok(json!({
                "batchId": batch_id,
                "openingId": opening_id,
                "shortId": refs::short_id(opening_id),
            }))
        }
        BatchCommand::AssetAttachSupport {
            child,
            host,
            surface,
            clearance_mm,
            local_position_mm,
            local_rotation_deg,
        } => {
            let parsed_surface = match surface.as_deref() {
                None => domowik_format::SupportSurface::Top,
                Some(raw) if raw.trim().eq_ignore_ascii_case("top") => {
                    domowik_format::SupportSurface::Top
                }
                Some(other) => {
                    return Err(CommandError::usage(format!(
                        "unknown support surface {other:?}; expected \"top\""
                    )));
                }
            };
            let options = domowik_edit::support::AttachSupportOptions {
                local_position_mm,
                local_rotation_deg,
            };
            serde_json::to_value(edit::attach_supported_asset_with_options(
                plan,
                &child,
                &host,
                parsed_surface,
                clearance_mm,
                options,
                plan_label,
            )?)
        }
        BatchCommand::AssetDetachSupport { child } => {
            serde_json::to_value(edit::detach_supported_asset(plan, &child, plan_label)?)
        }
        BatchCommand::FloorFinishZoneAdd {
            room,
            id,
            vertices_mm,
            finish,
        } => serde_json::to_value(edit::add_floor_finish_zone(
            plan,
            &room,
            vertices_mm,
            finish,
            id,
        )?),
        BatchCommand::FloorFinishZoneUpdate {
            room,
            zone,
            vertices_mm,
            finish,
        } => serde_json::to_value(edit::update_floor_finish_zone(
            plan,
            &room,
            &zone,
            vertices_mm,
            finish,
        )?),
        BatchCommand::FloorFinishZoneRemove { room, zone } => {
            serde_json::to_value(edit::remove_floor_finish_zone(plan, &room, &zone)?)
        }
        BatchCommand::WallFinishRegionAdd {
            wall,
            id,
            side,
            start_mm,
            end_mm,
            bottom_mm,
            top_mm,
            finish,
        } => {
            let parsed_side = parse_side(&side)?;
            let region = WallFinishRegion {
                id: id.unwrap_or_else(Uuid::now_v7),
                side: parsed_side,
                start_mm,
                end_mm,
                bottom_mm,
                top_mm,
                finish,
            };
            serde_json::to_value(edit::add_wall_finish_region(
                plan, &wall, region, plan_label,
            )?)
        }
        BatchCommand::WallFinishRegionUpdate {
            wall,
            region,
            side,
            start_mm,
            end_mm,
            bottom_mm,
            top_mm,
            finish,
        } => {
            let parsed_side = side.as_deref().map(parse_side).transpose()?;
            serde_json::to_value(edit::update_wall_finish_region(
                plan,
                &wall,
                &region,
                WallFinishRegionChanges {
                    side: parsed_side,
                    start_mm,
                    end_mm,
                    bottom_mm,
                    top_mm,
                    finish,
                },
                plan_label,
            )?)
        }
        BatchCommand::WallFinishRegionRemove { wall, region } => serde_json::to_value(
            edit::remove_wall_finish_region(plan, &wall, &region, plan_label)?,
        ),
        BatchCommand::Undo {} => serde_json::to_value(edit::undo(plan)?),
        BatchCommand::Redo {} => serde_json::to_value(edit::redo(plan)?),
    };
    value.map_err(|e| CommandError::refused(format!("failed to serialize command result: {e}")))
}

fn commit_ops(
    plan: &mut Plan,
    ops: Vec<domowik_document::operation::Operation>,
) -> Result<Option<Uuid>> {
    if ops.is_empty() {
        return Ok(None);
    }
    let id = plan
        .session()
        .map_err(|e| CommandError::refused(e.to_string()))?
        .commit(ops)
        .map_err(|e| CommandError::refused(e.to_string()))?;
    Ok(Some(id))
}

fn resolve_stair_id(doc: &domowik_format::Document, reference: &str) -> Result<Uuid> {
    let matches: Vec<_> = doc
        .staircases
        .iter()
        .filter(|s| {
            s.name == reference
                || s.id.to_string() == reference
                || refs::short_id(s.id) == reference
        })
        .collect();
    match matches.as_slice() {
        [s] => Ok(s.id),
        [] => Err(CommandError::not_found(format!(
            "staircase {reference:?} not found"
        ))),
        many => Err(CommandError::ambiguous(
            format!("staircase {reference:?} is ambiguous; use its short ID or UUID"),
            many.iter()
                .map(|s| crate::error::Candidate {
                    id: s.id,
                    label: s.name.clone(),
                    level: None,
                })
                .collect(),
        )),
    }
}

fn resolve_room_by_name_or_id(doc: &domowik_format::Document, reference: &str) -> Result<Uuid> {
    let matches: Vec<_> = doc
        .room_records
        .iter()
        .filter(|r| {
            r.name.as_deref() == Some(reference)
                || r.id.to_string() == reference
                || refs::short_id(r.id) == reference
        })
        .collect();
    match matches.as_slice() {
        [r] => Ok(r.id),
        [] => Err(CommandError::not_found(format!(
            "room {reference:?} not found"
        ))),
        many => Err(CommandError::ambiguous(
            format!("room {reference:?} is ambiguous; use its short ID or UUID"),
            many.iter()
                .map(|r| crate::error::Candidate {
                    id: r.id,
                    label: r.name.clone().unwrap_or_else(|| refs::short_id(r.id)),
                    level: doc.level(r.level_id).map(|l| l.name.clone()),
                })
                .collect(),
        )),
    }
}

// -------------------------------------------------- Shared `plan_clearance` MCP

/// Hypothetical furniture/object rectangle for `plan_clearance.check_placement`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckPlacementArgs {
    pub width_mm: f64,
    pub depth_mm: f64,
    #[serde(default)]
    pub height_mm: Option<f64>,
    pub x_mm: f64,
    pub y_mm: f64,
    #[serde(default)]
    pub rotation_deg: Option<f64>,
    #[serde(default)]
    pub elevation_mm: Option<f64>,
    #[serde(default)]
    pub ignore_asset_id: Option<String>,
}

/// Shared MCP input payload for the read-only `plan_clearance` tool (excluding
/// transport-specific plan locator fields like `path` or `plan_id`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanClearanceArgs {
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub asset_id: Option<String>,
    #[serde(default)]
    pub asset_ref: Option<String>,
    #[serde(default)]
    pub min_walkway_mm: Option<f64>,
    #[serde(default)]
    pub check_placement: Option<CheckPlacementArgs>,
}

/// Reusable JSON Schema `properties` object for the `plan_clearance` MCP tool,
/// shared by local CLI MCP (`domowik mcp`) and hosted MCP services.
pub fn plan_clearance_tool_properties() -> Value {
    json!({
        "level": {
            "type": "string",
            "description": "Optional level name (defaults to the first/active level)."
        },
        "asset_id": {
            "type": "string",
            "description": "Inspect one placed asset by UUID, 6-hex short ID, or unique display name (mutually exclusive with `check_placement`)."
        },
        "asset_ref": {
            "type": "string",
            "description": "Alias for `asset_id`: UUID, 6-hex short ID, or unique display name."
        },
        "min_walkway_mm": {
            "type": "number",
            "description": "Minimum comfortable walkway clearance in mm (default 800)."
        },
        "check_placement": {
            "type": "object",
            "description": "Simulate a hypothetical candidate rectangle without mutating the plan (mutually exclusive with `asset_id`/`asset_ref`).",
            "properties": {
                "width_mm": { "type": "number", "description": "Width in mm (> 0)." },
                "depth_mm": { "type": "number", "description": "Depth in mm (> 0)." },
                "height_mm": { "type": "number", "description": "Optional vertical height in mm (default 900)." },
                "x_mm": { "type": "number", "description": "Plan center X in mm." },
                "y_mm": { "type": "number", "description": "Plan center Y in mm." },
                "rotation_deg": { "type": "number", "description": "CCW yaw angle in degrees (default 0)." },
                "elevation_mm": { "type": "number", "description": "Bottom elevation above finished floor in mm (default 0)." },
                "ignore_asset_id": { "type": "string", "description": "Optional existing asset UUID to ignore (e.g. when simulating moving an existing item)." }
            },
            "required": ["width_mm", "depth_mm", "x_mm", "y_mm"],
            "additionalProperties": false
        }
    })
}

/// Executes the read-only `plan_clearance` MCP query against `doc`.
///
/// Supports three mutually exclusive modes:
/// 1. Level report (default when neither `asset_id`/`asset_ref` nor `check_placement` is set)
/// 2. Single placed asset inspection (`asset_id` or `asset_ref`)
/// 3. Hypothetical candidate fit check (`check_placement`)
pub fn execute_plan_clearance(
    doc: &Document,
    args: &PlanClearanceArgs,
    plan_label: &str,
) -> Result<ClearanceReport> {
    let threshold = args.min_walkway_mm.unwrap_or(DEFAULT_WALKWAY_THRESHOLD_MM);
    let asset_ref = match (args.asset_id.as_deref(), args.asset_ref.as_deref()) {
        (Some(a), Some(b)) if a.trim() != b.trim() => {
            return Err(CommandError::usage(
                "pass either `asset_id` or `asset_ref`, not two different values",
            ));
        }
        (Some(a), _) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };

    if asset_ref.is_some() && args.check_placement.is_some() {
        return Err(CommandError::usage(
            "pass either `asset_id`/`asset_ref` or `check_placement`, not both",
        ));
    }

    if let Some(cp) = &args.check_placement {
        let ignore_asset_id = match cp.ignore_asset_id.as_deref() {
            Some(raw) => Some(Uuid::parse_str(raw.trim()).map_err(|_| {
                CommandError::usage(format!("invalid ignore_asset_id {raw:?}; expected a UUID"))
            })?),
            None => None,
        };
        let candidate_approximate = cp.height_mm.is_none();
        let candidate = CandidatePlacement {
            center_mm: Point::new(cp.x_mm, cp.y_mm),
            width_mm: cp.width_mm,
            depth_mm: cp.depth_mm,
            rotation_deg: cp.rotation_deg.unwrap_or(0.0),
            elevation_mm: cp.elevation_mm.unwrap_or(0.0),
            height_mm: cp.height_mm.unwrap_or(DEFAULT_ASSET_HEIGHT_MM),
            threshold_mm: threshold,
            ignore_asset_id,
        };
        return clearance::query_candidate_with_approximation(
            doc,
            args.level.as_deref(),
            &candidate,
            candidate_approximate,
            plan_label,
        );
    }

    if let Some(reference) = asset_ref {
        return clearance::query_asset(
            doc,
            reference,
            args.level.as_deref(),
            threshold,
            plan_label,
        );
    }

    clearance::query_level(doc, args.level.as_deref(), threshold, plan_label)
}

// ------------------------------------------------------ Pure-Rust Base64 (RFC 4648)

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes `input` using standard RFC 4648 base64 with `=` padding.
pub fn encode_base64(input: &[u8]) -> String {
    if input.is_empty() {
        return String::new();
    }
    let out_len = input.len().div_ceil(3) * 4;
    let mut out = String::with_capacity(out_len);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_test_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(&[0x89, b'P', b'N', b'G']), "iVBORw==");
    }

    #[test]
    fn protocol_version_negotiation_echoes_supported_or_returns_latest() {
        assert_eq!(negotiate_protocol_version(Some("2024-11-05")), "2024-11-05");
        assert_eq!(negotiate_protocol_version(Some("2025-03-26")), "2025-03-26");
        assert_eq!(negotiate_protocol_version(Some("2025-06-18")), "2025-06-18");
        assert_eq!(
            negotiate_protocol_version(Some("2099-01-01")),
            LATEST_PROTOCOL_VERSION
        );
        assert_eq!(negotiate_protocol_version(None), LATEST_PROTOCOL_VERSION);
    }

    #[test]
    fn flexible_enum_parsers_accept_cli_and_format_spellings() {
        assert_eq!(parse_side("left").unwrap(), Side::Left);
        assert_eq!(parse_side("Right").unwrap(), Side::Right);
        assert_eq!(parse_hinge("near-start").unwrap(), Hinge::NearStart);
        assert_eq!(parse_hinge("nearEnd").unwrap(), Hinge::NearEnd);
        assert_eq!(
            parse_mechanism("hinged").unwrap(),
            OpeningMechanism::DoorHinged
        );
        assert_eq!(
            parse_mechanism("doorSliding").unwrap(),
            OpeningMechanism::DoorSliding
        );
        assert_eq!(
            parse_mechanism("garage").unwrap(),
            OpeningMechanism::DoorGarage
        );
        assert_eq!(
            parse_mechanism("doorGarage").unwrap(),
            OpeningMechanism::DoorGarage
        );
        assert_eq!(
            parse_mechanism("side-hung").unwrap(),
            OpeningMechanism::WindowSideHung
        );
        assert_eq!(
            parse_mechanism("windowDoubleSwing").unwrap(),
            OpeningMechanism::WindowDoubleSwing
        );
        assert!(parse_side("middle").is_err());
        assert!(parse_hinge("center").is_err());
        assert!(parse_mechanism("portal").is_err());
    }

    #[test]
    fn execute_plan_clearance_covers_level_asset_and_candidate_modes() {
        use domowik_format::{
            AssetAttachment, AssetInstance, AssetRole, InstanceTransform, JoinMember, Role, Wall,
            WallJoin,
        };
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let pts = [
            (0.0, 0.0),
            (4000.0, 0.0),
            (4000.0, 3000.0),
            (0.0, 3000.0),
            (0.0, 0.0),
        ];
        let mut wids = Vec::new();
        for pair in pts.windows(2) {
            let w = Wall::new(
                level_id,
                Point::new(pair[0].0, pair[0].1),
                Point::new(pair[1].0, pair[1].1),
                200.0,
                2500.0,
            );
            wids.push(w.id);
            doc.walls.push(w);
        }
        for i in 0..4 {
            doc.joins.push(WallJoin::new(vec![
                JoinMember::new(wids[i], Role::End),
                JoinMember::new(wids[(i + 1) % 4], Role::Start),
            ]));
        }
        let mut unknown = serde_json::Map::new();
        unknown.insert(
            "editorFootprintMm".into(),
            serde_json::json!([1000.0, 800.0]),
        );
        unknown.insert("editorHeightMm".into(), serde_json::json!(750.0));
        let desk_id = Uuid::now_v7();
        doc.asset_instances.push(AssetInstance {
            id: desk_id,
            level_id,
            source: domowik_format::AssetSource::from_legacy_digest(format!(
                "sha256:{}",
                "c".repeat(64)
            )),
            transform: InstanceTransform {
                translation_mm: [2000.0, 1500.0],
                scale_uniform: 1.0,
                rotation_deg: 0.0,
                unknown: Default::default(),
            },
            display_name: Some("Desk".into()),
            attachment: Some(AssetAttachment::Floor),
            role: Some(AssetRole::Furniture),
            unknown,
        });

        // 1. Level mode.
        let lvl = execute_plan_clearance(&doc, &PlanClearanceArgs::default(), "p.domo").unwrap();
        assert_eq!(lvl.mode, "level");
        assert_eq!(lvl.provenance, "manual");
        assert_eq!(lvl.summary.checked_assets, 1);
        assert_eq!(lvl.summary.pass_count, 1);

        // 2. Single asset mode.
        let single = execute_plan_clearance(
            &doc,
            &PlanClearanceArgs {
                asset_ref: Some("Desk".into()),
                min_walkway_mm: Some(800.0),
                ..Default::default()
            },
            "p.domo",
        )
        .unwrap();
        assert_eq!(single.mode, "asset");
        assert_eq!(single.asset_id, Some(desk_id));
        assert_eq!(single.summary.status, "pass");

        // 3. Candidate placement mode (tight next to Desk).
        let cand = execute_plan_clearance(
            &doc,
            &PlanClearanceArgs {
                check_placement: Some(CheckPlacementArgs {
                    width_mm: 600.0,
                    depth_mm: 600.0,
                    height_mm: Some(800.0),
                    x_mm: 3200.0,
                    y_mm: 1500.0,
                    rotation_deg: Some(0.0),
                    elevation_mm: Some(0.0),
                    ignore_asset_id: None,
                }),
                ..Default::default()
            },
            "p.domo",
        )
        .unwrap();
        assert_eq!(cand.mode, "candidate");
        assert_eq!(cand.summary.status, "tight");
        assert_eq!(cand.provenance, "manual");
        assert!(!cand.witnesses.is_empty());

        // 3b. Omitted candidate height_mm downgrades provenance to catalog-approx.
        let omitted_h = execute_plan_clearance(
            &doc,
            &PlanClearanceArgs {
                check_placement: Some(CheckPlacementArgs {
                    width_mm: 600.0,
                    depth_mm: 600.0,
                    height_mm: None,
                    x_mm: 3200.0,
                    y_mm: 1500.0,
                    rotation_deg: Some(0.0),
                    elevation_mm: Some(0.0),
                    ignore_asset_id: None,
                }),
                ..Default::default()
            },
            "p.domo",
        )
        .unwrap();
        assert_eq!(omitted_h.mode, "candidate");
        assert_eq!(omitted_h.provenance, "catalog-approx");

        // 4. Rejects conflicting asset_id + check_placement.
        assert!(execute_plan_clearance(
            &doc,
            &PlanClearanceArgs {
                asset_id: Some("Desk".into()),
                check_placement: Some(CheckPlacementArgs {
                    width_mm: 500.0,
                    depth_mm: 500.0,
                    height_mm: None,
                    x_mm: 1000.0,
                    y_mm: 1000.0,
                    rotation_deg: None,
                    elevation_mm: None,
                    ignore_asset_id: None,
                }),
                ..Default::default()
            },
            "p.domo",
        )
        .is_err());
    }

    #[test]
    fn batch_command_construction_add_bulkhead_computes_offsets_and_validates() {
        let mut doc = Document::with_ground_floor();
        doc.levels[0].default_wall_height_mm = 2440.0;
        doc.levels[0].default_ceiling_height_mm = 2440.0;
        let session = domowik_document::session::Session::open_snapshot(
            Uuid::now_v7(),
            doc,
            &Default::default(),
            &[],
            vec![],
        )
        .unwrap();
        let mut plan = Plan::unsaved(session);

        let cmd: BatchCommand = serde_json::from_value(json!({
            "type": "construction.add_bulkhead",
            "name": "Kitchen bulkhead",
            "startMm": [0.0, 3700.0],
            "endMm": [3600.0, 3700.0],
            "widthMm": 600.0,
            "dropMm": 300.0,
            "color": "#f2f0eb"
        }))
        .unwrap();
        assert_eq!(cmd.command_type(), "construction.add_bulkhead");
        let res = execute_batch_command(&mut plan, cmd, "bulkhead.domo").unwrap();
        assert_eq!(res["bottomOffsetsMm"], json!([2140.0, 2140.0]));
        assert_eq!(res["thicknessMm"], json!(300.0));
        assert_eq!(res["ceilingHeightMm"], json!(2440.0));
        assert_eq!(res["color"], json!("#F2F0EB"));
        assert_eq!(plan.document().construction_bodies.len(), 1);
        assert_eq!(
            plan.document().construction_bodies[0].role,
            domowik_format::BodyRole::Beam
        );
        let bytes = plan.encode().unwrap();
        let reopened = Plan::open_bytes("bulkhead.domo", &bytes).unwrap();
        assert_eq!(reopened.document(), plan.document());

        for invalid in [
            json!({
                "type": "construction.add_bulkhead",
                "name": "Zero drop",
                "startMm": [0.0, 0.0],
                "endMm": [1000.0, 0.0],
                "widthMm": 600.0,
                "dropMm": 0.0
            }),
            json!({
                "type": "construction.add_bulkhead",
                "name": "Full drop",
                "startMm": [0.0, 0.0],
                "endMm": [1000.0, 0.0],
                "widthMm": 600.0,
                "dropMm": 2440.0
            }),
            json!({
                "type": "construction.add_bulkhead",
                "name": "Bad color",
                "startMm": [0.0, 0.0],
                "endMm": [1000.0, 0.0],
                "widthMm": 600.0,
                "dropMm": 300.0,
                "color": "white"
            }),
        ] {
            let cmd: BatchCommand = serde_json::from_value(invalid).unwrap();
            assert!(execute_batch_command(&mut plan, cmd, "bulkhead.domo").is_err());
        }
        assert_eq!(plan.document().construction_bodies.len(), 1);
    }

    #[test]
    fn batch_commands_floor_finish_zones_and_wall_finish_regions_round_trip_domo_archive() {
        use domowik_format::finishes::{
            partition_room_floor_finishes, room_floor_finish_zones,
            wall_finish_region_rectangles_on_wall, wall_finish_regions, FinishPolygon,
            SurfaceFinishPattern, WallSide,
        };
        use domowik_geometry::rooms::project_level;

        let doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let session = domowik_document::session::Session::open_snapshot(
            Uuid::now_v7(),
            doc,
            &Default::default(),
            &[],
            vec![],
        )
        .unwrap();
        let mut plan = Plan::unsaved(session);

        // Build one continuous 30.62 m² open-plan room (6124 mm × 5000 mm interior, 200 mm walls).
        let setup_cmds = [
            json!({"type": "wall.add", "startMm": [-100.0, -100.0], "endMm": [6224.0, -100.0], "thicknessMm": 200.0, "heightMm": 2600.0}),
            json!({"type": "wall.add", "startMm": [6224.0, -100.0], "endMm": [6224.0, 5100.0], "thicknessMm": 200.0, "heightMm": 2600.0}),
            json!({"type": "wall.add", "startMm": [6224.0, 5100.0], "endMm": [-100.0, 5100.0], "thicknessMm": 200.0, "heightMm": 2600.0}),
            json!({"type": "wall.add", "startMm": [-100.0, 5100.0], "endMm": [-100.0, -100.0], "thicknessMm": 200.0, "heightMm": 2600.0}),
            json!({"type": "room.add", "seedMm": [3000.0, 2500.0], "name": "Open Plan", "floorStyle": "wood-walnut"}),
            // Kitchen window on south wall centred at x=1900 (2000 mm from wall start (-100,-100)).
            json!({"type": "opening.add", "wall": "3000,-100", "kind": "window", "offsetMm": 2000.0, "widthMm": 1000.0, "heightMm": 1200.0, "sillMm": 1100.0}),
        ];
        for raw in setup_cmds {
            let cmd: BatchCommand = serde_json::from_value(raw).unwrap();
            execute_batch_command(&mut plan, cmd, "open-plan.domo").unwrap();
        }

        // Add ceramic-tile kitchen zone inside the single open-plan walnut room.
        let add_zone_cmd: BatchCommand = serde_json::from_value(json!({
            "type": "floor_finish_zone.add",
            "room": "Open Plan",
            "verticesMm": [[0.0, 0.0], [2500.0, 0.0], [2500.0, 3200.0], [0.0, 3200.0]],
            "finish": {
                "pattern": "ceramic-tile",
                "baseColor": "#dcd8ce",
                "moduleMm": [600.0, 600.0],
                "groutMm": 3.0,
                "groutColor": "#b8b4aa",
                "roughness": 0.32
            }
        }))
        .unwrap();
        assert_eq!(add_zone_cmd.command_type(), "floor_finish_zone.add");
        let zone_res = execute_batch_command(&mut plan, add_zone_cmd, "open-plan.domo").unwrap();
        let zone_short = zone_res["shortId"].as_str().unwrap().to_owned();

        // Add kitchen backsplash on the south wall's interior (Left) face and an independent
        // finish on its exterior (Right) face.
        let add_bs_cmd: BatchCommand = serde_json::from_value(json!({
            "type": "wall_finish_region.add",
            "wall": "3000,-100",
            "side": "left",
            "startMm": 300.0,
            "endMm": 2850.0,
            "bottomMm": 915.0,
            "topMm": 1450.0,
            "finish": {
                "pattern": "mosaic-linear",
                "baseColor": "#d9cfc1",
                "moduleMm": [25.0, 100.0],
                "groutMm": 2.0,
                "groutColor": "#8c867c",
                "roughness": 0.35,
                "seed": 5,
                "palette": ["#c7bca9", "#e5ddd1"]
            }
        }))
        .unwrap();
        assert_eq!(add_bs_cmd.command_type(), "wall_finish_region.add");
        let bs_res = execute_batch_command(&mut plan, add_bs_cmd, "open-plan.domo").unwrap();
        let bs_short = bs_res["shortId"].as_str().unwrap().to_owned();

        let add_ext_cmd: BatchCommand = serde_json::from_value(json!({
            "type": "wall_finish_region.add",
            "wall": "3000,-100",
            "side": "right",
            "startMm": 300.0,
            "endMm": 2850.0,
            "bottomMm": 0.0,
            "topMm": 1200.0,
            "finish": {
                "pattern": "granite-speckled",
                "baseColor": "#80848a",
                "roughness": 0.72,
                "palette": ["#6e7278", "#969aa0"]
            }
        }))
        .unwrap();
        execute_batch_command(&mut plan, add_ext_cmd, "open-plan.domo").unwrap();

        // Save and reopen through the .domo archive container!
        let archive_bytes = plan.encode().unwrap();
        let reopened = Plan::open_bytes("open-plan.domo", &archive_bytes).unwrap();
        assert_eq!(reopened.document(), plan.document());
        assert!(reopened.document().validate().is_empty());

        // Single room count and exact 30.62 m² area preserved after archive round-trip.
        let rooms = project_level(reopened.document(), level_id);
        assert_eq!(rooms.faces.len(), 1);
        assert!((rooms.faces[0].area_mm2() - 30_620_000.0).abs() < 1.0);
        let room_rec = &reopened.document().room_records[0];
        assert_eq!(room_rec.floor_style_ref.as_deref(), Some("wood-walnut"));
        let zones = room_floor_finish_zones(room_rec).unwrap();
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].finish.pattern, SurfaceFinishPattern::CeramicTile);
        assert_eq!(zones[0].finish.base_color, "#DCD8CE");

        let room_poly = FinishPolygon {
            outer: rooms.faces[0].outer.iter().map(|p| [p.x, p.y]).collect(),
            holes: rooms.faces[0]
                .holes
                .iter()
                .map(|h| h.iter().map(|p| [p.x, p.y]).collect())
                .collect(),
        };
        let parts = partition_room_floor_finishes(&room_poly, &[], &zones);
        assert_eq!(parts.len(), 2);
        assert!((parts[0].area_mm2() - 8_000_000.0).abs() < 1.0);
        assert!((parts[1].area_mm2() - 22_620_000.0).abs() < 1.0);

        // Verify backsplash window subtraction on reopened archive.
        let south_wall = &reopened.document().walls[0];
        let regions = wall_finish_regions(south_wall).unwrap();
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0].side, WallSide::Left);
        assert_eq!(regions[1].side, WallSide::Right);
        let bs_rects = wall_finish_region_rectangles_on_wall(
            &regions[0],
            south_wall,
            &reopened.document().openings,
        );
        assert_eq!(bs_rects.len(), 3);

        // Reject invalid overlapping / bad-hex / bad-roughness / out-of-bounds commands.
        for bad in [
            json!({
                "type": "floor_finish_zone.add",
                "room": "Open Plan",
                "verticesMm": [[2000.0, 0.0], [4000.0, 0.0], [4000.0, 2000.0], [2000.0, 2000.0]],
                "finish": {"pattern": "solid", "baseColor": "#FFFFFF"}
            }),
            json!({
                "type": "floor_finish_zone.add",
                "room": "Open Plan",
                "verticesMm": [[3000.0, 0.0], [4000.0, 1000.0], [4000.0, 0.0], [3000.0, 1000.0]],
                "finish": {"pattern": "solid", "baseColor": "#FFFFFF"}
            }),
            json!({
                "type": "wall_finish_region.add",
                "wall": "3000,-100",
                "side": "left",
                "startMm": 2000.0,
                "endMm": 3500.0,
                "bottomMm": 900.0,
                "topMm": 1400.0,
                "finish": {"pattern": "solid", "baseColor": "#FFFFFF"}
            }),
            json!({
                "type": "wall_finish_region.add",
                "wall": "3000,-100",
                "side": "left",
                "startMm": 3000.0,
                "endMm": 7000.0,
                "bottomMm": 900.0,
                "topMm": 1400.0,
                "finish": {"pattern": "solid", "baseColor": "#FFFFFF"}
            }),
            json!({
                "type": "wall_finish_region.add",
                "wall": "3000,-100",
                "side": "left",
                "startMm": 3000.0,
                "endMm": 4000.0,
                "bottomMm": 900.0,
                "topMm": 1400.0,
                "finish": {"pattern": "solid", "baseColor": "#FFF"}
            }),
            json!({
                "type": "wall_finish_region.add",
                "wall": "3000,-100",
                "side": "left",
                "startMm": 3000.0,
                "endMm": 4000.0,
                "bottomMm": 900.0,
                "topMm": 1400.0,
                "finish": {"pattern": "solid", "baseColor": "#FFFFFF", "roughness": 1.2}
            }),
        ] {
            let cmd: BatchCommand = serde_json::from_value(bad).unwrap();
            assert!(execute_batch_command(&mut plan, cmd, "open-plan.domo").is_err());
        }

        // Remove zone and backsplash via short IDs, then undo both cleanly.
        let rm_zone: BatchCommand = serde_json::from_value(json!({
            "type": "floor_finish_zone.remove",
            "room": "Open Plan",
            "zone": zone_short
        }))
        .unwrap();
        execute_batch_command(&mut plan, rm_zone, "open-plan.domo").unwrap();
        assert!(room_floor_finish_zones(&plan.document().room_records[0])
            .unwrap()
            .is_empty());

        let rm_bs: BatchCommand = serde_json::from_value(json!({
            "type": "wall_finish_region.remove",
            "wall": "3000,-100",
            "region": bs_short
        }))
        .unwrap();
        execute_batch_command(&mut plan, rm_bs, "open-plan.domo").unwrap();
        assert_eq!(
            wall_finish_regions(&plan.document().walls[0])
                .unwrap()
                .len(),
            1
        );
    }
}
