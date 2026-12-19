//! Local Model Context Protocol (MCP) server over newline-delimited JSON-RPC 2.0
//! stdio (`domowik mcp`).
//!
//! - Stdout carries ONLY single-line JSON-RPC 2.0 frames.
//! - Diagnostics and startup errors go strictly to stderr.
//! - Optional `--root <DIR>` restricts every file read/write to paths inside that
//!   directory (rejecting `..` traversal and symlink escapes).
//! - Optional `--plan <FILE>` supplies a default `.domo` path when a tool call
//!   omits `path`, and exposes live plan summary/check resources.

pub mod tools;

use crate::{CliError, Result};
use domowik_commands::mcp::{
    command_reference_markdown, draft_floor_plan_prompt, drafting_instructions,
    negotiate_protocol_version, EmptyCapability, InitializeResult, JsonRpcRequest, JsonRpcResponse,
    Prompt, PromptArgument, Resource, ResourceContents, ServerCapabilities, ServerInfo,
    INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, JSONRPC_VERSION, METHOD_NOT_FOUND,
    PARSE_ERROR,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

/// Hard cap on a single JSON-RPC line read from stdin (8 MiB) to bound memory
/// against malformed or hostile streams.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

const AGENT_GUIDE_MARKDOWN: &str = include_str!("../../../../docs/AGENT-GUIDE.md");
const RESOURCE_GUIDE_URI: &str = "domowik://guide/drafting";
const RESOURCE_COMMANDS_URI: &str = "domowik://guide/commands";
const RESOURCE_PLAN_INFO_URI: &str = "domowik://plan/info";
const RESOURCE_PLAN_CHECK_URI: &str = "domowik://plan/check";

/// Configuration for the local stdio MCP server.
#[derive(Debug, Clone, Default)]
pub struct McpConfig {
    /// Optional canonicalized sandbox directory. When set, every path passed
    /// to tools (existing or newly created) must reside inside `root`.
    pub root: Option<PathBuf>,
    /// Optional default `.domo` plan path used when a tool omits `path`.
    pub default_plan: Option<PathBuf>,
}

impl McpConfig {
    /// Validates and normalizes `root` and `default_plan`.
    pub fn new(root: Option<PathBuf>, default_plan: Option<PathBuf>) -> Result<Self> {
        let canonical_root = match root {
            Some(dir) => {
                let canon = std::fs::canonicalize(&dir).map_err(|e| {
                    CliError::Usage(format!("invalid --root directory {}: {e}", dir.display()))
                })?;
                if !canon.is_dir() {
                    return Err(CliError::Usage(format!(
                        "--root {} is not a directory",
                        canon.display()
                    )));
                }
                Some(canon)
            }
            None => None,
        };

        let mut cfg = Self {
            root: canonical_root,
            default_plan: None,
        };

        if let Some(plan) = default_plan {
            let plan_str = plan
                .to_str()
                .ok_or_else(|| CliError::Usage("--plan path must be valid UTF-8".to_owned()))?;
            let resolved = cfg.resolve_path(Some(plan_str), false)?;
            cfg.default_plan = Some(resolved);
        }

        Ok(cfg)
    }

    /// Resolves a user-supplied path against `root` (or current working
    /// directory) and enforces the `--root` sandbox when configured.
    /// Re-validates `--plan` against `--root` on every access so symlink
    /// replacements after startup cannot escape the sandbox.
    ///
    /// An explicitly supplied empty or whitespace-only path is refused rather
    /// than silently falling back to `--plan`.
    pub fn resolve_path(&self, raw: Option<&str>, allow_default_plan: bool) -> Result<PathBuf> {
        let text = match raw {
            None => {
                if allow_default_plan {
                    return self.resolve_default_plan();
                }
                return Err(CliError::Usage(
                    "missing required `path` argument (or launch `domowik mcp --plan <FILE>`)"
                        .to_owned(),
                ));
            }
            Some(s) => {
                if s.trim().is_empty() {
                    return Err(CliError::Usage("`path` must not be empty".to_owned()));
                }
                s
            }
        };

        if text.contains('\0') {
            return Err(CliError::Usage(
                "path must not contain NUL bytes".to_owned(),
            ));
        }

        let input = Path::new(text);
        match &self.root {
            Some(root) => {
                let candidate = if input.is_absolute() {
                    input.to_path_buf()
                } else {
                    root.join(input)
                };
                enforce_within_root(root, &candidate)
            }
            None => Ok(input.to_path_buf()),
        }
    }

    /// Re-validates the configured `--plan` path against `--root` (if set) at
    /// access time.
    pub fn resolve_default_plan(&self) -> Result<PathBuf> {
        let Some(plan) = &self.default_plan else {
            return Err(CliError::Usage(
                "missing required `path` argument (or launch `domowik mcp --plan <FILE>`)"
                    .to_owned(),
            ));
        };
        match &self.root {
            Some(root) => enforce_within_root(root, plan),
            None => Ok(plan.clone()),
        }
    }
}

/// Ensures `candidate` resolves inside `canonical_root`, for both existing
/// files and not-yet-created output targets, defending against `..` traversal,
/// live symlinks, and dangling symlinks pointing outside `canonical_root`.
fn enforce_within_root(canonical_root: &Path, candidate: &Path) -> Result<PathBuf> {
    // Reject dangling symlinks directly at `candidate` before falling into the
    // missing-path branch, because `Path::exists()` follows symlinks and
    // returns `false` for broken links. When the final component itself is an
    // in-root symlink, preserve that final component so regular-file-only save
    // guards (FORMAT-SPEC S0) still reject symlink save targets rather than
    // silently overwriting the linked plan.
    match std::fs::symlink_metadata(candidate) {
        Ok(meta) => {
            let canon = std::fs::canonicalize(candidate).map_err(|e| {
                if meta.file_type().is_symlink() {
                    CliError::Usage(format!(
                        "refusing dangling or unresolvable symlink {} under --root",
                        candidate.display()
                    ))
                } else {
                    CliError::Failure(format!("cannot resolve path {}: {e}", candidate.display()))
                }
            })?;
            if !canon.starts_with(canonical_root) {
                return Err(CliError::Usage(format!(
                    "path {} escapes configured --root {}",
                    candidate.display(),
                    canonical_root.display()
                )));
            }
            if meta.file_type().is_symlink() {
                let (Some(parent), Some(name)) = (candidate.parent(), candidate.file_name()) else {
                    return Err(CliError::Usage(format!(
                        "refusing symlink path {} under --root",
                        candidate.display()
                    )));
                };
                let canon_parent = std::fs::canonicalize(parent).map_err(|e| {
                    CliError::Failure(format!(
                        "cannot resolve parent of {}: {e}",
                        candidate.display()
                    ))
                })?;
                if !canon_parent.starts_with(canonical_root) {
                    return Err(CliError::Usage(format!(
                        "path {} escapes configured --root {}",
                        candidate.display(),
                        canonical_root.display()
                    )));
                }
                return Ok(canon_parent.join(name));
            }
            return Ok(canon);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            return Err(CliError::Failure(format!(
                "cannot inspect path {}: {e}",
                candidate.display()
            )));
        }
    }

    // Reject any `..` component in a non-existent path rather than guessing
    // how missing directories would resolve.
    for comp in candidate.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(CliError::Usage(format!(
                "non-existent path {} must not contain `..` under --root",
                candidate.display()
            )));
        }
    }

    // Walk up using `symlink_metadata` (never `exists()`) so a dangling
    // intermediate symlink is caught and refused rather than treated as missing.
    let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = candidate;
    let existing_ancestor = loop {
        match std::fs::symlink_metadata(cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() && std::fs::canonicalize(cursor).is_err() {
                    return Err(CliError::Usage(format!(
                        "refusing dangling symlink ancestor {} under --root",
                        cursor.display()
                    )));
                }
                break cursor;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                return Err(CliError::Failure(format!(
                    "cannot inspect ancestor {}: {e}",
                    cursor.display()
                )));
            }
        }
        let Some(file_name) = cursor.file_name() else {
            return Err(CliError::Usage(format!(
                "path {} has no existing ancestor inside --root {}",
                candidate.display(),
                canonical_root.display()
            )));
        };
        missing_tail.push(file_name.to_os_string());
        match cursor.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cursor = parent,
            _ => {
                return Err(CliError::Usage(format!(
                    "path {} has no existing ancestor inside --root {}",
                    candidate.display(),
                    canonical_root.display()
                )));
            }
        }
    };

    let canon_ancestor = std::fs::canonicalize(existing_ancestor).map_err(|e| {
        CliError::Failure(format!(
            "cannot resolve ancestor {}: {e}",
            existing_ancestor.display()
        ))
    })?;
    if !canon_ancestor.starts_with(canonical_root) {
        return Err(CliError::Usage(format!(
            "path {} escapes configured --root {}",
            candidate.display(),
            canonical_root.display()
        )));
    }

    let mut resolved = canon_ancestor;
    for part in missing_tail.into_iter().rev() {
        resolved.push(part);
    }
    if !resolved.starts_with(canonical_root) {
        return Err(CliError::Usage(format!(
            "path {} escapes configured --root {}",
            candidate.display(),
            canonical_root.display()
        )));
    }
    Ok(resolved)
}

