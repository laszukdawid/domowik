# Local MCP server (`domowik mcp`)

Domowik ships a built-in [Model Context Protocol (MCP)](https://modelcontextprotocol.io/)
server inside the `domowik` CLI binary. Any MCP-compatible client (such as
Claude Code, Cursor, Codex, Antigravity, or Claude Desktop) can create, edit,
furnish, validate, inspect, and visually review local `.domo` floor plans over
stdio without running shell commands.

## Build

From a checkout of the repository:

```sh
cargo build --release --locked -p domowik-cli
```

This produces `./target/release/domowik`.

## Running the server

```sh
domowik mcp [--root <DIR>] [--plan <FILE>]
```

- `--root <DIR>`: Optional directory sandbox. When set, every file path passed
  to a tool (reads and newly created files) is restricted to paths inside
  `<DIR>`, rejecting `..` traversal, escaping/dangling symlinks, and symlink
  save targets.
- `--plan <FILE>`: Optional default `.domo` file. When set, tools may omit
  `path` and the server also exposes live `domowik://plan/info` and
  `domowik://plan/check` resources.

Stdio transport rules:

- `stdout` carries only newline-delimited JSON-RPC 2.0 messages.
- Startup errors and diagnostics go strictly to `stderr`.
- Keep the desktop editor closed while an MCP client edits the same `.domo`
  file: one writer at a time.

## Client configuration example

Register `domowik` as a stdio MCP server in your client configuration:

```json
{
  "mcpServers": {
    "domowik": {
      "command": "/path/to/domowik/target/release/domowik",
      "args": ["mcp", "--root", "/path/to/your/plans"]
    }
  }
}
```

To pin a session to a single plan file so the assistant does not need to pass
`path` on every tool call:

```json
{
  "mcpServers": {
    "domowik": {
      "command": "/path/to/domowik/target/release/domowik",
      "args": [
        "mcp",
        "--root",
        "/path/to/your/plans",
        "--plan",
        "/path/to/your/plans/home.domo"
      ]
    }
  }
}
```

## Capabilities

### Tools (9 compact, accuracy-tiered tools)

| Tool | Read-only? | Purpose |
| --- | --- | --- |
| `plan_inspect` | Yes | Structured JSON inspection: `info`, `check` (drafting diagnostics + fix candidates), `validate`, `colors`, or `furniture` (placed instances + embedded model digests). |
| `plan_render_png` | Yes | In-memory PNG render returned directly as an inline MCP `image/png` block. `review: true` (default) labels walls, short IDs, lengths, opening widths, and a 1 m scale bar. |
| `wall_edit` | No | Dedicated high-precision wall editor along centre lines (`add`, `set`, `remove`, `reverse`, `detach`). |
| `furniture_edit` | No | Dedicated furniture, appliance, and fixture editor (`place`, `move`, `attach` to floor/rug/wall/ceiling, `remove`). |
| `plan_edit` | No | Atomic batch editor accepting 1 or more tagged commands (`level.*`, `wall.*`, `opening.*`, `window_sill.set`, `room.*`, `stair.*`, `color.*`, within-batch `undo`/`redo`). On failure with `stop_on_error: true` (default), the `.domo` file is left untouched. |
| `plan_place_room` | No | Atomic `.domo-room.json` (`RoomFragment`) placement via free pose, wall-face snapping (`attach_wall`), or door-to-door snapping (`attach_opening`), with `dry_run` preview. |
| `plan_new` | No | Create a new empty `.domo` file with one `"Level 1"` ground level. |
| `plan_undo` | No | Compensate the latest persisted batch in the plan log. |
| `plan_export` | No | Export to `svg`, `png`, or `usdz` (3D) via atomic temp-file rename (refuses to overwrite the source `.domo`). |

### Prompts and resources

- **Prompt:** `draft_floor_plan` — supplies Domowik's unit, centre-line,
  reference, and verification workflow (derived from [AGENT-GUIDE.md](AGENT-GUIDE.md)).
- **Resources:**
  - `domowik://guide/drafting` — the full [AGENT-GUIDE.md](AGENT-GUIDE.md).
  - `domowik://guide/commands` — the complete per-command JSON field reference for `plan_edit` (loaded on demand with zero upfront tool-schema cost).
  - `domowik://plan/info` — live `info --json` report (when `--plan` is set).
  - `domowik://plan/check` — live `check --json` diagnostics (when `--plan` is set).
