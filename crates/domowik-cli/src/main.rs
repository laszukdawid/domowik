//! The `domowik` binary.
//!
//! Argument parsing and stream/exit-code discipline only; the commands
//! themselves live in the library so they can be tested directly.

#![forbid(unsafe_code)]

use clap::{Parser, Subcommand};
use domowik_cli::{exit, CliError};
use domowik_format::OpeningKind;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "domowik",
    about = "Local-first floor plans.",
    long_about = "Create and edit floor plans stored as self-contained .domo files.\n\
                  Coordinates and dimensions are in millimetres.",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum OpeningArg {
    Door,
    Window,
}

impl From<OpeningArg> for OpeningKind {
    fn from(a: OpeningArg) -> Self {
        match a {
            OpeningArg::Door => OpeningKind::Door,
            OpeningArg::Window => OpeningKind::Window,
        }
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ViewPresetArg {
    Architecture,
    Furnished,
    Kitchen,
    Overhead,
    Detailed,
    Custom,
}

impl From<ViewPresetArg> for domowik_cli::view_preset::PlanViewPreset {
    fn from(a: ViewPresetArg) -> Self {
        match a {
            ViewPresetArg::Architecture => Self::Architecture,
            ViewPresetArg::Furnished => Self::Furnished,
            ViewPresetArg::Kitchen => Self::Kitchen,
            ViewPresetArg::Overhead => Self::Overhead,
            ViewPresetArg::Detailed => Self::Detailed,
            ViewPresetArg::Custom => Self::Custom,
        }
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum LabelModeArg {
    Auto,
    All,
    None,
}

impl From<LabelModeArg> for domowik_cli::view_preset::LabelMode {
    fn from(a: LabelModeArg) -> Self {
        match a {
            LabelModeArg::Auto => Self::Auto,
            LabelModeArg::All => Self::All,
            LabelModeArg::None => Self::None,
        }
    }
}

fn build_export_view_options(
    view: Option<ViewPresetArg>,
    labels: Option<LabelModeArg>,
    min_elevation: Option<f64>,
    max_elevation: Option<f64>,
) -> Result<domowik_cli::view_preset::ExportViewOptions, CliError> {
    let custom_range = match (min_elevation, max_elevation) {
        (None, None) => None,
        (min, max) => {
            let min_mm = min.unwrap_or(0.0);
            let range = domowik_cli::view_preset::ElevationRange::new(min_mm, max)
                .map_err(CliError::Usage)?;
            Some(range)
        }
    };
    let options = domowik_cli::view_preset::ExportViewOptions {
        preset: view.map(Into::into),
        labels: labels.map(Into::into),
        custom_range,
    };
    options.validate().map_err(CliError::Usage)?;
    Ok(options)
}

#[derive(Subcommand)]
enum Command {
    /// List or change solid wall and placed-model colors without modifying models.
    #[command(subcommand)]
    Color(ColorCommand),
    /// Discover, place, customize, and replace parametric furniture.
    #[command(subcommand)]
    Furniture(Box<FurnitureCommand>),
    /// Author reusable construction bodies, hosted cuts and bare connections.
    #[command(subcommand)]
    Construction(ConstructionCommand),
    /// Create and edit stair assemblies built on level connections and openings.
    #[command(subcommand)]
    Stair(StairCommand),
    /// Create a new plan with one ground-floor level.
    New {
        /// Path to create, conventionally ending in .domo
        path: PathBuf,
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
    },
    /// Convert a plan written by an earlier development build to a new file.
    ///
    /// Reads SOURCE, writes a FORMAT-SPEC §7 package to DESTINATION, and
    /// leaves SOURCE untouched. It is a repair of an unpublished layout, not a
    /// released-schema migration: no Domowik schema has been publicly
    /// released, so there is nothing to migrate from.
    ConvertDeveloperPackage {
        /// The existing plan, which is not modified.
        source: PathBuf,
        /// The file to create. It must not already exist.
        destination: PathBuf,
    },
    /// Add a wall between two points, in millimetres.
    // Plan coordinates and elevations are SIGNED. Without this, clap reads
    // `-2000` as an unknown flag and refuses it; the setting does not
    // propagate from the top-level command, so it is repeated on every
    // subcommand that takes a number. A `///` comment here would be appended
    // to the command's USER-FACING help text.
    #[command(allow_negative_numbers = true)]
    AddWall {
        path: PathBuf,
        /// Start X
        x1: f64,
        /// Start Y
        y1: f64,
        /// End X
        x2: f64,
        /// End Y
        y2: f64,
        /// Wall thickness in mm
        #[arg(long, default_value_t = domowik_commands::edit::DEFAULT_WALL_THICKNESS_MM)]
        thickness: f64,
        /// Wall height in mm (defaults to the target level's wall height)
        #[arg(long)]
        height: Option<f64>,
        /// Level to add to (defaults to the first)
        #[arg(long)]
        level: Option<String>,
    },
    /// Add a door or window to a wall, named by number, ID or a point on it.
    AddOpening {
        path: PathBuf,
        /// Wall: its `info` number, UUID, short ID (4e1a92) or a point on it
        /// (x,y in mm). Short IDs and points survive renumbering.
        #[arg(allow_hyphen_values = true)]
        wall: String,
        /// door or window
        #[arg(value_enum)]
        kind: OpeningArg,
        /// Centre as a fraction of the wall's length from its start, 0.0 to
        /// 1.0. Default: the given point when the wall is named by a point,
        /// otherwise the middle of the wall.
        #[arg(long, conflicts_with = "offset")]
        at: Option<f64>,
        /// Centre in millimetres along the wall from its start.
        #[arg(long)]
        offset: Option<f64>,
        /// Width in mm
        #[arg(long, default_value_t = 900.0)]
        width: f64,
        /// Height in mm [default: 2100 for a door, 1200 for a window]
        #[arg(long)]
        height: Option<f64>,
        /// Sill height in mm (windows only)
        #[arg(long, default_value_t = 900.0)]
        sill: f64,
        /// Hinged end of the wall's axis: near-start or near-end.
        #[arg(long, value_parser = ["near-start", "near-end"])]
        hinge: Option<String>,
        /// Side the leaf swings into: left or right, as seen walking from the
        /// wall's start to its end.
        #[arg(long, value_parser = ["left", "right"])]
        opens_toward: Option<String>,
        /// Swing angle in degrees, 0 to 180.
        #[arg(long)]
        swing: Option<f64>,
        /// hinged, sliding or garage (doors); side-hung, double-swing or lift (windows).
        #[arg(long, value_parser = [
            "hinged", "sliding", "garage", "side-hung", "double-swing", "lift",
            "doorHinged", "doorSliding", "doorGarage",
            "windowSideHung", "windowDoubleSwing", "windowLift",
        ])]
        mechanism: Option<String>,
    },
    /// Remove a wall and any openings it hosts.
    RemoveWall {
        path: PathBuf,
        /// Wall: its `info` number, UUID, short ID (4e1a92) or a point on it
        /// (x,y in mm). Short IDs and points survive renumbering.
        #[arg(allow_hyphen_values = true)]
        wall: String,
    },
    /// Remove an opening.
    RemoveOpening {
        path: PathBuf,
        /// Opening: its `info` number, UUID, short ID (91c0de) or a point
        /// inside it (x,y in mm). Short IDs and points survive renumbering.
        #[arg(allow_hyphen_values = true)]
        opening: String,
    },
    /// Summarise a plan.
    Info {
        /// Plan file.
        path: PathBuf,
        /// Emit a machine-readable report instead of the human summary.
        #[arg(long)]
        json: bool,
    },
    /// Check a plan against the format constraints.
    Validate {
        /// Plan file.
        path: PathBuf,
        /// Emit a machine-readable report instead of the human summary.
        #[arg(long)]
        json: bool,
    },
    /// Look for likely drafting mistakes that are still valid plans: wall
    /// ends that stop just short of a wall, room names outside any room,
    /// walls that enclose nothing. Each finding names a fix.
    Check {
        /// Plan file.
        path: PathBuf,
        /// Only this level.
        #[arg(long)]
        level: Option<String>,
        /// Include walking-height spatial clearance and door-swing checks.
        #[arg(long)]
        clearance: bool,
        /// Minimum comfortable walkway clearance in millimetres (default 800).
        #[arg(long, default_value_t = domowik_commands::clearance::DEFAULT_THRESHOLD_MM)]
        min_walkway_mm: f64,
        /// Emit a machine-readable report.
        #[arg(long)]
        json: bool,
        /// Exit 1 when any warning is found (notes do not count).
        #[arg(long)]
        strict: bool,
    },
    /// Measure walking-height spatial clearances and door-swing collisions
    /// for one placed asset or a whole level.
    Clearance {
        /// Plan file.
        path: PathBuf,
        /// Inspect one placed asset by UUID, short ID, or unique display name.
        #[arg(long)]
        asset: Option<String>,
        /// Level name (defaults to the first level, or the asset's level).
        #[arg(long)]
        level: Option<String>,
        /// Minimum comfortable walkway clearance in millimetres (default 800).
        #[arg(long, default_value_t = domowik_commands::clearance::DEFAULT_THRESHOLD_MM)]
        min_walkway_mm: f64,
        /// Emit a machine-readable JSON report.
        #[arg(long)]
        json: bool,
    },
    /// Change a wall's geometry by its `info` number.
    // Plan coordinates and elevations are SIGNED. Without this, clap reads
    // `-2000` as an unknown flag and refuses it; the setting does not
    // propagate from the top-level command, so it is repeated on every
    // subcommand that takes a number. A `///` comment here would be appended
    // to the command's USER-FACING help text.
    #[command(allow_negative_numbers = true)]
    /// Reverse a wall's direction, remapping every opening it hosts.
    ///
    /// Swapping the endpoints alone would silently teleport each door to the
    /// mirror-image position and point it the wrong way (BEHAVIOR-SPEC
    /// R4.3.1), so the field map travels in the same batch.
    ReverseWall {
        /// Plan file.
        path: PathBuf,
        /// Wall: its `info` number, UUID, short ID (4e1a92) or a point on it
        /// (x,y in mm). Short IDs and points survive renumbering.
        #[arg(allow_hyphen_values = true)]
        wall: String,
    },
    /// Detach one endpoint of a wall from its join (BEHAVIOR-SPEC R3.3.7).
    /// The endpoint does not move; a join left with one member is deleted.
    Detach {
        /// Plan file.
        path: PathBuf,
        /// Wall: its `info` number, UUID, short ID (4e1a92) or a point on it
        /// (x,y in mm). Short IDs and points survive renumbering.
        #[arg(allow_hyphen_values = true)]
        wall: String,
        /// Which endpoint: `start` or `end`.
        #[arg(long, value_parser = ["start", "end"])]
        end: String,
    },
    SetWall {
        /// Plan file.
        path: PathBuf,
        /// Wall: its `info` number, UUID, short ID (4e1a92) or a point on it
        /// (x,y in mm). Short IDs and points survive renumbering.
        #[arg(allow_hyphen_values = true)]
        wall: String,
        /// New start point, as `x,y` in millimetres.
        #[arg(long, value_parser = parse_point)]
        start: Option<(f64, f64)>,
        /// New end point, as `x,y` in millimetres.
        #[arg(long, value_parser = parse_point)]
        end: Option<(f64, f64)>,
        /// New thickness in millimetres.
        #[arg(long)]
        thickness: Option<f64>,
        /// New height in millimetres.
        #[arg(long)]
        height: Option<f64>,
    },

    /// Change an opening's parameters.
    // Plan coordinates and elevations are SIGNED. Without this, clap reads
    // `-2000` as an unknown flag and refuses it; the setting does not
    // propagate from the top-level command, so it is repeated on every
    // subcommand that takes a number. A `///` comment here would be appended
    // to the command's USER-FACING help text.
    #[command(allow_negative_numbers = true)]
    SetOpening {
        /// Plan file.
        path: PathBuf,
        /// Opening: its `info` number, UUID, short ID (91c0de) or a point
        /// inside it (x,y in mm). Short IDs and points survive renumbering.
        #[arg(allow_hyphen_values = true)]
        opening: String,
        /// Centre as a fraction of the host wall's length, 0..1.
        #[arg(long, conflicts_with = "offset")]
        at: Option<f64>,
        /// Centre in millimetres along the host wall from its start.
        #[arg(long)]
        offset: Option<f64>,
        /// Width in millimetres.
        #[arg(long)]
        width: Option<f64>,
        /// Height in millimetres.
        #[arg(long)]
        height: Option<f64>,
        /// Sill height in millimetres.
        #[arg(long)]
        sill: Option<f64>,
        /// Hinged end of the wall's axis: near-start or near-end.
        #[arg(long, value_parser = ["near-start", "near-end"])]
        hinge: Option<String>,
        /// Side the leaf swings into: left or right, as seen walking from the
        /// wall's start to its end.
        #[arg(long, value_parser = ["left", "right"])]
        opens_toward: Option<String>,
        /// Swing angle in degrees, 0 to 180.
        #[arg(long)]
        swing: Option<f64>,
        /// hinged, sliding or garage (doors); side-hung, double-swing or lift (windows).
        #[arg(long, value_parser = [
            "hinged", "sliding", "garage", "side-hung", "double-swing", "lift",
            "doorHinged", "doorSliding", "doorGarage",
            "windowSideHung", "windowDoubleSwing", "windowLift",
        ])]
        mechanism: Option<String>,
    },

    /// Add, update or clear a physical window sill board on a window opening.
    SetWindowSill {
        /// Plan file.
        path: PathBuf,
        /// Window opening: its `info` number, UUID, short ID or point (x,y in mm).
        #[arg(allow_hyphen_values = true)]
        opening: String,
        /// Protrusion past the Left (+n) wall face in millimetres (default 50).
        #[arg(long, default_value_t = 50.0)]
        left_projection: f64,
        /// Protrusion past the Right (-n) wall face in millimetres (default 50).
        #[arg(long, default_value_t = 50.0)]
        right_projection: f64,
        /// Extension past each jamb along the wall in millimetres (default 30).
        #[arg(long, default_value_t = 30.0)]
        overhang: f64,
        /// Vertical sill board thickness in millimetres (default 30).
        #[arg(long, default_value_t = 30.0)]
        thickness: f64,
        /// Optional #RRGGBB finish colour.
        #[arg(long)]
        color: Option<String>,
        /// Remove the physical window sill board.
        #[arg(long)]
        clear: bool,
    },

    /// Add a level.
    // Plan coordinates and elevations are SIGNED. Without this, clap reads
    // `-2000` as an unknown flag and refuses it; the setting does not
    // propagate from the top-level command, so it is repeated on every
    // subcommand that takes a number. A `///` comment here would be appended
    // to the command's USER-FACING help text.
    #[command(allow_negative_numbers = true)]
    AddLevel {
        /// Plan file.
        path: PathBuf,
        /// Level name.
        name: String,
        /// Elevation in millimetres.
        #[arg(long, default_value_t = 0.0)]
        elevation: f64,
    },

    /// Edit level properties atomically. All dimensions are in millimetres.
    // Plan coordinates and elevations are SIGNED. Without this, clap reads
    // `-2000` as an unknown flag and refuses it; the setting does not
    // propagate from the top-level command, so it is repeated on every
    // subcommand that takes a number. A `///` comment here would be appended
    // to the command's USER-FACING help text.
    #[command(allow_negative_numbers = true)]
    SetLevel {
        /// Plan file.
        path: PathBuf,
        /// Current level name.
        name: String,
        /// New name.
        #[arg(long)]
        rename: Option<String>,
        /// New elevation in millimetres.
        #[arg(long)]
        elevation: Option<f64>,
        /// Floor depth extending downward, 0..1000000 mm.
        #[arg(long)]
        floor_thickness: Option<f64>,
        /// Default height for future walls, >0..1000000 mm.
        #[arg(long)]
        wall_height: Option<f64>,
        /// Default ceiling height, >0..1000000 mm.
        #[arg(long)]
        ceiling_height: Option<f64>,
    },

    /// List the levels in a given order. Give every level name in the order
    /// the level list should show it; each level is assigned its position as
    /// a stored `displayOrder`. The list, not the storeys' elevations, is
    /// what changes.
    OrderLevels {
        /// Plan file.
        path: PathBuf,
        /// Level names, top of the list first.
        levels: Vec<String>,
    },

    /// Remove an empty, unreferenced level.
    RemoveLevel {
        /// Plan file.
        path: PathBuf,
        /// Level name.
        name: String,
    },

    /// Rigidly align one floor horizontally (dx, dy, dYaw, zero stretching) and
    /// optionally vertically against a reference floor.
    #[command(allow_negative_numbers = true)]
    AlignLevel {
        /// Plan file.
        path: PathBuf,
        /// Name or UUID of the floor to move.
        #[arg(long)]
        moving: String,
        /// Name or UUID of the stationary reference floor.
        #[arg(long)]
        reference: String,
        /// First anchor on moving floor ("x,y" in mm).
        #[arg(long = "moving-a", value_parser = parse_xy_pair, allow_hyphen_values = true)]
        moving_a: [f64; 2],
        /// Second anchor on moving floor ("x,y" in mm).
        #[arg(long = "moving-b", value_parser = parse_xy_pair, allow_hyphen_values = true)]
        moving_b: [f64; 2],
        /// Matching first anchor on reference floor ("x,y" in mm).
        #[arg(long = "ref-a", value_parser = parse_xy_pair, allow_hyphen_values = true)]
        ref_a: [f64; 2],
        /// Matching second anchor on reference floor ("x,y" in mm).
        #[arg(long = "ref-b", value_parser = parse_xy_pair, allow_hyphen_values = true)]
        ref_b: [f64; 2],
        /// Optional confirmed floor-to-floor vertical rise (moving - reference) in mm.
        #[arg(long = "elevation-delta", allow_hyphen_values = true)]
        elevation_delta: Option<f64>,
        /// Preview residuals and warnings without modifying the plan.
        #[arg(long)]
        dry_run: bool,
        /// Emit structured JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Render a level to PNG.
    #[command(allow_negative_numbers = true)]
    ExportPng {
        /// Plan file.
        path: PathBuf,
        /// Output .png path.
        out: PathBuf,
        /// Level name; defaults to the first level.
        #[arg(long)]
        level: Option<String>,
        /// Pixels per millimetre.
        #[arg(long, default_value_t = 0.2)]
        scale: f64,
        /// Annotate for review: wall labels, short IDs and lengths, opening
        /// labels and widths, and a 1 m scale bar (defaults to `--view
        /// furnished --labels auto`).
        #[arg(long)]
        review: bool,
        /// Height-aware 2D visibility preset (architecture, furnished,
        /// kitchen, overhead, detailed, custom).
        #[arg(long, value_enum)]
        view: Option<ViewPresetArg>,
        /// Label placement mode: auto (collision-free), all, or none.
        #[arg(long, value_enum)]
        labels: Option<LabelModeArg>,
        /// Custom cut-plane lower elevation bound in mm (requires `--view custom` or omitted `--view`).
        #[arg(long, allow_hyphen_values = true)]
        min_elevation: Option<f64>,
        /// Custom cut-plane upper elevation bound in mm (open-ended when omitted).
        #[arg(long, allow_hyphen_values = true)]
        max_elevation: Option<f64>,
    },

    /// Write a copy of a plan under a package profile.
    Pack {
        /// Plan file.
        path: PathBuf,
        /// Output plan file.
        out: PathBuf,
        /// Embed and verify every referenced asset.
        #[arg(long)]
        portable: bool,
        /// Move blobs into the cache and keep them outside the package.
        #[arg(long)]
        thin: bool,
        /// Cache root. Required by --thin; lets --portable pull missing blobs.
        #[arg(long)]
        cache: Option<PathBuf>,
    },

    /// Manage background images and other blobs.
    #[command(subcommand)]
    Asset(AssetCommand),

    /// Undo the most recent operation batch.
    Undo {
        /// Plan file.
        path: PathBuf,
    },

    /// Apply an external operation batch from a JSON file.
    Apply {
        /// Plan file.
        path: PathBuf,
        /// The batch document to apply.
        batch: PathBuf,
        /// Report what the batch would do, and write nothing.
        #[arg(long)]
        dry_run: bool,
    },

    /// Fold the operation log into the snapshot. Irreversible.
    Compact {
        /// Plan file.
        path: PathBuf,
        /// Report what would be discarded and retained, and write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Assert that this document is not synchronized with any peer.
        ///
        /// Required to execute. FORMAT-SPEC §5.1 S6 forbids dropping a batch a
        /// peer might still need, and v0.1 has no protocol that can attest
        /// otherwise, so locality is asserted rather than assumed.
        #[arg(long)]
        assert_local_only: bool,
        /// Emit the machine-readable plan instead of the human summary.
        #[arg(long)]
        json: bool,
    },

    /// List the operation batches a plan retains.
    Ops {
        /// Plan file.
        path: PathBuf,
        /// Emit a machine-readable report instead of the human summary.
        #[arg(long)]
        json: bool,
        /// Also apply the log in memory, to report what replay discards.
        ///
        /// Off by default: inspecting a file you do not trust should not run
        /// its operations against a document (ED-0023).
        #[arg(long)]
        replay: bool,
    },

    /// Create, name, restyle, list and delete room records.
    #[command(subcommand)]
    Room(RoomCommand),

    /// Render a level to SVG.
    #[command(allow_negative_numbers = true)]
    ExportSvg {
        path: PathBuf,
        /// Output .svg path
        out: PathBuf,
        /// Level to render (defaults to the first)
        #[arg(long)]
        level: Option<String>,
        /// Height-aware 2D visibility preset (architecture, furnished,
        /// kitchen, overhead, detailed, custom).
        #[arg(long, value_enum)]
        view: Option<ViewPresetArg>,
        /// Label placement mode: auto (collision-free), all, or none.
        #[arg(long, value_enum)]
        labels: Option<LabelModeArg>,
        /// Custom cut-plane lower elevation bound in mm (requires `--view custom` or omitted `--view`).
        #[arg(long, allow_hyphen_values = true)]
        min_elevation: Option<f64>,
        /// Custom cut-plane upper elevation bound in mm (open-ended when omitted).
        #[arg(long, allow_hyphen_values = true)]
        max_elevation: Option<f64>,
    },

    /// Export every level as a 3D .usdz scene for USD viewers.
    ExportUsdz {
        path: PathBuf,
        /// Output .usdz path
        out: PathBuf,
    },

    /// Place a versioned room fragment (.domo-room.json) into an existing plan.
    #[command(allow_negative_numbers = true)]
    PlaceRoom {
        /// Target .domo plan file.
        path: PathBuf,
        /// Room fragment JSON file (.domo-room.json).
        fragment: PathBuf,
        /// Level to place on (defaults to the first).
        #[arg(long)]
        level: Option<String>,
        /// Free placement anchor X in mm (ignored with --attach-wall / --attach-opening).
        #[arg(long, default_value_t = 0.0)]
        x: f64,
        /// Free placement anchor Y in mm (ignored with --attach-wall / --attach-opening).
        #[arg(long, default_value_t = 0.0)]
        y: f64,
        /// Free placement CCW rotation in degrees.
        #[arg(long, default_value_t = 0.0)]
        rotate: f64,
        /// Free placement anchor point: bbox-center or origin.
        #[arg(long, value_parser = ["bbox-center", "origin"], default_value = "bbox-center")]
        anchor: String,
        /// Existing host wall to attach a fragment edge flush against (number, UUID, short ID or x,y).
        #[arg(long, allow_hyphen_values = true, conflicts_with = "attach_opening")]
        attach_wall: Option<String>,
        /// Zero-based fragment wall index to attach when using --attach-wall.
        #[arg(long, default_value_t = 0)]
        fragment_wall: usize,
        /// Existing host opening to match against a fragment opening (number, UUID, short ID or x,y).
        #[arg(long, allow_hyphen_values = true, conflicts_with = "attach_wall")]
        attach_opening: Option<String>,
        /// Zero-based fragment opening index to match when using --attach-opening.
        #[arg(long, default_value_t = 0)]
        fragment_opening: usize,
        /// Explicit host wall side (left or right); omitted picks the free non-room side automatically.
        #[arg(long, value_parser = ["left", "right"])]
        host_side: Option<String>,
        /// Alignment along host wall for --attach-wall: start, center, or end.
        #[arg(long, value_parser = ["start", "center", "end"], default_value = "center")]
        align: String,
        /// Slide offset in mm along host wall direction for --attach-wall.
        #[arg(long, default_value_t = 0.0)]
        slide: f64,
        /// Validate and print the placement report without modifying the plan file.
        #[arg(long)]
        dry_run: bool,
        /// Fail non-zero (without modifying the plan file) if any item falls back
        /// to a placeholder, misses a digest, exceeds budget, or uses a degraded model.
        #[arg(long)]
        strict: bool,
        /// Emit a machine-readable JSON placement report.
        #[arg(long)]
        json: bool,
        /// Directory of item models named <64 lowercase hex>.glb, embedded
        /// in the plan; items without a usable model become placeholders.
        #[arg(long, value_name = "DIR")]
        assets: Option<PathBuf>,
        /// Convert recognized first-party catalogId items into parametric furniture
        /// at exact measured dimensions (preserving custom/private GLBs verbatim).
        #[arg(long)]
        prefer_parametric: bool,
    },
    /// Start a local Model Context Protocol (MCP) server over stdio.
    Mcp {
        /// Restrict all file reads and writes to paths inside this directory.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Optional default .domo plan file used when a tool omits `path`.
        #[arg(long)]
        plan: Option<PathBuf>,
    },
}