/// Reads a single newline-delimited line up to `MAX_LINE_BYTES` without
/// allowing unbounded memory allocation on lines missing `\n`.
enum ReadLineOutcome {
    Eof,
    Line(String),
    TooLarge,
}

fn read_bounded_line<R: BufRead>(reader: &mut R) -> std::io::Result<ReadLineOutcome> {
    let mut buf: Vec<u8> = Vec::new();
    let mut too_large = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() && !too_large {
                return Ok(ReadLineOutcome::Eof);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if !too_large {
                if buf.len() + pos > MAX_LINE_BYTES {
                    too_large = true;
                } else {
                    buf.extend_from_slice(&available[..pos]);
                }
            }
            reader.consume(pos + 1);
            break;
        } else {
            if !too_large {
                if buf.len() + available.len() > MAX_LINE_BYTES {
                    too_large = true;
                    buf.clear();
                } else {
                    buf.extend_from_slice(available);
                }
            }
            let len = available.len();
            reader.consume(len);
        }
    }

    if too_large {
        return Ok(ReadLineOutcome::TooLarge);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    let text = String::from_utf8(buf)
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, format!("invalid UTF-8: {e}")))?;
    Ok(ReadLineOutcome::Line(text))
}

/// Maximum number of JSON-RPC items accepted in a single batch array
/// (for MCP protocol versions that allow JSON-RPC batching).
pub const MAX_BATCH_ITEMS: usize = 64;

