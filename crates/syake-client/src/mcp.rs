//! 標準入出力の MCP サーバー（`syake mcp`。docs/concept-r4.md §5-4）。
//!
//! - エージェント（Claude Code など）が起動する。カレントディレクトリからプロジェクトを決め（§4-2）、そのプロジェクトの
//!   バックエンドに、既存の接続口（本人だけが使える）でつなぐ。バックエンドが動いていなければ起動しない
//!   （エディタを開いていなければ、見せる状態が無いので）
//! - 道具の一覧と説明はここで持ち、道具の中身はバックエンドの編集スレッドが行う（`C2S::Mcp`）
//! - 呼び出しごとにスレッドを立ててバックエンドにつなぐ（保存の承認を待つ間も、ほかの呼び出しに答えられるように）
//! - メッセージは 1 行に 1 つの JSON-RPC 2.0（MCP の stdio）

use std::io::{self, BufRead, Write};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use syake_i18n::tr;
use syake_protocol::endpoint::Endpoint;
use syake_protocol::frame::{read_msg, write_msg};
use syake_protocol::msg::{C2S, S2C};
use syake_protocol::project::Project;

use crate::conn::{ConnectError, connect_or_spawn};

/// 対応している MCP の版（新しい順）。相手が求めた版がこの中にあれば、それで答える
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// 道具の一覧（名前、説明、引数の JSON Schema）
fn tools() -> Value {
    let file = json!({ "type": "string", "description": tr!("Path relative to the project root (an absolute path also works)") });
    json!([
        {
            "name": "get_editor_state",
            "description": tr!("Returns the state of the syake editor: the file the user is looking at, the cursor position, the selection (with its text), the visible lines, the file in each split window, and the list of open files (whether they have unsaved changes, and the numbers of errors and warnings). Lines and columns start at 1, and columns count characters. Use this when the user refers to what they see in the editor, such as \"here\" or \"the selected part\""),
            "inputSchema": { "type": "object", "properties": {} },
        },
        {
            "name": "get_diagnostics",
            "description": tr!("Returns the LSP diagnostics (errors, warnings and so on) of the editor. Without file, returns those of all open files. Includes diagnostics for unsaved changes"),
            "inputSchema": { "type": "object", "properties": { "file": file } },
        },
        {
            "name": "read_buffer",
            "description": tr!("Returns the contents of a buffer in the editor (including unsaved changes). Files that are not open cannot be read (read them from disk instead). At most 2000 lines at a time"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": file,
                    "start_line": { "type": "integer", "description": tr!("First line (from 1; 1 if omitted)") },
                    "end_line": { "type": "integer", "description": tr!("Last line (inclusive; the end if omitted)") },
                },
                "required": ["file"],
            },
        },
        {
            "name": "edit_buffer",
            "description": tr!("Replaces old_string with new_string in a buffer of the editor (unsaved changes are searched too). Opens the file if it is not open. Does not write to disk (use save_buffer to ask the user to save). The user can revert the edit with one undo. Include enough context for old_string to match exactly one place (with replace_all, every match is replaced). For a file that does not exist, an empty old_string creates it"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": file,
                    "old_string": { "type": "string", "description": tr!("Text to replace (matched literally; empty for a new file)") },
                    "new_string": { "type": "string", "description": tr!("Text to replace it with") },
                    "replace_all": { "type": "boolean", "description": tr!("Replace every match (false by default)") },
                },
                "required": ["file", "old_string", "new_string"],
            },
        },
        {
            "name": "open_file",
            "description": tr!("Opens a file and shows it in the editor the user is using (with a line and a column, moves the cursor there)"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": file,
                    "line": { "type": "integer", "description": tr!("Line (from 1)") },
                    "column": { "type": "integer", "description": tr!("Column (from 1, in characters)") },
                },
                "required": ["file"],
            },
        },
        {
            "name": "save_buffer",
            "description": tr!("Asks the user to save a buffer to disk. The editor shows the diff, asks y / n, and waits for the answer. Fails if the user refuses (the changes stay in the buffer)"),
            "inputSchema": { "type": "object", "properties": { "file": file }, "required": ["file"] },
        },
    ])
}

/// MCP サーバーを動かす（標準入力が閉じるまで）
pub fn serve() -> io::Result<()> {
    let project = Project::for_cwd()?;
    let out = Arc::new(Mutex::new(io::stdout()));
    let next = Arc::new(Mutex::new(0u64));
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                send(
                    &out,
                    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } }),
                );
                continue;
            }
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
        // 通知（id が無い）には答えない
        let Some(id) = id else { continue };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result = match method.as_str() {
            "initialize" => {
                let want = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
                let version = VERSIONS.iter().find(|v| **v == want).unwrap_or(&VERSIONS[1]);
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "syake", "version": syake_protocol::APP_VERSION },
                    "instructions": tr!(
                        "Reads the state of the syake editor ({project}) and edits its buffers. Use get_editor_state to learn what the user is looking at or has selected in the editor",
                        project = project.describe()
                    ),
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let req = {
                    let mut n = next.lock().expect("毒されない");
                    *n += 1;
                    *n
                };
                let (out, project) = (out.clone(), project.clone());
                // 保存の承認は利用者の答えを待つので、ほかの呼び出しを止めないようにスレッドで
                std::thread::spawn(move || {
                    let (ok, text) = match call(&project, req, &name, &args) {
                        Ok(r) => r,
                        Err(e) => (false, e),
                    };
                    let result = json!({ "content": [{ "type": "text", "text": text }], "isError": !ok });
                    send(&out, json!({ "jsonrpc": "2.0", "id": id, "result": result }));
                });
                continue;
            }
            _ => {
                let error = json!({ "code": -32601, "message": tr!("{method} is not supported", method) });
                send(&out, json!({ "jsonrpc": "2.0", "id": id, "error": error }));
                continue;
            }
        };
        send(&out, json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }
    Ok(())
}

fn send(out: &Mutex<io::Stdout>, msg: Value) {
    let mut o = out.lock().expect("毒されない");
    let _ = writeln!(o, "{msg}");
    let _ = o.flush();
}

/// バックエンドにつないで道具を呼ぶ。(成功か, 文字列)
fn call(project: &Project, req: u64, tool: &str, args: &Value) -> Result<(bool, String), String> {
    let rt = crate::rt().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ep = Endpoint::new(project.clone());
        let mut c = match connect_or_spawn(&ep, None).await {
            Ok(c) => c,
            Err(ConnectError::Io(_)) => {
                return Err(tr!(
                    "The syake editor of this project ({project}) is not running. It is available while the user has files open in syake",
                    project = project.describe()
                ));
            }
            Err(e) => return Err(e.to_string()),
        };
        let msg = C2S::Mcp { req, tool: tool.to_string(), args: args.to_string() };
        write_msg(&mut c.wr, &msg).await.map_err(|e| e.to_string())?;
        loop {
            match read_msg::<_, S2C>(&mut c.rd).await {
                Ok((S2C::McpResult { req: r, ok, text }, _)) if r == req => return Ok((ok, text)),
                Ok((S2C::Bye, _)) | Err(_) => return Err(tr!("The editor has exited")),
                Ok(_) => {}
            }
        }
    })
}
