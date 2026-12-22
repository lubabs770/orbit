//! `orbit ctl`: a small client for the state socket.

use std::io::{BufRead, BufReader, Write};

use interprocess::local_socket::{prelude::*, Stream};
use serde_json::{json, Value};

use crate::rpc::{socket_dir, to_name};

/// Sends one request and returns its result or error message.
pub fn call(endpoint: &str, method: &str, params: Value) -> Result<Value, String> {
    let conn = Stream::connect(to_name(endpoint).map_err(|e| e.to_string())?)
        .map_err(|e| format!("cannot connect to {endpoint}: {e}"))?;
    let mut conn = BufReader::new(conn);
    let req = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    conn.get_mut()
        .write_all(format!("{req}\n").as_bytes())
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    conn.read_line(&mut line).map_err(|e| e.to_string())?;
    let resp: Value = serde_json::from_str(&line).map_err(|e| format!("bad response: {e}"))?;
    if let Some(err) = resp.get("error") {
        return Err(err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("error")
            .to_string());
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

/// The socket to talk to: `--socket`, else $ORBIT_SOCKET, else the latest
/// orbit started.
pub fn endpoint(socket: Option<String>) -> Option<String> {
    socket
        .or_else(|| std::env::var("ORBIT_SOCKET").ok().filter(|s| !s.is_empty()))
        .or_else(|| {
            // only trust `latest` inside a folder that is ours alone
            crate::private_dir(&socket_dir(), false).ok()?;
            std::fs::read_to_string(socket_dir().join("latest")).ok()
        })
}

pub const USAGE: &str = "usage: orbit ctl [--socket NAME] <state | commands | run NAME [ARGS..] | read ID | sel get | raw METHOD [JSON]>";

/// Runs `orbit ctl ARGS`; returns the process exit code.
pub fn main(args: &[String]) -> i32 {
    let mut args = args.to_vec();
    let mut socket = None;
    if let Some(i) = args.iter().position(|a| a == "--socket") {
        if i + 1 >= args.len() {
            eprintln!("{USAGE}");
            return 2;
        }
        socket = Some(args.remove(i + 1));
        args.remove(i);
    }
    let Some(endpoint) = endpoint(socket) else {
        eprintln!("no running orbit found (set ORBIT_SOCKET or pass --socket)");
        return 1;
    };
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let (method, params) = match a.as_slice() {
        ["state"] => ("state.get", Value::Null),
        ["commands"] => ("command.list", Value::Null),
        ["run", name, rest @ ..] => ("command.run", json!({"name": name, "args": rest})),
        ["read", id] => match id.parse::<u64>() {
            Ok(id) => ("buffer.read", json!({"id": id})),
            Err(_) => {
                eprintln!("buffer id must be a number");
                return 2;
            }
        },
        ["sel", "get"] => {
            return match call(&endpoint, "state.get", Value::Null) {
                Ok(state) => {
                    let focus = state["focus"].clone();
                    let view = state["views"]
                        .as_array()
                        .and_then(|vs| vs.iter().find(|v| v["id"] == focus))
                        .cloned();
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&view.unwrap_or(Value::Null)).unwrap()
                    );
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            };
        }
        ["raw", method] => (*method, Value::Null),
        ["raw", method, params] => match serde_json::from_str(params) {
            Ok(p) => (*method, p),
            Err(e) => {
                eprintln!("bad JSON: {e}");
                return 2;
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    match call(&endpoint, method, params) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