/// Maximum serialized byte size accumulated across responses in a single
/// JSON-RPC batch array (32 MiB) to bound memory on batch calls.
pub const MAX_BATCH_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// Per-connection session state tracked across a stdio MCP session.
#[derive(Debug, Clone, Default)]
struct SessionState {
    protocol_version: Option<&'static str>,
}

impl SessionState {
    fn allows_jsonrpc_batch(&self) -> bool {
        matches!(self.protocol_version, Some("2025-03-26" | "2024-11-05"))
    }
}

/// Runs the MCP JSON-RPC 2.0 loop over `reader` and `writer` until EOF or
/// broken pipe.
pub fn run_stdio<R: BufRead, W: Write>(
    config: &McpConfig,
    mut reader: R,
    mut writer: W,
) -> std::io::Result<()> {
    let mut session = SessionState::default();
    loop {
        let line = match read_bounded_line(&mut reader)? {
            ReadLineOutcome::Eof => return Ok(()),
            ReadLineOutcome::TooLarge => {
                let resp = JsonRpcResponse::err(
                    Value::Null,
                    INVALID_REQUEST,
                    format!("message exceeds maximum length of {MAX_LINE_BYTES} bytes"),
                    None,
                );
                if !write_response(&mut writer, &resp)? {
                    return Ok(());
                }
                continue;
            }
            ReadLineOutcome::Line(line) => line,
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = handle_line_with_session(config, &mut session, trimmed);
        if let Some(resp) = response {
            if !write_json_line(&mut writer, &resp)? {
                return Ok(());
            }
        }
    }
}

/// Writes one JSON-RPC response line; returns `Ok(false)` on broken pipe.
fn write_response<W: Write>(writer: &mut W, resp: &JsonRpcResponse) -> std::io::Result<bool> {
    let value = serde_json::to_value(resp)
        .map_err(|e| std::io::Error::other(format!("JSON-RPC serialization failed: {e}")))?;
    write_json_line(writer, &value)
}

fn write_json_line<W: Write>(writer: &mut W, value: &Value) -> std::io::Result<bool> {
    let encoded = serde_json::to_string(value)
        .map_err(|e| std::io::Error::other(format!("JSON-RPC serialization failed: {e}")))?;
    match writeln!(writer, "{encoded}").and_then(|()| writer.flush()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}

/// Dispatches a single JSON-RPC 2.0 value (single request object).
fn handle_single_value(
    config: &McpConfig,
    session: &mut SessionState,
    raw: Value,
) -> Option<JsonRpcResponse> {
    let Some(obj) = raw.as_object() else {
        return Some(JsonRpcResponse::err(
            Value::Null,
            INVALID_REQUEST,
            "JSON-RPC message must be a JSON object",
            None,
        ));
    };

    // MCP forbids `null` request IDs (`RequestId = string | number`); an absent
    // `id` key is a notification, whereas explicit `null` or any other type is
    // an Invalid Request (-32600).
    let response_id = match obj.get("id") {
        Some(v @ (Value::String(_) | Value::Number(_))) => v.clone(),
        Some(_) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                INVALID_REQUEST,
                "JSON-RPC `id` must be a string or number (not null)",
                None,
            ));
        }
        None => Value::Null,
    };

    let req: JsonRpcRequest = match serde_json::from_value(raw) {
        Ok(r) => r,
        Err(e) => {
            return Some(JsonRpcResponse::err(
                response_id,
                INVALID_REQUEST,
                format!("invalid JSON-RPC request: {e}"),
                None,
            ));
        }
    };
    let resp = handle_request(config, req);
    if let Some(ref r) = resp {
        if let Some(ver) = r
            .result
            .as_ref()
            .and_then(|res| res.get("protocolVersion"))
            .and_then(Value::as_str)
        {
            session.protocol_version = domowik_commands::mcp::SUPPORTED_PROTOCOL_VERSIONS
                .iter()
                .copied()
                .find(|&supported| supported == ver);
        }
    }
    resp
}

