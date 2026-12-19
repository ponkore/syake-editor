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

use syake_protocol::endpoint::Endpoint;
use syake_protocol::frame::{read_msg, write_msg};
use syake_protocol::msg::{C2S, S2C};
use syake_protocol::project::Project;

use crate::conn::{ConnectError, connect_or_spawn};

/// 対応している MCP の版（新しい順）。相手が求めた版がこの中にあれば、それで答える
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// 道具の一覧（名前、説明、引数の JSON Schema）
fn tools() -> Value {
    let file = json!({ "type": "string", "description": "プロジェクトのルートからの相対パス（絶対パスでもよい）" });
    json!([
        {
            "name": "get_editor_state",
            "description": "syake エディタの状態を返す。利用者がいま見ているファイル、カーソルの位置、選択範囲（その文字列も）、画面に見えている行、分けたウィンドウそれぞれのファイル、開いているファイルの一覧（未保存の変更があるか、エラーと警告の数）。行と桁は 1 から数え、桁は文字の数。「ここ」「選んだところ」など、利用者がエディタで見ているものを指すときに使う",
            "inputSchema": { "type": "object", "properties": {} },
        },
        {
            "name": "get_diagnostics",
            "description": "エディタの LSP の診断（エラー、警告など）を返す。file を省くと、開いているファイルすべて。保存していない変更に対する診断も含む",
            "inputSchema": { "type": "object", "properties": { "file": file } },
        },
        {
            "name": "read_buffer",
            "description": "エディタのバッファの中身を返す（保存していない変更も含む）。開いていないファイルは読めない（ディスクのファイルをそのまま読む）。一度に 2000 行まで",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": file,
                    "start_line": { "type": "integer", "description": "最初の行（1 から。省くと 1）" },
                    "end_line": { "type": "integer", "description": "最後の行（含む。省くと末尾）" },
                },
                "required": ["file"],
            },
        },
        {
            "name": "edit_buffer",
            "description": "エディタのバッファの old_string を new_string に置き換える（保存していない変更も含めて探す）。開いていなければ開く。ディスクには書かない（保存するには save_buffer で利用者に求める）。利用者は 1 回の undo で戻せる。old_string は 1 か所に決まるように前後を含める（replace_all なら、すべてを置き換える）。無いファイルは、old_string を空にすると新しく作る",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": file,
                    "old_string": { "type": "string", "description": "置き換える文字列（そのままの一致。空なら新しいファイル）" },
                    "new_string": { "type": "string", "description": "置き換えた後の文字列" },
                    "replace_all": { "type": "boolean", "description": "すべての一致を置き換える（既定は false）" },
                },
                "required": ["file", "old_string", "new_string"],
            },
        },
        {
            "name": "open_file",
            "description": "利用者がいま使っているエディタの画面に、ファイルを開いて見せる（行と桁を指定すれば、そこへカーソルを移す）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": file,
                    "line": { "type": "integer", "description": "行（1 から）" },
                    "column": { "type": "integer", "description": "桁（1 から。文字の数）" },
                },
                "required": ["file"],
            },
        },
        {
            "name": "save_buffer",
            "description": "バッファをディスクに保存するよう利用者に求める。エディタに差分を出して y / n で尋ね、利用者が答えるまで待つ。断られたら失敗を返す（バッファの変更は残る）",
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
                    "instructions": format!(
                        "syake エディタ（{}）の状態を読み、バッファを編集する。利用者がエディタで見ているもの・選んだものを知りたいときは get_editor_state を使う",
                        project.describe()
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
                let error = json!({ "code": -32601, "message": format!("{method} は扱わない") });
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
                return Err(format!(
                    "このプロジェクト（{}）の syake エディタが動いていない。利用者が syake でファイルを開いていれば使える",
                    project.describe()
                ));
            }
            Err(e) => return Err(e.to_string()),
        };
        let msg = C2S::Mcp { req, tool: tool.to_string(), args: args.to_string() };
        write_msg(&mut c.wr, &msg).await.map_err(|e| e.to_string())?;
        loop {
            match read_msg::<_, S2C>(&mut c.rd).await {
                Ok((S2C::McpResult { req: r, ok, text }, _)) if r == req => return Ok((ok, text)),
                Ok((S2C::Bye, _)) | Err(_) => return Err("エディタが終わった".into()),
                Ok(_) => {}
            }
        }
    })
}