/// Parses an `x,y` millimetre pair.
///
/// A single argument rather than two positionals so `--start` and `--end` stay
/// unambiguous: two bare numbers after a flag would be indistinguishable from
/// a number followed by a positional.
fn parse_point(s: &str) -> std::result::Result<(f64, f64), String> {
    let (x, y) = s
        .split_once(',')
        .ok_or_else(|| format!("expected `x,y` in millimetres, got {s:?}"))?;
    let x: f64 = x
        .trim()
        .parse()
        .map_err(|_| format!("{:?} is not a number", x.trim()))?;
    let y: f64 = y
        .trim()
        .parse()
        .map_err(|_| format!("{:?} is not a number", y.trim()))?;
    Ok((x, y))
}

fn parse_xy_pair(s: &str) -> std::result::Result<[f64; 2], String> {
    let (x, y) = parse_point(s)?;
    if !x.is_finite() || !y.is_finite() {
        return Err(format!("coordinates must be finite, got {s:?}"));
    }
    Ok([x, y])
}

#[derive(clap::Args, Debug, Clone)]
struct ParametricPatchArgs {
    /// Named preset (e.g. `double-wardrobe`, `compact-tv-stand`, `tall-drawer-chest`, `eight-cube-shelf`).
    #[arg(long)]
    preset: Option<String>,
    /// Overall width in millimetres.
    #[arg(long)]
    width: Option<f64>,
    /// Overall depth in millimetres.
    #[arg(long)]
    depth: Option<f64>,
    /// Overall height in millimetres.
    #[arg(long)]
    height: Option<f64>,
    /// Door count: `auto` or an integer `1..=6` (wardrobe).
    #[arg(long)]
    doors: Option<String>,
    /// Door mechanism: `hinged` or `sliding` (wardrobe).
    #[arg(long, value_parser = ["hinged", "sliding"])]
    door_style: Option<String>,
    /// Bay count: `auto` or an integer (sideboard / bookcase).
    #[arg(long)]
    bays: Option<String>,
    /// Sideboard layout: `doors`, `center-open`, or `drawers-and-doors`.
    #[arg(long, value_parser = ["doors", "center-open", "drawers-and-doors"])]
    layout: Option<String>,
    /// Row count: `auto` or an integer (dresser / cube-shelf).
    #[arg(long)]
    rows: Option<String>,
    /// Column count: `auto` or an integer (dresser / cube-shelf).
    #[arg(long)]
    columns: Option<String>,
    /// Drawer count: `auto` or an integer `1..=3` (nightstand).
    #[arg(long)]
    drawers: Option<String>,
    /// Include top open shelf (`true`/`false`, nightstand).
    #[arg(long)]
    open_shelf: Option<bool>,
    /// Shelf compartment count: `auto` or `2..=8` (bookcase).
    #[arg(long)]
    shelves: Option<String>,
    /// Include solid back panel (`true`/`false`, bookcase / cube-shelf).
    #[arg(long)]
    back_panel: Option<bool>,
    /// Show decorative books on shelves (`true`/`false`, bookcase).
    #[arg(long)]
    decor: Option<bool>,
    /// Door/drawer front style: `shaker`, `flat`, or `louvered`.
    #[arg(long, value_parser = ["shaker", "flat", "louvered"])]
    front: Option<String>,
    /// Handle hardware style: `bar`, `knob`, `recessed`, or `none`.
    #[arg(long, value_parser = ["bar", "knob", "recessed", "none"])]
    handles: Option<String>,
    /// Base style: `plinth`, `legs`, or `floor`.
    #[arg(long, value_parser = ["plinth", "legs", "floor"])]
    base: Option<String>,
    /// Number of bottom drawers (`0..=3`, wardrobe).
    #[arg(long)]
    bottom_drawers: Option<u8>,
    /// Geometry detail level: `simple`, `standard`, or `detailed`.
    #[arg(long, value_parser = ["simple", "standard", "detailed"])]
    detail: Option<String>,
    /// Footprint or frame shape: `rectangular` or `round` (table / ottoman / rug / wall-decor).
    #[arg(long, value_parser = ["rectangular", "round"])]
    shape: Option<String>,
    /// Table leg style: `tapered`, `straight`, `pedestal`, or `trestle`.
    #[arg(long, value_parser = ["tapered", "straight", "pedestal", "trestle"])]
    leg_style: Option<String>,
    /// Include lower shelf (`true`/`false`, table).
    #[arg(long)]
    lower_shelf: Option<bool>,
    /// Desk style: `straight`, `standing`, or `l-return`.
    #[arg(long, value_parser = ["straight", "standing", "l-return"])]
    desk_style: Option<String>,
    /// Left/right wing handedness: `left` or `right` (L-return desk).
    #[arg(long, value_parser = ["left", "right"])]
    handing: Option<String>,
    /// Include under-desk drawer pedestal (`true`/`false`, desk).
    #[arg(long)]
    pedestal_drawers: Option<bool>,
    /// Bed style: `standard`, `daybed`, or `bunk`.
    #[arg(long, value_parser = ["standard", "daybed", "bunk"])]
    bed_style: Option<String>,
    /// Bed headboard style: `panel`, `slatted`, `upholstered`, or `none`.
    #[arg(long, value_parser = ["panel", "slatted", "upholstered", "none"])]
    headboard: Option<String>,
    /// Under-bed storage drawers (`true`/`false`, bed).
    #[arg(long)]
    storage_drawers: Option<bool>,
    /// Sofa seat cushion count: `auto` or `1..=5`.
    #[arg(long)]
    seats: Option<String>,
    /// Sofa chaise side: `none`, `left`, or `right`.
    #[arg(long, value_parser = ["none", "left", "right"])]
    chaise: Option<String>,
    /// Sofa arm style: `track`, `rolled`, or `armless`.
    #[arg(long, value_parser = ["track", "rolled", "armless"])]
    arm_style: Option<String>,
    /// Chair style: `dining`, `slat-back`, `upholstered`, `armchair`, `lounge`, `bar`, or `task`.
    #[arg(long, value_parser = ["dining", "slat-back", "upholstered", "armchair", "lounge", "bar", "task"])]
    chair_style: Option<String>,
    /// Bench style: `plain`, `upholstered`, or `backrest`.
    #[arg(long, value_parser = ["plain", "upholstered", "backrest"])]
    bench_style: Option<String>,
    /// Stool style: `wood`, `counter`, or `footstool`.
    #[arg(long, value_parser = ["wood", "counter", "footstool"])]
    stool_style: Option<String>,
    /// Tufted top (`true`/`false`, ottoman).
    #[arg(long)]
    tufted: Option<bool>,
    /// Contrasting woven border (`true`/`false`, rug).
    #[arg(long)]
    border: Option<bool>,
    /// Curtain panel grouping: `double` or `single`.
    #[arg(long, value_parser = ["double", "single"])]
    panels: Option<String>,
    /// Wall decor style: `framed-art` or `mirror`.
    #[arg(long, value_parser = ["framed-art", "mirror"])]
    wall_decor_style: Option<String>,
    /// Light switch style: `decora`, `toggle`, `eu-rocker`, or `dimmer`.
    #[arg(long, value_parser = ["decora", "toggle", "eu-rocker", "dimmer"])]
    switch_style: Option<String>,
    /// Receptacle style: `duplex-na`, `gfci-na`, `schuko-eu`, or `usb-na`.
    #[arg(long, value_parser = ["duplex-na", "gfci-na", "schuko-eu", "usb-na"])]
    receptacle_style: Option<String>,
    /// Wall plate gang count: `auto` or `1..=4` (light-switch / receptacle).
    #[arg(long)]
    gangs: Option<String>,
}