fn handle_line_with_session(
    config: &McpConfig,
    session: &mut SessionState,
    line: &str,
) -> Option<Value> {
    let raw: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                serde_json::to_value(JsonRpcResponse::err(
                    Value::Null,
                    PARSE_ERROR,
                    format!("invalid JSON: {e}"),
                    None,
                ))
                .expect("serialize error response"),
            );
        }
    };

    match raw {
        Value::Array(items) => {
            if !session.allows_jsonrpc_batch() {
                return Some(
                    serde_json::to_value(JsonRpcResponse::err(
                        Value::Null,
                        INVALID_REQUEST,
                        "JSON-RPC batching is not supported for the negotiated MCP protocol version",
                        None,
                    ))
                    .expect("serialize error response"),
                );
            }
            if items.is_empty() {
                return Some(
                    serde_json::to_value(JsonRpcResponse::err(
                        Value::Null,
                        INVALID_REQUEST,
                        "JSON-RPC batch must not be empty",
                        None,
                    ))
                    .expect("serialize error response"),
                );
            }
            if items.len() > MAX_BATCH_ITEMS {
                return Some(
                    serde_json::to_value(JsonRpcResponse::err(
                        Value::Null,
                        INVALID_REQUEST,
                        format!(
                            "JSON-RPC batch contains {} items; maximum is {MAX_BATCH_ITEMS}",
                            items.len()
                        ),
                        None,
                    ))
                    .expect("serialize error response"),
                );
            }
            let mut responses: Vec<JsonRpcResponse> = Vec::with_capacity(items.len());
            let mut total_bytes: usize = 2; // "[]"
            let mut limit_exceeded = false;
            for item in items {
                if limit_exceeded {
                    if let Some(id) = item
                        .as_object()
                        .and_then(|o| o.get("id"))
                        .filter(|v| matches!(v, Value::String(_) | Value::Number(_)))
                        .cloned()
                    {
                        responses.push(JsonRpcResponse::err(
                            id,
                            INTERNAL_ERROR,
                            format!(
                                "skipped because JSON-RPC batch response exceeded {MAX_BATCH_RESPONSE_BYTES} bytes"
                            ),
                            None,
                        ));
                    }
                    continue;
                }
                if let Some(resp) = handle_single_value(config, session, item) {
                    let encoded_len = serde_json::to_string(&resp).map(|s| s.len()).unwrap_or(0);
                    total_bytes = total_bytes.saturating_add(encoded_len + 1);
                    // Preserve this already-executed item's response so a
                    // committed mutation is never dropped; if the budget is now
                    // reached, skip remaining items BEFORE executing them.
                    responses.push(resp);
                    if total_bytes >= MAX_BATCH_RESPONSE_BYTES {
                        limit_exceeded = true;
                    }
                }
            }
            if responses.is_empty() {
                None
            } else {
                Some(serde_json::to_value(responses).expect("serialize batch responses"))
            }
        }
        other => handle_single_value(config, session, other)
            .map(|r| serde_json::to_value(r).expect("serialize response")),
    }
}

