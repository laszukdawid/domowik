# Implementation and test-data provenance

This records the external material relied on by the current implementation.
It is not a development diary or a claim of legal clearance. Follow the
[clean-room policy](CLEAN-ROOM-POLICY.md) and
[third-party policy](THIRD-PARTY-POLICY.md) before relying on additional material.
Dependency notices remain in [NOTICE](../NOTICE), the
[Rust dependency inventory](RUST-DEPENDENCIES.md) and [third-party records](third-party/).

## Room fragment import and interactive placement

The portable `RoomFragment` v1 JSON contract, shared Rust placement and
interactive snap-preview engine (`domowik-edit::room_placement`), CLI
`place-room` command, ABI 26 preview/placement transport, and 2D editor
**Room** placement workflow are original Domowik product behavior. Geometry
uses elementary 2D rigid transforms, signed face-offset projection, existing
wall-splitting and contact-resolution primitives, and journaled session commit
validation. All Rust, CLI, C/Dart harness, browser WASM, and Flutter widget
tests use original synthetic room polygons and opening fixtures; no external
source, personal plan, photograph, new dependency, distributed content, or
notice obligation was introduced.

Room item model hydration (`domowik-commands::room_assets`, `place-room
--assets`, ABI 27 `placeRoom` assets and the editor's room-draft model fetch)
is original Domowik product behavior. It reads the glTF 2.0 `asset.copyright`
and `asset.extras` fields the first-party catalog generator already writes.
Tests use original synthetic one-triangle GLBs and invented attribution
strings; no external model, source, dependency, distributed content or notice
obligation was introduced.

## Rigid multi-floor alignment and non-warping loop-closure diagnostics

The rigid 2D multi-floor alignment engine (`domowik-edit::level_align`), CLI
`align-level` command, MCP `level.align` action, ABI 30 preview/edit transport,
editor **Align floor** dialog, and structured non-warping loop-closure
discrepancy detector (`domowik-edit::room_placement`) are original Domowik
product behavior. Alignment solves a strictly rigid 2D Euclidean fit (heading
difference via `atan2` and centroid translation, with zero scaling or shear)
preflight-validated through the existing session commit guard, and loop-closure
diagnostics use elementary 2D segment/aperture projection against existing
walls and openings without modifying room dimensions. All Rust, CLI, MCP,
C/Dart harness, browser WASM, and Flutter widget tests use original synthetic
multi-floor plans, walls, staircases, openings, and room polygons; no external
source, personal plan, photograph, new dependency, distributed content, or
notice obligation was introduced.

## Deterministic 2D focus and occlusion-scored 3D camera framing

The pure-Rust occlusion-scored 3D camera framing solver
(`domowik-scene::pick::frame_entity`), ABI 31 `frame3d` query on
`domowik_plan_assets`, `Camera3D` shortest-arc yaw/pitch/distance framing,
`ThreeDView` reduced-motion/interruptible flight animation with occluded-view
fallback, and `PlanPageState.focusEntityIn2d` are original Domowik product
behavior. Candidate pose selection evaluates elementary spherical viewpoints
against the existing Möller–Trumbore ray picker without external libraries or
persisted format changes. All Rust, benchmark, browser WASM, and Flutter tests
use original synthetic rooms, walls, staircases, closets, and placeholder
assets; no external source, personal plan, new dependency, distributed content,
or notice obligation was introduced.

## Browser graphics safety

Safe 2D admission and its page-only overrides are original owner-approved product
behavior. The policy and regression tests use synthetic browser-identification
strings, URLs and plans. A local isolated-browser diagnostic used an original
WebGPU clear pass and synthetic triangle scene; no external application source,
artwork, test vectors or private plans were consulted or distributed. No new
dependency, distributed content or notice obligation was introduced.

Recoverable WebGPU startup refusals reuse that Safe 2D policy and the existing
presenter error codes. Fallback, retry-suppression and diagnostic tests use
original synthetic failures and plans; no additional external source, dependency,
distributed content or notice obligation was introduced.

Plain-language 3D failure messages and opt-in technical diagnostics are original
owner-requested presentation changes. Tests use synthetic exceptions; no external
source, dependency, content or notice obligation was added.

## Save keyboard shortcuts

Ctrl+S and Command+S invoke the existing explicit-save workflow, using Flutter's
existing shortcut API. Implementation and synthetic keyboard/file regression
tests are original; no external source, new dependency, distributed content or
notice obligation was introduced.

## Optional server sign-in

The native sign-in flow follows OAuth 2.0 for Native Apps (RFC 8252, loopback
redirect) and PKCE (RFC 7636, S256). SHA-256 for the PKCE challenge is an
independent implementation of FIPS 180-4, so the editor keeps no hashing
dependency. Its tests use the published FIPS 180-4 example messages (`""`,
`"abc"`, the 448-bit message, one million `a`) with their published digests,
and the RFC 7636 Appendix B verifier/challenge pair. Server tests use original
synthetic responses. No application source, dependency, distributed content or
notice obligation was added.

## Optional hosted browser plans

The hosted plan library and writer workflow are original product behavior,
implemented from the Domowik service's existing plan, browser-lease, download
revision and conditional-content-save contracts. The browser uses its same-origin
cookie and in-memory CSRF session; it does not persist account tokens. Checkout
acquires a lease before downloading, and editor saves reuse the Rust core's
existing encode/mark-saved boundary. Local recovery downloads use those encoded
bytes without marking the hosted document saved or adopting a local save target.
Transport and lifecycle tests use original synthetic responses and documents;
widget tests use the existing native Rust core with generated default plans.
No external application source, internal schema, test vector or asset was
consulted or adapted. No package, distributed content or notice obligation was
added.

## Solid appearance overrides

Per-material placed-model colors and whole-wall colors are original
owner-requested product behavior. Implementation uses the existing bounded
OBJ/GLB decoders, material identities, wall contours, operations and rendering
paths; no external application code, schema, artwork or test vectors were
consulted or adapted. User-supplied home photographs guide approximate local
color choices only; the photos, personal plan and imported models are not
committed or distributed as test data. Tests use original synthetic model bytes
and plans. No new third-party dependency, distributed content or notice
obligation was introduced; the CLI now also uses the existing first-party
model decoder and its already-reviewed dependencies.

The warm beige default wall finish and linear-light 3D shading are original
owner-requested appearance corrections. They reuse the sRGB transfer functions
already present in the texture renderers; no new external sources, dependencies
or assets were consulted. Regression inputs are synthetic colored surfaces.

Door leaf colors and solid/glass styles are original owner-requested behavior,
implemented with existing optional metadata, edit batches and alpha-blending
paths. No external source, new dependencies or distributed content were used.
Door regression plans and rendering inputs are original synthetic fixtures.

## Architectural primitives and straight stairs

The body/opening/connection distinction and straight-stair assembly are original
Domowik product choices, specified in [Architectural primitives](ARCHITECTURAL-PRIMITIVES.md).
Geometry uses elementary rectangle offsets and linear interpolation, together
with the existing reviewed overlay and scene triangulation implementations. No
new external publication, source artifact, algorithm implementation or asset was
consulted or adapted. Tests and benchmarks use original synthetic geometry;
personal plans are local acceptance inputs only, never committed fixtures.
No dependencies, distributed content or notice obligations were added. Future-
schema rejection fixtures use the still-unsupported `0.3` label now that the
explicit architectural `0.2` schema is supported; their refusal guarantees remain.

The direct descending stairs tool and Floor-panel name/count/elevation controls
are original owner-requested interactions. Nearest-lower-level/default selection,
read-only preview and offset conversion are implemented in the shared Rust edit
layer. Tests use synthetic plans and real bridge-driven UI gestures, not personal
plan fixtures. No additional external sources, dependencies or content were used.
Live stair-field updates, typing coalescing and the compact inspector layout are
original owner-requested interactions. Their regression tests use synthetic data
and existing Flutter/core APIs; no new sources, content or dependencies were added.

Stair selection and translation are original owner-requested interactions.
Hit testing reuses the existing filtered/exact rectangle witnesses and spatial
index; movement reuses atomic entity operations. Tests and benchmarks use
original synthetic plans and coordinates. No external sources, adapted code,
dependencies, distributed content or notice obligations were added.

Ctrl-held 15° stair drawing is original owner-requested input quantization,
using elementary atan2/rounding and vector projection. Regression coordinates
and UI gestures are original synthetic inputs. No external source, dependency,
asset or notice obligation was introduced; Rust remains authoritative for
assembly validation and derivation.

Stair width/run resize handles are original owner-requested interactions.
The Rust implementation uses elementary axis/normal projection and the existing
rectangle, stair derivation and atomic-edit machinery. Dart places affordances
on supplied edge midpoints only. Tests/benchmarks use original synthetic plans,
displacements and raster probes; the user's screenshot is not committed as a
fixture. No external source, adapted code, dependency, asset or notice obligation
was introduced. No persistence schema change is involved.

Free stair end rotation and Ctrl-held angle constraints are original
owner-requested behavior. Rust applies endpoint displacements and elementary
atan2/rounding/vector projection; it reuses the existing cut and atomic-edit
builders. Tests and benchmarks use original synthetic endpoints and gestures.
No external sources, adapted code, assets, dependencies or notices were added.

Keyboard and Selection-panel stair deletion reuse the existing atomic stair
removal command and primary-selection shortcut rules. This is original
owner-requested behavior, tested with synthetic stairs, floor openings and UI
key events; no external sources, assets, dependencies or notices were added.

## Active floor on reopen

Global default workspace modes and opt-in per-layout last-used mode memory are
original owner-requested interactions. They reuse the local config store and
the active-floor document/legacy-file key rules; no plan-format change is
involved. Tests use original synthetic plans, config bytes and UI interactions.
No external publication, application source, test vectors, dependency or
distributed content was consulted or added; no new notice obligations arise.

The first-listed default, per-device last-active-floor memory for legacy files,
and ordered preference writes are original owner-requested product choices in
BEHAVIOR-SPEC section 2.6. Implementation uses the existing local config store;
no plan-format change, new dependency or distributed content is involved.
Tests use original synthetic levels and temporary plans. No external publication,
application source, artwork or test vectors were consulted or adapted; no new
notice obligations arise.

## Bulk wall measurements

Bulk height/thickness editing is an original product choice from the owner's
request, specified in BEHAVIOR-SPEC R7.1.7. Implementation uses Domowik's existing
field operations and atomic admission. Tests use original synthetic walls and
openings, not personal plans. No external publication, application source,
artwork or test data was consulted or adapted; no dependencies or notices added.

## Direct 2D object rotation

The rotation handle, Shift-held 15° snapping, R shortcut and click-away acceptance
are original owner-requested interactions, specified in BEHAVIOR-SPEC's direct
2D rotation rule. Pointer headings use elementary atan2 angle differences;
footprint projection and edits reuse the existing Rust core.
Tests use original synthetic coordinates and the existing original model
fixture. No external publication, source, artwork or test data was consulted or
adapted. No dependencies, distributed content or notice obligations were added.

## Robust predicates

- **Publication:** Jonathan Richard Shewchuk, *Adaptive Precision Floating-Point
  Arithmetic and Fast Robust Geometric Predicates*, Discrete & Computational
  Geometry 18:305–363 (1997), also CMU-CS-96-140(R).
- **Consulted artifact:** https://people.eecs.berkeley.edu/~jrs/papers/robustr.pdf,
  consulted 2026-08-23. The front matter permits duplication and distribution
  for noncommercial/educational purposes with its notice preserved. The paper
  itself is not bundled here.
- **Use:** the orientation filter's mathematical error bound
  `(3+16ε)·ε·(|detleft|+|detright|)` and the filter/exact-fallback architecture,
  from §3 and §§1–2, 5. This is an independent implementation; no source,
  pseudocode transcription, expansion implementation or test vectors were taken.
- **Reference hub:** https://www.cs.cmu.edu/~quake/robust.html was consulted
  only to locate the paper and its implementation's public-domain statement.
  The `predicates.c` implementation was deliberately not studied or adapted.

The exact determinant path is original dyadic-integer arithmetic derived from
the IEEE 754-2019 binary64 representation `±m · 2^e`, not Shewchuk's expansion
arithmetic. Its implementation and numerical guarantees are documented in
`crates/domowik-geometry/src/exact_det.rs` and `dyadic.rs`.

## Attributed published test inputs

Tinko Bartels, Vissarion Fisikopoulos and Martin Weiser, *Fast floating-point
filters for robust predicates*, BIT Numerical Mathematics 63(2), article 31
(2023), DOI [10.1007/s10543-023-00975-x](https://doi.org/10.1007/s10543-023-00975-x).
The version of record is CC BY 4.0; the authors' preprint is
[arXiv:2208.00497v1](https://arxiv.org/abs/2208.00497v1). Both were consulted
2026-08-24; §2 supplies exactly these two transcribed coordinate triples:

1. `(-0.01,-0.59), (0.01,0.57), (0,-0.01)`.
2. `(2^-801,2^-801), (2^-800,2^-800), (2^-801,2^-800)`.

No code, algorithm, figure or prose was adapted. Expected signs are independently
derived over the stored binary64 values, rather than copied from the paper's
real-arithmetic interpretation. Attribution and the transcription are also
recorded beside the test in `crates/domowik-geometry/src/lib.rs`. All other
geometry fixtures are original synthetic inputs or derive from Domowik's own
specification. Classification of these numeric inputs for release inventory
purposes remains subject to release-policy review; this record does not claim
that a test-data classification settles distribution obligations.

## Geometry algorithms

| Algorithm | Reference and use |
| --- | --- |
| Monotone-chain convex hull | A. M. Andrew, *Another efficient algorithm for convex hulls in two dimensions* (1979); independently implemented with exact turn decisions and reduced degenerate output. |
| Snap rounding | J. D. Hobby, *Practical segment intersection with finite precision output*, Computational Geometry 13 (1999), 199–214, §§2–4; independently implemented with binary-grid, half-open cells and exact segment/cell incidence. |
| Point-in-ring and face tracing | Standard crossing-number and planar-subdivision rules; original implementation with exact boundary predicates, half-open ray crossings and winding propagation. |

These describe mathematical references, not copied implementations or code
licences. Domowik's original implementations are Apache-2.0. Their numerical
contract is in [Numerical model](NUMERICAL-MODEL.md).

## Public model formats

OBJ/MTL parsing was independently implemented from Paul Bourke's public format
documentation, https://paulbourke.net/dataformats/obj/ (consulted 2026-10-03).
No example geometry or reference code was copied. GLB, accessors and static
transforms use Khronos glTF 2.0.1 (2021-10-11),
https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html. The specification's
terms govern that document; no specification text or code is bundled.
Texture-specific provenance is in [Model textures](third-party/model-textures.md).
OpenUSD model reading and `.usdz` export provenance is in
[OpenUSD](third-party/openusd.md).
Library thumbnails reuse the independent decoder and rasterizer with an original
fixed orthographic camera projection. List/grid presentation and its tests use
original synthetic models and pixels, not external catalogs or artwork.

The [hosted furniture catalog](../catalog/README.md) contains 136 original
Apache-2.0 generic models (including appliances, office workstation electronics,
televisions, and residential HVAC/utility fixtures) and their Rust-derived PNG
thumbnails. Dimensions, designs and recipes are invented in `catalog/generate.py`;
its GLB writer reuses the first-party Welcome Home box builder. No external
furniture data, geometry, textures, photographs, brand designs or catalog were
consulted or adapted.
The already reviewed Khronos glTF publication above governs encoding references,
not the original geometry. No new package or external artwork is introduced.
Generation creates an asset-by-asset index of dimensions, sizes, SHA-256 hashes
and licenses alongside LICENSE/NOTICE, separately hosted rather than bundled.

The decoder dependency `draco-core` 2.2.1 is Apache-2.0, checked against
https://github.com/Filyus/draco-rust at
`c6244f35ec1a3c22a69948b04907244e9b215981`. Its normal dependency is `bytemuck`,
with `bytemuck_derive` 1.12.1 taken under Apache-2.0. No decoder source or C++
library was copied into Domowik. The package omits its licence text; the pinned
upstream licence and the repository's Apache-2.0 licence record the provenance,
and NOTICE explicitly records the missing packaged text.

Original mock models and documentation images are described by the
[Welcome Home example](../examples/welcome-home/README.md). User-imported
content is not bundled and is not relicensed by the application.

The [Four-level house example](../examples/four-level-house/README.md) is an
original synthetic layout with invented dimensions, authored through Domowik's
CLI and native C ABI. Its generators, editable plan, eight new box-built models
and per-level PNG/SVG exports are Apache-2.0 project content. It reuses the nine
original Welcome Home models and its box builder, not external catalog data.
The new objects are rugs, desks, low cabinets and illustrative stairs, hatch
covers, ladder and stairwell marker; they do not define native slab openings.
No external plan, model, image or test vector was consulted or adapted. It adds
no dependencies or third-party assets. Its two documentation screenshots show
the actual Linux editor; export/editor fonts and platform scaffolding retain
the project's existing notices. Capture details are in [Documentation images](images/README.md).

## HomeHero property and inventory integration

The browser property manager, room inventory controls, and post-save cross-room
move confirmation bar implement the owner-approved HomeHero/Planner HTTP
contract (including the editor-facing read-only pending-move discovery and
explicitly confirmed idempotent move-reconciliation endpoints) using the
editor's existing same-origin account session. Property, location, item and
move-reconciliation IDs in focused tests are synthetic; no personal plan, live
account, external application source, artwork or test vector was used. No
third-party dependency, distributed asset or notice obligation was added.
External inventory is fetched from the hosted service at request time and is
not included in a Domowik plan package.