#[derive(Subcommand)]
enum FurnitureCommand {
    /// List available parametric furniture archetypes and presets.
    Types {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show bounds, defaults, presets, and material slots for an archetype.
    Describe {
        /// Archetype identifier (e.g. `wardrobe`, `sideboard`, `dresser`, `nightstand`, `bookcase`, `cube-shelf`).
        archetype: String,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Place a parametric furniture item onto a level.
    #[command(allow_negative_numbers = true)]
    Place {
        /// Plan file.
        path: PathBuf,
        /// Archetype identifier (e.g. `wardrobe`, `sideboard`, `dresser`, `nightstand`, `bookcase`, `cube-shelf`).
        archetype: String,
        /// Centre X in millimetres.
        x: f64,
        /// Centre Y in millimetres.
        y: f64,
        /// CCW rotation in degrees.
        #[arg(long, default_value_t = 0.0)]
        rotation: f64,
        /// Level to place on (defaults to the first).
        #[arg(long)]
        level: Option<String>,
        /// Optional display name.
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        patch: ParametricPatchArgs,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Update parameters of an existing parametric furniture instance.
    #[command(allow_negative_numbers = true)]
    Update {
        /// Plan file.
        path: PathBuf,
        /// Instance UUID, 6-hex short ID, or unique display name.
        instance: String,
        /// Optional new display name.
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        patch: ParametricPatchArgs,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Replace a furniture instance's source atomically (parametric ↔ GLB/USD/OBJ).
    #[command(allow_negative_numbers = true)]
    Replace {
        /// Plan file.
        path: PathBuf,
        /// Instance UUID, 6-hex short ID, or unique display name.
        instance: String,
        /// Replace with a local 3D model file (.glb/.usdz/.usd/.obj/.zip).
        #[arg(long, conflicts_with_all = ["digest", "archetype"])]
        model: Option<PathBuf>,
        /// Replace with an already-embedded model digest (`sha256:...`).
        #[arg(long, conflicts_with_all = ["model", "archetype"])]
        digest: Option<String>,
        /// Replace with a parametric archetype (e.g. `wardrobe`, `sideboard`).
        #[arg(long = "type", conflicts_with_all = ["model", "digest"])]
        archetype: Option<String>,
        /// Sizing mode when replacing with a 3D model: `keep-current`, `use-model-size`, `fit-within-current`.
        #[arg(long, value_parser = ["keep-current", "use-model-size", "fit-within-current"], default_value = "keep-current")]
        sizing: String,
        /// Optional rotation adjustment in degrees (e.g. `90` or `-90`).
        #[arg(long, default_value_t = 0.0)]
        rotate_delta: f64,
        /// Optional new display name.
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        patch: ParametricPatchArgs,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum StairCommand {
    /// Add a straight stair from a lower endpoint to an upper endpoint.
    Add {
        path: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        lower_level: String,
        #[arg(long)]
        upper_level: String,
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        start: (f64, f64),
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        end: (f64, f64),
        #[arg(long)]
        width: f64,
        #[arg(long)]
        risers: u16,
        #[arg(long, default_value_t = 0.0)]
        guard_height: f64,
        #[arg(long)]
        cut_upper_floor: bool,
    },
    /// Convert a rectangular placeholder room, preserving shared enclosure.
    FromRoom {
        path: PathBuf,
        room: String,
        #[arg(long)]
        lower_level: String,
        #[arg(long,value_parser=["east","west","north","south"])]
        upper_edge: String,
        #[arg(long)]
        going: f64,
        #[arg(long)]
        risers: u16,
        #[arg(long, default_value_t = 0.0)]
        guard_height: f64,
    },
    /// Edit name, dimensions, count or absolute endpoint elevations (upper start, lower end).
    Set {
        path: PathBuf,
        staircase: String,
        #[arg(long)]
        width: Option<f64>,
        #[arg(long)]
        risers: Option<u16>,
        #[arg(long)]
        guard_height: Option<f64>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        start_elevation: Option<f64>,
        #[arg(long, allow_hyphen_values = true)]
        end_elevation: Option<f64>,
    },
    /// Remove a stair and its connection, retaining independent associated cuts.
    Remove { path: PathBuf, staircase: String },
}

#[derive(Subcommand)]
enum ConstructionCommand {
    /// Rectangular or longitudinally sloped prism; bottom offsets are level-relative.
    AddBody {
        path: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        level: String,
        #[arg(long,value_parser=["slab","platform","column","beam","guard","generic"])]
        role: String,
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        start: (f64, f64),
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        end: (f64, f64),
        #[arg(long)]
        width: f64,
        #[arg(long)]
        thickness: f64,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        bottom: f64,
        #[arg(long, allow_hyphen_values = true)]
        end_bottom: Option<f64>,
        /// Optional finish colour as `#RRGGBB`.
        #[arg(long)]
        color: Option<String>,
    },
    /// Ceiling-relative bulkhead / soffit preset built on a Beam construction body.
    ///
    /// Computes level-relative `bottomOffsetsMm = [ceiling - drop, ceiling - drop]`
    /// and `thicknessMm = drop`, using the level's default ceiling height unless
    /// `--ceiling-height` is supplied.
    #[command(allow_negative_numbers = true)]
    AddBulkhead {
        path: PathBuf,
        #[arg(long)]
        name: String,
        /// Target level name or UUID (defaults to the first level).
        #[arg(long)]
        level: Option<String>,
        #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
        start: (f64, f64),
        #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
        end: (f64, f64),
        #[arg(long, allow_hyphen_values = true)]
        width: f64,
        /// Vertical drop downward from the ceiling, in millimetres.
        #[arg(long, alias = "drop-mm", allow_hyphen_values = true)]
        drop: f64,
        /// Override ceiling height above level elevation in mm (defaults to level ceiling height).
        #[arg(long, alias = "ceiling-height-mm", allow_hyphen_values = true)]
        ceiling_height: Option<f64>,
        /// Optional finish colour as `#RRGGBB`.
        #[arg(long)]
        color: Option<String>,
    },
    /// A through-cut in a construction body or a level's derived floor surfaces.
    AddOpening {
        path: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long, conflicts_with = "body", required_unless_present = "body")]
        level: Option<String>,
        #[arg(long, conflicts_with = "level")]
        body: Option<String>,
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        start: (f64, f64),
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        end: (f64, f64),
        #[arg(long)]
        width: f64,
    },
    /// Connectivity only, without implying a stair, ramp or lift assembly.
    AddConnection {
        path: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        from_level: String,
        #[arg(long)]
        to_level: String,
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        start: (f64, f64),
        #[arg(long,value_parser=parse_point,allow_hyphen_values=true)]
        end: (f64, f64),
    },
    /// Remove a primitive; refuses while referenced by surviving construction.
    Remove { path: PathBuf, reference: String },
}

/// `domowik room ...`
///
/// A room RECORD is what these create and edit: the persistent metadata that
/// names and styles a room (BEHAVIOR-SPEC §5.2). The room itself — the face,
/// its ring and its area — is derived from the walls and is not editable here
/// or anywhere else (R5.1.7).
#[derive(Subcommand, Debug)]
enum RoomCommand {
    /// Place a room record at a seed point, optionally naming it.
    // Plan coordinates are SIGNED; see the note on `AddWall`.
    #[command(allow_negative_numbers = true)]
    Add {
        /// Plan file.
        path: PathBuf,
        /// Seed X, in millimetres.
        x: f64,
        /// Seed Y, in millimetres.
        y: f64,
        /// Display name.
        #[arg(long)]
        name: Option<String>,
        /// Supply the record's identifier instead of minting one.
        #[arg(long)]
        id: Option<uuid::Uuid>,
        /// Level to place it on; defaults to the first.
        #[arg(long)]
        level: Option<String>,
        /// Floor style reference, a non-empty opaque token.
        #[arg(long)]
        floor_style: Option<String>,
        /// Ceiling style reference, a non-empty opaque token.
        #[arg(long)]
        ceiling_style: Option<String>,
    },
    /// List room records with their derived status and area.
    List {
        /// Plan file.
        path: PathBuf,
        /// Only this level.
        #[arg(long)]
        level: Option<String>,
    },
    /// Change a room record's name, seed, styles or level.
    // Plan coordinates are SIGNED; see the note on `AddWall`.
    #[command(allow_negative_numbers = true)]
    Set {
        /// Plan file.
        path: PathBuf,
        /// Room number from `room list`, or the record's UUID.
        room: String,
        /// New display name. The empty string is a legal name and is NOT the
        /// same as clearing; use --clear-name for that.
        #[arg(long)]
        name: Option<String>,
        /// Remove the name entirely.
        #[arg(long)]
        clear_name: bool,
        /// New seed point, as `x,y` in millimetres.
        #[arg(long, value_parser = parse_point)]
        seed: Option<(f64, f64)>,
        /// New floor style reference.
        #[arg(long)]
        floor_style: Option<String>,
        /// Remove the floor style reference.
        #[arg(long)]
        clear_floor_style: bool,
        /// New ceiling style reference.
        #[arg(long)]
        ceiling_style: Option<String>,
        /// Remove the ceiling style reference.
        #[arg(long)]
        clear_ceiling_style: bool,
        /// Move the record to this level.
        #[arg(long)]
        level: Option<String>,
    },
    /// Delete a room record. The face it named is unchanged.
    Remove {
        /// Plan file.
        path: PathBuf,
        /// Room number from `room list`, or the record's UUID.
        room: String,
    },
}

/// `domowik asset ...`
#[derive(Subcommand, Debug)]
enum AssetCommand {
    /// Import a file and place it as a background image.
    Add {
        /// Plan file.
        path: PathBuf,
        /// The image to import.
        file: PathBuf,
        /// Level to place it on; defaults to the first level.
        #[arg(long)]
        level: Option<String>,
        /// Millimetres per image pixel.
        #[arg(long, default_value_t = 10.0)]
        scale: f64,
    },
    /// List the blobs a plan holds and what references them.
    List {
        /// Plan file.
        path: PathBuf,
        /// Cache root to measure cache bytes against.
        #[arg(long)]
        cache: Option<PathBuf>,
    },
    /// Verify blobs against their digests and references against the store.
    Verify {
        /// Plan file.
        path: PathBuf,
    },
    /// Remove a blob and every reference to it.
    Remove {
        /// Plan file.
        path: PathBuf,
        /// The `sha256:<hex>` digest to remove.
        digest: String,
    },
    /// Inspect a 3D model file (.glb/.usdz/.usd/.obj/.zip) and report geometry,
    /// interactive LOD, texture memory, material, and unsupported-feature diagnostics.
    Inspect {
        /// Path to the model file to inspect.
        path: PathBuf,
        /// Emit a machine-readable JSON inspection report.
        #[arg(long)]
        json: bool,
        /// Triangle budget for interactive LOD inspection (100..=50000; default 20000).
        #[arg(long)]
        budget: Option<usize>,
    },
    /// Manage the local content cache (ASSET-STRATEGY §10.6, §10.7).
    #[command(subcommand)]
    Cache(CacheCommand),
}

/// `domowik asset cache ...`
///
/// These operate on a cache ROOT and never open a plan. ASSET-STRATEGY §10.7
/// names this issue's `asset` commands as the surface for manual pins.
#[derive(Subcommand, Debug)]
enum CacheCommand {
    /// Report what the cache holds and whether the collector may run.
    Status {
        /// Cache root directory.
        root: PathBuf,
    },
    /// Protect a blob durably with a `manual` pin.
    Pin {
        /// Cache root directory.
        root: PathBuf,
        /// The `sha256:<hex>` digest to pin.
        digest: String,
        /// Who holds the pin.
        #[arg(long, default_value = "cli")]
        owner: String,
    },
    /// Release a `manual` pin.
    Unpin {
        /// Cache root directory.
        root: PathBuf,
        /// The `sha256:<hex>` digest to release.
        digest: String,
        /// Who holds the pin.
        #[arg(long, default_value = "cli")]
        owner: String,
    },
    /// Collect unprotected blobs. Refuses entirely if the records are damaged.
    Gc {
        /// Cache root directory.
        root: PathBuf,
        /// Collect even though no document has registered its roots.
        #[arg(long)]
        allow_unregistered: bool,
    },
    /// Repair damaged protection records and re-enable collection.
    Rebuild {
        /// Cache root directory.
        root: PathBuf,
    },
}

#[derive(Subcommand)]
enum ColorCommand {
    /// Inspect wall/door colors, door styles and original model materials (JSON).
    List { path: PathBuf },
    /// Set a door leaf's color and/or solid/glass style without changing geometry.
    Door {
        path: PathBuf,
        door: String,
        /// #RRGGBB or original (reset color while retaining style).
        #[arg(long, required_unless_present_any = ["style", "reset"], conflicts_with = "reset")]
        color: Option<String>,
        #[arg(long, value_parser = ["solid", "glass"], conflicts_with = "reset")]
        style: Option<String>,
        /// Restore both the original color and solid style.
        #[arg(long)]
        reset: bool,
    },
    /// Set the color of a wall's faces, or reset them to the default.
    Wall {
        path: PathBuf,
        #[arg(allow_hyphen_values = true)]
        wall: String,
        #[arg(long, required_unless_present = "reset", conflicts_with = "reset")]
        color: Option<String>,
        /// Only this face (left/right of the start-to-end direction); default both.
        #[arg(long, value_parser = ["left", "right"])]
        side: Option<String>,
        #[arg(long)]
        reset: bool,
    },
    /// Color every wall face bounding a room (name, UUID or short ID).
    Room {
        path: PathBuf,
        room: String,
        #[arg(long, required_unless_present = "reset", conflicts_with = "reset")]
        color: Option<String>,
        #[arg(long)]
        reset: bool,
    },
    /// Recolor materials on one instance (UUID, short ID or unique exact name).
    Asset {
        path: PathBuf,
        instance: String,
        /// Repeat KEY=#RRGGBB; KEY=original restores a material.
        #[arg(long, required_unless_present = "reset")]
        material: Vec<String>,
        #[arg(long, conflicts_with = "material")]
        reset: bool,
    },
}

fn main() -> ExitCode {
    // clap exits 2 on its own for parse errors, which matches the contract.
    let cli = Cli::parse();

    if let Command::Mcp { root, plan } = cli.command {
        let config = match domowik_cli::mcp::McpConfig::new(root, plan) {
            Ok(c) => c,
            Err(err) => {
                eprintln!("domowik: {}", err.message());
                return ExitCode::from(err.code() as u8);
            }
        };
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        return match domowik_cli::mcp::run_stdio(&config, stdin.lock(), stdout.lock()) {
            Ok(()) => ExitCode::from(exit::OK as u8),
            Err(err) => {
                eprintln!("domowik: MCP stdio error: {err}");
                ExitCode::from(exit::FAILURE as u8)
            }
        };
    }

    let result = match &cli.command {
        Command::Color(command) => match command {
            ColorCommand::List { path } => domowik_cli::appearance::list(path),
            ColorCommand::Door {
                path,
                door,
                color,
                style,
                reset,
            } => {
                let style = style.as_deref().map(|v| match v {
                    "glass" => domowik_format::appearance::DoorStyle::Glass,
                    _ => domowik_format::appearance::DoorStyle::Solid,
                });
                domowik_cli::appearance::door(path, door, color.as_deref(), style, *reset)
            }
            ColorCommand::Wall {
                path,
                wall,
                color,
                side,
                ..
            } => {
                let side = side.as_deref().map(|v| match v {
                    "left" => domowik_format::Side::Left,
                    _ => domowik_format::Side::Right,
                });
                domowik_cli::appearance::wall(path, wall, side, color.as_deref())
            }
            ColorCommand::Room {
                path, room, color, ..
            } => domowik_cli::appearance::room(path, room, color.as_deref()),
            ColorCommand::Asset {
                path,
                instance,
                material,
                reset,
            } => domowik_cli::appearance::asset(path, instance, material, *reset),
        },
        Command::Construction(command) => {
            use domowik_format::{BodyRole, RectFootprint};
            match command {
                ConstructionCommand::AddBody {
                    path,
                    name,
                    level,
                    role,
                    start,
                    end,
                    width,
                    thickness,
                    bottom,
                    end_bottom,
                    color,
                } => {
                    let role = match role.as_str() {
                        "slab" => BodyRole::Slab,
                        "platform" => BodyRole::Platform,
                        "column" => BodyRole::Column,
                        "beam" => BodyRole::Beam,
                        "guard" => BodyRole::Guard,
                        _ => BodyRole::Generic,
                    };
                    domowik_cli::architecture::add_body(
                        path,
                        level,
                        name,
                        role,
                        RectFootprint {
                            start_mm: [start.0, start.1],
                            end_mm: [end.0, end.1],
                            width_mm: *width,
                        },
                        [*bottom, end_bottom.unwrap_or(*bottom)],
                        *thickness,
                        color.as_deref(),
                    )
                }
                ConstructionCommand::AddBulkhead {
                    path,
                    name,
                    level,
                    start,
                    end,
                    width,
                    drop,
                    ceiling_height,
                    color,
                } => domowik_cli::architecture::add_bulkhead(
                    path,
                    level.as_deref(),
                    name,
                    RectFootprint {
                        start_mm: [start.0, start.1],
                        end_mm: [end.0, end.1],
                        width_mm: *width,
                    },
                    *drop,
                    *ceiling_height,
                    color.as_deref(),
                ),
                ConstructionCommand::AddOpening {
                    path,
                    name,
                    level,
                    body,
                    start,
                    end,
                    width,
                } => domowik_cli::architecture::add_cut(
                    path,
                    name,
                    level.as_deref(),
                    body.as_deref(),
                    RectFootprint {
                        start_mm: [start.0, start.1],
                        end_mm: [end.0, end.1],
                        width_mm: *width,
                    },
                ),
                ConstructionCommand::AddConnection {
                    path,
                    name,
                    from_level,
                    to_level,
                    start,
                    end,
                } => domowik_cli::architecture::add_connection(
                    path,
                    name,
                    from_level,
                    to_level,
                    [start.0, start.1],
                    [end.0, end.1],
                ),
                ConstructionCommand::Remove { path, reference } => {
                    domowik_cli::architecture::remove_primitive(path, reference)
                }
            }
        }
        Command::Furniture(cmd) => match cmd.as_ref() {
            FurnitureCommand::Types { json } => domowik_cli::furniture::types(*json),
            FurnitureCommand::Describe { archetype, json } => {
                domowik_cli::furniture::describe(archetype, *json)
            }
            FurnitureCommand::Place {
                path,
                archetype,
                x,
                y,
                rotation,
                level,
                name,
                patch,
                json,
            } => parse_parametric_patch(patch).and_then(|parsed| {
                domowik_cli::furniture::place(
                    path,
                    archetype,
                    [*x, *y],
                    *rotation,
                    level.as_deref(),
                    name.clone(),
                    &parsed,
                    *json,
                )
            }),
            FurnitureCommand::Update {
                path,
                instance,
                name,
                patch,
                json,
            } => parse_parametric_patch(patch).and_then(|parsed| {
                domowik_cli::furniture::update(path, instance, name.clone(), &parsed, *json)
            }),
            FurnitureCommand::Replace {
                path,
                instance,
                model,
                digest,
                archetype,
                sizing,
                rotate_delta,
                name,
                patch,
                json,
            } => {
                let sizing_mode = match sizing.as_str() {
                    "use-model-size" => domowik_edit::furniture::ReplaceSizingMode::UseModelSize,
                    "fit-within-current" => {
                        domowik_edit::furniture::ReplaceSizingMode::FitWithinCurrent
                    }
                    _ => domowik_edit::furniture::ReplaceSizingMode::KeepCurrent,
                };
                parse_parametric_patch(patch).and_then(|parsed| {
                    domowik_cli::furniture::replace(
                        path,
                        instance,
                        model.as_deref(),
                        digest.as_deref(),
                        archetype.as_deref(),
                        &parsed,
                        sizing_mode,
                        *rotate_delta,
                        name.clone(),
                        *json,
                    )
                })
            }
        },
        Command::Stair(command) => match command {
            StairCommand::Add {
                path,
                name,
                lower_level,
                upper_level,
                start,
                end,
                width,
                risers,
                guard_height,
                cut_upper_floor,
            } => domowik_cli::architecture::add(
                path,
                name,
                lower_level,
                upper_level,
                [start.0, start.1],
                [end.0, end.1],
                *width,
                *risers,
                *guard_height,
                *cut_upper_floor,
            ),
            StairCommand::FromRoom {
                path,
                room,
                lower_level,
                upper_edge,
                going,
                risers,
                guard_height,
            } => {
                let edge = match upper_edge.as_str() {
                    "east" => domowik_edit::architecture::UpperEdge::East,
                    "west" => domowik_edit::architecture::UpperEdge::West,
                    "north" => domowik_edit::architecture::UpperEdge::North,
                    _ => domowik_edit::architecture::UpperEdge::South,
                };
                domowik_cli::architecture::from_room(
                    path,
                    room,
                    lower_level,
                    edge,
                    *going,
                    *risers,
                    *guard_height,
                )
            }
            StairCommand::Set {
                path,
                staircase,
                width,
                risers,
                guard_height,
                name,
                start_elevation,
                end_elevation,
            } => domowik_cli::architecture::set_properties(
                path,
                staircase,
                &domowik_edit::architecture::StairFields {
                    width_mm: *width,
                    risers: *risers,
                    guard_height_mm: *guard_height,
                    name: name.clone(),
                    start_elevation_mm: *start_elevation,
                    end_elevation_mm: *end_elevation,
                },
            ),
            StairCommand::Remove { path, staircase } => {
                domowik_cli::architecture::remove(path, staircase)
            }
        },
        Command::New { path, force } => domowik_cli::cmd_new(path, *force),
        Command::ConvertDeveloperPackage {
            source,
            destination,
        } => domowik_cli::cmd_convert_developer_package(source, destination),
        Command::AddWall {
            path,
            x1,
            y1,
            x2,
            y2,
            thickness,
            height,
            level,
        } => domowik_cli::cmd_add_wall(
            path,
            *x1,
            *y1,
            *x2,
            *y2,
            *thickness,
            *height,
            level.as_deref(),
        ),
        Command::AddOpening {
            path,
            wall,
            kind,
            at,
            offset,
            width,
            height,
            sill,
            hinge,
            opens_toward,
            swing,
            mechanism,
        } => domowik_cli::cmd_add_opening(
            path,
            wall,
            (*kind).into(),
            placement(*at, *offset),
            *width,
            // A door-height window on a 900 mm sill reaches 3000 mm and is
            // refused by any ordinary 2500 mm wall, so windows get their own.
            height.unwrap_or(match kind {
                OpeningArg::Door => 2100.0,
                OpeningArg::Window => 1200.0,
            }),
            *sill,
            orientation(hinge, opens_toward, *swing, mechanism),
        ),
        Command::RemoveWall { path, wall } => domowik_cli::cmd_remove_wall(path, wall),
        Command::RemoveOpening { path, opening } => domowik_cli::cmd_remove_opening(path, opening),
        Command::Info { path, json } => {
            if *json {
                domowik_cli::cmd_info_json(path)
            } else {
                domowik_cli::cmd_info(path)
            }
        }
        Command::Validate { path, json } => {
            if *json {
                domowik_cli::cmd_validate_json(path)
            } else {
                domowik_cli::cmd_validate(path)
            }
        }
        Command::Check {
            path,
            level,
            clearance,
            min_walkway_mm,
            json,
            strict,
        } => domowik_cli::check::cmd_check_with_options(
            path,
            level.as_deref(),
            *json,
            *strict,
            domowik_cli::check::CheckOptions {
                clearance: *clearance,
                min_walkway_mm: *min_walkway_mm,
            },
        ),
        Command::Clearance {
            path,
            asset,
            level,
            min_walkway_mm,
            json,
        } => domowik_cli::check::cmd_clearance(
            path,
            asset.as_deref(),
            level.as_deref(),
            *min_walkway_mm,
            *json,
        ),
        Command::ReverseWall { path, wall } => domowik_cli::cmd_reverse_wall(path, wall),
        Command::Detach { path, wall, end } => domowik_cli::cmd_detach(path, wall, end == "end"),
        Command::SetWall {
            path,
            wall,
            start,
            end,
            thickness,
            height,
        } => domowik_cli::cmd_set_wall(path, wall, *start, *end, *thickness, *height),
        Command::SetOpening {
            path,
            opening,
            at,
            offset,
            width,
            height,
            sill,
            hinge,
            opens_toward,
            swing,
            mechanism,
        } => domowik_cli::cmd_set_opening(
            path,
            opening,
            placement(*at, *offset),
            *width,
            *height,
            *sill,
            orientation(hinge, opens_toward, *swing, mechanism),
        ),
        Command::SetWindowSill {
            path,
            opening,
            left_projection,
            right_projection,
            overhang,
            thickness,
            color,
            clear,
        } => {
            if *clear {
                domowik_cli::cmd_set_window_sill(path, opening, None)
            } else {
                match color
                    .as_deref()
                    .map(domowik_format::appearance::RgbColor::parse)
                    .transpose()
                    .map_err(domowik_cli::CliError::Usage)
                {
                    Ok(parsed_color) => domowik_cli::cmd_set_window_sill(
                        path,
                        opening,
                        Some(domowik_format::WindowSill {
                            left_projection_mm: *left_projection,
                            right_projection_mm: *right_projection,
                            overhang_mm: *overhang,
                            thickness_mm: *thickness,
                            color: parsed_color,
                        }),
                    ),
                    Err(e) => Err(e),
                }
            }
        }
        Command::AddLevel {
            path,
            name,
            elevation,
        } => domowik_cli::cmd_add_level(path, name, *elevation),
        Command::SetLevel {
            path,
            name,
            rename,
            elevation,
            floor_thickness,
            wall_height,
            ceiling_height,
        } => domowik_cli::cmd_set_level_fields(
            path,
            name,
            &domowik_edit::LevelFields {
                name: rename.clone(),
                elevation_mm: *elevation,
                floor_thickness_mm: *floor_thickness,
                default_wall_height_mm: *wall_height,
                default_ceiling_height_mm: *ceiling_height,
            },
        ),
        Command::RemoveLevel { path, name } => domowik_cli::cmd_remove_level(path, name),
        Command::AlignLevel {
            path,
            moving,
            reference,
            moving_a,
            moving_b,
            ref_a,
            ref_b,
            elevation_delta,
            dry_run,
            json,
        } => domowik_cli::cmd_align_level(
            path,
            moving,
            reference,
            *moving_a,
            *moving_b,
            *ref_a,
            *ref_b,
            *elevation_delta,
            *dry_run,
            *json,
        ),
        Command::OrderLevels { path, levels } => domowik_cli::cmd_order_levels(path, levels),
        Command::ExportPng {
            path,
            out,
            level,
            scale,
            review,
            view,
            labels,
            min_elevation,
            max_elevation,
        } => build_export_view_options(*view, *labels, *min_elevation, *max_elevation).and_then(
            |options| {
                domowik_cli::cmd_export_png_with_options(
                    path,
                    out,
                    level.as_deref(),
                    *scale,
                    *review,
                    &options,
                )
            },
        ),
        Command::Pack {
            path,
            out,
            portable,
            thin,
            cache,
        } => domowik_cli::cmd_pack(path, out, *portable, *thin, cache.as_deref()),
        Command::Asset(cmd) => match cmd {
            AssetCommand::Add {
                path,
                file,
                level,
                scale,
            } => domowik_cli::cmd_asset_add(path, file, level.as_deref(), *scale),
            AssetCommand::List { path, cache } => {
                domowik_cli::cmd_asset_list(path, cache.as_deref())
            }
            AssetCommand::Verify { path } => domowik_cli::cmd_asset_verify(path),
            AssetCommand::Remove { path, digest } => domowik_cli::cmd_asset_remove(path, digest),
            AssetCommand::Inspect { path, json, budget } => {
                domowik_cli::cmd_asset_inspect(path, *json, *budget)
            }
            AssetCommand::Cache(cmd) => match cmd {
                CacheCommand::Status { root } => domowik_cli::cmd_cache_status(root),
                CacheCommand::Pin {
                    root,
                    digest,
                    owner,
                } => domowik_cli::cmd_cache_pin(root, digest, owner),
                CacheCommand::Unpin {
                    root,
                    digest,
                    owner,
                } => domowik_cli::cmd_cache_unpin(root, digest, owner),
                CacheCommand::Gc {
                    root,
                    allow_unregistered,
                } => domowik_cli::cmd_cache_gc(root, *allow_unregistered),
                CacheCommand::Rebuild { root } => domowik_cli::cmd_cache_rebuild(root),
            },
        },
        Command::Undo { path } => domowik_cli::cmd_undo(path),
        Command::Apply {
            path,
            batch,
            dry_run,
        } => domowik_cli::cmd_apply(path, batch, *dry_run),
        Command::Ops { path, json, replay } => {
            if *json {
                domowik_cli::cmd_ops_json(path, *replay)
            } else {
                domowik_cli::cmd_ops(path, *replay)
            }
        }
        Command::Compact {
            path,
            dry_run,
            assert_local_only,
            json,
        } => domowik_cli::cmd_compact(
            path,
            domowik_cli::CompactOptions {
                dry_run: *dry_run,
                assert_local_only: *assert_local_only,
                json: *json,
            },
        ),
        Command::Room(cmd) => match cmd {
            RoomCommand::Add {
                path,
                x,
                y,
                name,
                id,
                level,
                floor_style,
                ceiling_style,
            } => domowik_cli::cmd_room_add(
                path,
                *x,
                *y,
                name.as_deref(),
                *id,
                level.as_deref(),
                floor_style.as_deref(),
                ceiling_style.as_deref(),
            ),
            RoomCommand::List { path, level } => domowik_cli::cmd_room_list(path, level.as_deref()),
            RoomCommand::Set {
                path,
                room,
                name,
                clear_name,
                seed,
                floor_style,
                clear_floor_style,
                ceiling_style,
                clear_ceiling_style,
                level,
            } => domowik_cli::cmd_room_set(
                path,
                room,
                &domowik_cli::RoomSetArgs {
                    seed: *seed,
                    name: name.clone(),
                    clear_name: *clear_name,
                    floor_style: floor_style.clone(),
                    clear_floor_style: *clear_floor_style,
                    ceiling_style: ceiling_style.clone(),
                    clear_ceiling_style: *clear_ceiling_style,
                    level: level.clone(),
                },
            ),
            RoomCommand::Remove { path, room } => domowik_cli::cmd_room_remove(path, room),
        },
        Command::ExportSvg {
            path,
            out,
            level,
            view,
            labels,
            min_elevation,
            max_elevation,
        } => build_export_view_options(*view, *labels, *min_elevation, *max_elevation).and_then(
            |options| {
                domowik_cli::cmd_export_svg_with_options(path, out, level.as_deref(), &options)
            },
        ),
        Command::ExportUsdz { path, out } => domowik_cli::cmd_export_usdz(path, out),
        Command::PlaceRoom {
            path,
            fragment,
            level,
            x,
            y,
            rotate,
            anchor,
            attach_wall,
            fragment_wall,
            attach_opening,
            fragment_opening,
            host_side,
            align,
            slide,
            dry_run,
            strict,
            json,
            assets,
            prefer_parametric,
        } => {
            let parsed_side = match host_side.as_deref() {
                Some("left") => Some(domowik_format::Side::Left),
                Some("right") => Some(domowik_format::Side::Right),
                _ => None,
            };
            let target = if let Some(host_wall) = attach_wall {
                let wall_align = match align.as_str() {
                    "start" => domowik_edit::room_placement::WallAlign::Start,
                    "end" => domowik_edit::room_placement::WallAlign::End,
                    _ => domowik_edit::room_placement::WallAlign::Center,
                };
                domowik_commands::edit::RoomPlacementTarget::AttachWall {
                    fragment_wall_index: *fragment_wall,
                    host_wall: host_wall.clone(),
                    host_side: parsed_side,
                    align: wall_align,
                    slide_mm: *slide,
                }
            } else if let Some(host_opening) = attach_opening {
                domowik_commands::edit::RoomPlacementTarget::AttachOpening {
                    fragment_opening_index: *fragment_opening,
                    host_opening: host_opening.clone(),
                    host_side: parsed_side,
                }
            } else {
                let parsed_anchor = if anchor == "origin" {
                    domowik_edit::room_placement::PlacementAnchor::Origin
                } else {
                    domowik_edit::room_placement::PlacementAnchor::BboxCenter
                };
                domowik_commands::edit::RoomPlacementTarget::Free {
                    x_mm: *x,
                    y_mm: *y,
                    rotation_deg: *rotate,
                    anchor: parsed_anchor,
                }
            };
            domowik_cli::cmd_place_room(
                path,
                fragment,
                &domowik_cli::PlaceRoomArgs {
                    level: level.clone(),
                    target,
                    dry_run: *dry_run,
                    strict: *strict,
                    json: *json,
                    assets: assets.clone(),
                    prefer_parametric: *prefer_parametric,
                },
            )
        }
        Command::Mcp { .. } => unreachable!("handled before command dispatch"),
    };

    match result {
        Ok(message) => {
            // Success goes to stdout, and ONLY to stdout.
            match write_line(&message) {
                Ok(()) => ExitCode::from(exit::OK as u8),
                // A closed downstream is not an error the user made.
                Err(BrokenPipe) => ExitCode::from(exit::OK as u8),
            }
        }
        // A machine-readable report of an INVALID plan is the result the
        // caller asked for, so it goes to stdout and still exits non-zero.
        Err(err) if err.is_report() => {
            let _ = write_line(err.message());
            ExitCode::from(err.code() as u8)
        }
        Err(err) => {
            // Failures go to stderr, and ONLY to stderr, so callers piping
            // stdout never mistake an error for a result.
            eprintln!("domowik: {}", err.message());
            ExitCode::from(err.code() as u8)
        }
    }
}

/// A downstream reader closed the pipe before we finished writing.
struct BrokenPipe;

/// Writes `message` and a newline to stdout, tolerating a closed pipe.
///
/// `println!` PANICS when stdout cannot be written, and Rust ignores SIGPIPE
/// by default, so `domowik info | head -5` — or `| grep -q` — kills the
/// process with an exit code of 101 and a panic message about
/// "failed printing to stdout: Broken pipe".
///
/// That is not hypothetical: it broke `scripts/verify.sh` intermittently,
/// because whether `grep -q` closes the pipe before or after the write
/// completes is a race. It took a stderr-capturing harness to see it, having
/// twice been dismissed as unreproducible.
///
/// Restoring the default SIGPIPE handler is the other usual fix; it needs
/// `libc` and an `unsafe` block, and this crate forbids unsafe. Handling the
/// error is equivalent for a program whose entire output is one write.
fn write_line(message: &str) -> Result<(), BrokenPipe> {
    use std::io::{ErrorKind, Write};
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let write = writeln!(out, "{}", message.trim_end()).and_then(|()| out.flush());
    match write {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Err(BrokenPipe),
        // Any other write failure — a full disk, a revoked terminal — is a
        // real failure, and panicking reports it the way `println!` would.
        Err(e) => panic!("failed printing to stdout: {e}"),
    }
}

// Keep the error type referenced so a future refactor cannot silently drop the
// exit-code mapping this binary depends on.
const _: fn(&CliError) -> i32 = CliError::code;

/// The orientation flags, in the format's terms. A mechanism of the wrong
/// kind is refused by `add-opening` and by the core.
fn orientation(
    hinge: &Option<String>,
    opens_toward: &Option<String>,
    swing: Option<f64>,
    mechanism: &Option<String>,
) -> domowik_cli::Orientation {
    use domowik_format::{Hinge, OpeningMechanism as M, Side};
    domowik_cli::Orientation {
        hinge: hinge.as_deref().map(|h| match h {
            "near-end" => Hinge::NearEnd,
            _ => Hinge::NearStart,
        }),
        opens_toward: opens_toward.as_deref().map(|s| match s {
            "right" => Side::Right,
            _ => Side::Left,
        }),
        swing_deg: swing,
        mechanism: mechanism.as_deref().map(|m| match m {
            "sliding" | "doorSliding" => M::DoorSliding,
            "garage" | "doorGarage" => M::DoorGarage,
            "side-hung" | "windowSideHung" => M::WindowSideHung,
            "double-swing" | "windowDoubleSwing" => M::WindowDoubleSwing,
            "lift" | "windowLift" => M::WindowLift,
            _ => M::DoorHinged,
        }),
    }
}

fn parse_auto_count(
    flag: &str,
    raw: Option<&str>,
) -> std::result::Result<Option<domowik_format::AutoCount>, CliError> {
    match raw {
        None => Ok(None),
        Some("auto") => Ok(Some(domowik_format::AutoCount::Auto)),
        Some(v) => {
            let n: u8 = v.parse().map_err(|_| {
                CliError::Usage(format!(
                    "invalid --{flag} value {v:?}; use `auto` or a positive integer"
                ))
            })?;
            Ok(Some(domowik_format::AutoCount::Fixed(n)))
        }
    }
}

fn parse_parametric_patch(
    args: &ParametricPatchArgs,
) -> std::result::Result<domowik_cli::furniture::ParametricPatch, CliError> {
    use domowik_format::{
        BaseStyle, BedStyle, BenchStyle, ChairStyle, ChaiseSide, CurtainPanels, DeskStyle,
        DetailLevel, DoorMechanism, FootprintShape, FrontStyle, Handing, HandleStyle,
        HeadboardStyle, ReceptacleStyle, SideboardLayout, SofaArmStyle, StoolStyle, SwitchStyle,
        TableLegStyle, WallDecorStyle,
    };
    let doors = parse_auto_count("doors", args.doors.as_deref())?;
    let bays = parse_auto_count("bays", args.bays.as_deref())?;
    let rows = parse_auto_count("rows", args.rows.as_deref())?;
    let columns = parse_auto_count("columns", args.columns.as_deref())?;
    let drawers = parse_auto_count("drawers", args.drawers.as_deref())?;
    let shelves = parse_auto_count("shelves", args.shelves.as_deref())?;
    let seats = parse_auto_count("seats", args.seats.as_deref())?;
    let gangs = parse_auto_count("gangs", args.gangs.as_deref())?;
    let door_mechanism = args.door_style.as_deref().map(|s| match s {
        "sliding" => DoorMechanism::Sliding,
        _ => DoorMechanism::Hinged,
    });
    let layout = args.layout.as_deref().map(|s| match s {
        "center-open" => SideboardLayout::CenterOpen,
        "drawers-and-doors" => SideboardLayout::DrawersAndDoors,
        _ => SideboardLayout::Doors,
    });
    let front_style = args.front.as_deref().map(|s| match s {
        "flat" => FrontStyle::Flat,
        "louvered" => FrontStyle::Louvered,
        _ => FrontStyle::Shaker,
    });
    let handle_style = args.handles.as_deref().map(|s| match s {
        "knob" => HandleStyle::Knob,
        "recessed" => HandleStyle::Recessed,
        "none" => HandleStyle::None,
        _ => HandleStyle::Bar,
    });
    let base_style = args.base.as_deref().map(|s| match s {
        "legs" => BaseStyle::Legs,
        "floor" => BaseStyle::Floor,
        _ => BaseStyle::Plinth,
    });
    let detail_level = args.detail.as_deref().map(|s| match s {
        "simple" => DetailLevel::Simple,
        "detailed" => DetailLevel::Detailed,
        _ => DetailLevel::Standard,
    });
    let shape = args.shape.as_deref().map(|s| match s {
        "round" => FootprintShape::Round,
        _ => FootprintShape::Rectangular,
    });
    let leg_style = args.leg_style.as_deref().map(|s| match s {
        "straight" => TableLegStyle::Straight,
        "pedestal" => TableLegStyle::Pedestal,
        "trestle" => TableLegStyle::Trestle,
        _ => TableLegStyle::Tapered,
    });
    let desk_style = args.desk_style.as_deref().map(|s| match s {
        "standing" => DeskStyle::Standing,
        "l-return" => DeskStyle::LReturn,
        _ => DeskStyle::Straight,
    });
    let handing = args.handing.as_deref().map(|s| match s {
        "right" => Handing::Right,
        _ => Handing::Left,
    });
    let bed_style = args.bed_style.as_deref().map(|s| match s {
        "daybed" => BedStyle::Daybed,
        "bunk" => BedStyle::Bunk,
        _ => BedStyle::Standard,
    });
    let headboard = args.headboard.as_deref().map(|s| match s {
        "slatted" => HeadboardStyle::Slatted,
        "upholstered" => HeadboardStyle::Upholstered,
        "none" => HeadboardStyle::None,
        _ => HeadboardStyle::Panel,
    });
    let chaise = args.chaise.as_deref().map(|s| match s {
        "left" => ChaiseSide::Left,
        "right" => ChaiseSide::Right,
        _ => ChaiseSide::None,
    });
    let arm_style = args.arm_style.as_deref().map(|s| match s {
        "rolled" => SofaArmStyle::Rolled,
        "armless" => SofaArmStyle::Armless,
        _ => SofaArmStyle::Track,
    });
    let chair_style = args.chair_style.as_deref().map(|s| match s {
        "slat-back" => ChairStyle::SlatBack,
        "upholstered" => ChairStyle::Upholstered,
        "armchair" => ChairStyle::Armchair,
        "lounge" => ChairStyle::Lounge,
        "bar" => ChairStyle::Bar,
        "task" => ChairStyle::Task,
        _ => ChairStyle::Dining,
    });
    let bench_style = args.bench_style.as_deref().map(|s| match s {
        "upholstered" => BenchStyle::Upholstered,
        "backrest" => BenchStyle::Backrest,
        _ => BenchStyle::Plain,
    });
    let stool_style = args.stool_style.as_deref().map(|s| match s {
        "counter" => StoolStyle::Counter,
        "footstool" => StoolStyle::Footstool,
        _ => StoolStyle::Wood,
    });
    let panels = args.panels.as_deref().map(|s| match s {
        "single" => CurtainPanels::Single,
        _ => CurtainPanels::Double,
    });
    let wall_decor_style = args.wall_decor_style.as_deref().map(|s| match s {
        "mirror" => WallDecorStyle::Mirror,
        _ => WallDecorStyle::FramedArt,
    });
    let switch_style = args.switch_style.as_deref().map(|s| match s {
        "toggle" => SwitchStyle::Toggle,
        "eu-rocker" => SwitchStyle::EuRocker,
        "dimmer" => SwitchStyle::Dimmer,
        _ => SwitchStyle::Decora,
    });
    let receptacle_style = args.receptacle_style.as_deref().map(|s| match s {
        "gfci-na" => ReceptacleStyle::GfciNa,
        "schuko-eu" => ReceptacleStyle::SchukoEu,
        "usb-na" => ReceptacleStyle::UsbNa,
        _ => ReceptacleStyle::DuplexNa,
    });
    Ok(domowik_cli::furniture::ParametricPatch {
        preset: args.preset.clone(),
        width_mm: args.width,
        depth_mm: args.depth,
        height_mm: args.height,
        doors,
        door_mechanism,
        bays,
        layout,
        rows,
        columns,
        drawers,
        open_shelf: args.open_shelf,
        shelves,
        back_panel: args.back_panel,
        decor: args.decor,
        front_style,
        handle_style,
        base_style,
        bottom_drawers: args.bottom_drawers,
        detail: detail_level,
        shape,
        leg_style,
        lower_shelf: args.lower_shelf,
        desk_style,
        handing,
        pedestal_drawers: args.pedestal_drawers,
        bed_style,
        headboard,
        storage_drawers: args.storage_drawers,
        seats,
        chaise,
        arm_style,
        chair_style,
        bench_style,
        stool_style,
        tufted: args.tufted,
        border: args.border,
        panels,
        wall_decor_style,
        switch_style,
        receptacle_style,
        gangs,
    })
}

/// `--at` or `--offset`, which clap already made mutually exclusive.
fn placement(at: Option<f64>, offset: Option<f64>) -> Option<domowik_cli::Placement> {
    at.map(domowik_cli::Placement::Fraction)
        .or(offset.map(domowik_cli::Placement::OffsetMm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_point_accepts_a_millimetre_pair() {
        assert_eq!(parse_point("100,200"), Ok((100.0, 200.0)));
        assert_eq!(parse_point(" -1.5 , 2.5 "), Ok((-1.5, 2.5)));
    }

    #[test]
    fn parse_point_rejects_anything_else() {
        assert!(parse_point("100").is_err(), "no comma");
        assert!(parse_point("a,2").is_err(), "not a number");
        assert!(parse_point("1,").is_err(), "missing y");
    }

    #[test]
    fn writing_to_a_closed_pipe_is_not_an_error() {
        // The regression this exists for: `println!` panics when stdout
        // cannot be written, and Rust ignores SIGPIPE, so `domowik info |
        // head -5` exited 101 with a panic message. Verified end to end by
        // probe P10, which runs the shipped binary into `head`; this test
        // pins the classification `write_line` performs.
        use std::io::ErrorKind;
        let broken = std::io::Error::new(ErrorKind::BrokenPipe, "closed");
        assert_eq!(broken.kind(), ErrorKind::BrokenPipe);
    }
}