/// Parses and dispatches one single-request JSON-RPC 2.0 line. Returns `None`
/// for valid notifications (which must not receive a response).
///
/// Distinguishes malformed JSON (`-32700` Parse Error) from valid JSON that
/// does not conform to a JSON-RPC 2.0 request object (`-32600` Invalid Request).
pub fn handle_line(config: &McpConfig, line: &str) -> Option<JsonRpcResponse> {
    let raw: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                PARSE_ERROR,
                format!("invalid JSON: {e}"),
                None,
            ));
        }
    };
    let mut session = SessionState::default();
    handle_single_value(config, &mut session, raw)
}

/// Dispatches a parsed JSON-RPC 2.0 request or notification.
pub fn handle_request(config: &McpConfig, req: JsonRpcRequest) -> Option<JsonRpcResponse> {
    let is_notification = req.id.is_none();
    let id = req.id.clone().unwrap_or(Value::Null);

    if req.jsonrpc != JSONRPC_VERSION {
        return (!is_notification).then(|| {
            JsonRpcResponse::err(
                id,
                INVALID_REQUEST,
                format!("unsupported jsonrpc version {:?}", req.jsonrpc),
                None,
            )
        });
    }

    // Notifications produce no response.
    if is_notification {
        return None;
    }

    let response = match req.method.as_str() {
        "initialize" => handle_initialize(id, req.params),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => {
            let tools = tools::list_tools(config.default_plan.is_some());
            JsonRpcResponse::ok(id, json!({ "tools": tools }))
        }
        "tools/call" => handle_tools_call(config, id, req.params),
        "prompts/list" => handle_prompts_list(id),
        "prompts/get" => handle_prompts_get(config, id, req.params),
        "resources/list" => handle_resources_list(config, id),
        "resources/read" => handle_resources_read(config, id, req.params),
        other => JsonRpcResponse::err(
            id,
            METHOD_NOT_FOUND,
            format!("method not found: {other}"),
            None,
        ),
    };
    Some(response)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeParams {
    protocol_version: Option<String>,
}

fn handle_initialize(id: Value, params: Option<Value>) -> JsonRpcResponse {
    let parsed: InitializeParams = match params {
        Some(v) => match serde_json::from_value(v) {
            Ok(p) => p,
            Err(e) => {
                return JsonRpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    format!("invalid initialize params: {e}"),
                    None,
                );
            }
        },
        None => InitializeParams::default(),
    };

    let result = InitializeResult {
        protocol_version: negotiate_protocol_version(parsed.protocol_version.as_deref()),
        capabilities: ServerCapabilities {
            tools: Some(EmptyCapability {}),
            prompts: Some(EmptyCapability {}),
            resources: Some(EmptyCapability {}),
        },
        server_info: ServerInfo {
            name: "domowik".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        instructions: Some(drafting_instructions().to_owned()),
    };

    match serde_json::to_value(result) {
        Ok(v) => JsonRpcResponse::ok(id, v),
        Err(e) => JsonRpcResponse::err(id, INTERNAL_ERROR, e.to_string(), None),
    }
}

#[derive(Debug, Deserialize)]
struct CallToolParams {
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

fn handle_tools_call(config: &McpConfig, id: Value, params: Option<Value>) -> JsonRpcResponse {
    let Some(raw) = params else {
        return JsonRpcResponse::err(id, INVALID_PARAMS, "missing params for tools/call", None);
    };
    if let Some(Value::Null) = raw.get("arguments") {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "tools/call `arguments` must be a JSON object, not null",
            None,
        );
    }
    let parsed: CallToolParams = match serde_json::from_value(raw) {
        Ok(p) => p,
        Err(e) => {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                format!("invalid tools/call params: {e}"),
                None,
            );
        }
    };

    let args = parsed.arguments.unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "tools/call `arguments` must be a JSON object",
            None,
        );
    }

    match tools::dispatch(config, &parsed.name, args) {
        Ok(result) => match serde_json::to_value(result) {
            Ok(v) => JsonRpcResponse::ok(id, v),
            Err(e) => JsonRpcResponse::err(id, INTERNAL_ERROR, e.to_string(), None),
        },
        Err(tools::DispatchError::UnknownTool(name)) => {
            JsonRpcResponse::err(id, INVALID_PARAMS, format!("unknown tool: {name}"), None)
        }
        Err(tools::DispatchError::InvalidArguments(msg)) => {
            JsonRpcResponse::err(id, INVALID_PARAMS, msg, None)
        }
    }
}

fn handle_prompts_list(id: Value) -> JsonRpcResponse {
    let prompts = vec![Prompt {
        name: "draft_floor_plan".to_owned(),
        description:
            "Domowik floor-plan drafting conventions, unit conversions, and verification workflow"
                .to_owned(),
        arguments: vec![PromptArgument {
            name: "plan_path".to_owned(),
            description: "Optional .domo file path to include in the prompt".to_owned(),
            required: false,
        }],
    }];
    JsonRpcResponse::ok(id, json!({ "prompts": prompts }))
}

#[derive(Debug, Deserialize)]
struct GetPromptParams {
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

fn handle_prompts_get(config: &McpConfig, id: Value, params: Option<Value>) -> JsonRpcResponse {
    let Some(raw) = params else {
        return JsonRpcResponse::err(id, INVALID_PARAMS, "missing params for prompts/get", None);
    };
    if let Some(Value::Null) = raw.get("arguments") {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "prompts/get `arguments` must be a JSON object, not null",
            None,
        );
    }
    let parsed: GetPromptParams = match serde_json::from_value(raw) {
        Ok(p) => p,
        Err(e) => {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                format!("invalid prompts/get params: {e}"),
                None,
            );
        }
    };

    if parsed.name != "draft_floor_plan" {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!("unknown prompt: {}", parsed.name),
            None,
        );
    }

    let arg_plan = parsed
        .arguments
        .as_ref()
        .and_then(|a| a.get("plan_path"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            config
                .default_plan
                .as_ref()
                .map(|p| p.display().to_string())
        });

    let result = draft_floor_plan_prompt(arg_plan.as_deref());
    match serde_json::to_value(result) {
        Ok(v) => JsonRpcResponse::ok(id, v),
        Err(e) => JsonRpcResponse::err(id, INTERNAL_ERROR, e.to_string(), None),
    }
}

fn handle_resources_list(config: &McpConfig, id: Value) -> JsonRpcResponse {
    let mut resources = vec![
        Resource {
            uri: RESOURCE_GUIDE_URI.to_owned(),
            name: "Domowik Drafting Guide".to_owned(),
            description:
                "Complete agent drafting guide: coordinate conventions, opening placement, checks, and worked examples"
                    .to_owned(),
            mime_type: "text/markdown".to_owned(),
        },
        Resource {
            uri: RESOURCE_COMMANDS_URI.to_owned(),
            name: "plan_edit Command Reference".to_owned(),
            description:
                "Exact JSON field schemas for every `plan_edit` command type (levels, walls, openings, sills, rooms, stairs, colors)"
                    .to_owned(),
            mime_type: "text/markdown".to_owned(),
        },
    ];

    if config.default_plan.is_some() {
        resources.push(Resource {
            uri: RESOURCE_PLAN_INFO_URI.to_owned(),
            name: "Default Plan Report".to_owned(),
            description: "Live JSON summary (`info --json`) of the configured --plan file"
                .to_owned(),
            mime_type: "application/json".to_owned(),
        });
        resources.push(Resource {
            uri: RESOURCE_PLAN_CHECK_URI.to_owned(),
            name: "Default Plan Check".to_owned(),
            description: "Live drafting diagnostics (`check --json`) of the configured --plan file"
                .to_owned(),
            mime_type: "application/json".to_owned(),
        });
    }

    JsonRpcResponse::ok(id, json!({ "resources": resources }))
}

#[derive(Debug, Deserialize)]
struct ReadResourceParams {
    uri: String,
}

fn handle_resources_read(config: &McpConfig, id: Value, params: Option<Value>) -> JsonRpcResponse {
    let Some(raw) = params else {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "missing params for resources/read",
            None,
        );
    };
    let parsed: ReadResourceParams = match serde_json::from_value(raw) {
        Ok(p) => p,
        Err(e) => {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                format!("invalid resources/read params: {e}"),
                None,
            );
        }
    };

    let contents = match parsed.uri.as_str() {
        RESOURCE_GUIDE_URI => ResourceContents {
            uri: RESOURCE_GUIDE_URI.to_owned(),
            mime_type: "text/markdown".to_owned(),
            text: AGENT_GUIDE_MARKDOWN.to_owned(),
        },
        RESOURCE_COMMANDS_URI => ResourceContents {
            uri: RESOURCE_COMMANDS_URI.to_owned(),
            mime_type: "text/markdown".to_owned(),
            text: command_reference_markdown().to_owned(),
        },
        RESOURCE_PLAN_INFO_URI => {
            if config.default_plan.is_none() {
                return JsonRpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    "domowik://plan/info requires launching `domowik mcp --plan <FILE>`",
                    None,
                );
            }
            let plan = match config.resolve_default_plan() {
                Ok(p) => p,
                Err(e) => return JsonRpcResponse::err(id, INVALID_PARAMS, e.message(), None),
            };
            match crate::cmd_info_json(&plan) {
                Ok(text) => ResourceContents {
                    uri: RESOURCE_PLAN_INFO_URI.to_owned(),
                    mime_type: "application/json".to_owned(),
                    text,
                },
                Err(e) => return JsonRpcResponse::err(id, INTERNAL_ERROR, e.message(), None),
            }
        }
        RESOURCE_PLAN_CHECK_URI => {
            if config.default_plan.is_none() {
                return JsonRpcResponse::err(
                    id,
                    INVALID_PARAMS,
                    "domowik://plan/check requires launching `domowik mcp --plan <FILE>`",
                    None,
                );
            }
            let plan = match config.resolve_default_plan() {
                Ok(p) => p,
                Err(e) => return JsonRpcResponse::err(id, INVALID_PARAMS, e.message(), None),
            };
            match crate::check::cmd_check(&plan, None, true, false) {
                Ok(text) => ResourceContents {
                    uri: RESOURCE_PLAN_CHECK_URI.to_owned(),
                    mime_type: "application/json".to_owned(),
                    text,
                },
                Err(e) => return JsonRpcResponse::err(id, INTERNAL_ERROR, e.message(), None),
            }
        }
        other => {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                format!("unknown resource URI: {other}"),
                None,
            );
        }
    };

    JsonRpcResponse::ok(id, json!({ "contents": [contents] }))
}
