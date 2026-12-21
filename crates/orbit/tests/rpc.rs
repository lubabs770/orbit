use std::cell::RefCell;
use std::rc::Rc;

use orbit::rpc::{handle, Request, METHOD_NOT_FOUND};
use orbit_core::testing::{editor, state};
use orbit_lua::Runtime;
use serde_json::{json, Value};

fn rt(marked: &str) -> Rc<Runtime> {
    Runtime::new(Rc::new(RefCell::new(editor(marked)))).unwrap()
}

fn req(method: &str, params: Value) -> Request {
    Request {
        id: Some(json!(1)),
        method: method.into(),
        params,
    }
}

#[test]
fn state_get_shape() {
    let rt = rt("é#[a|]#");
    let s = handle(&rt, &req("state.get", Value::Null)).unwrap();
    assert_eq!(s["mode"], "normal");
    assert_eq!(s["buffers"].as_array().unwrap().len(), 1);
    let v = &s["views"][0];
    assert_eq!(v["selections"][0], json!({"anchor": 2, "head": 3}));
    assert_eq!(s["focus"], v["id"]);
}

#[test]
fn command_run_moves_cursor() {
    let rt = rt("#[a|]#bc");
    handle(
        &rt,
        &req("command.run", json!({"name": "move.right", "count": 2})),
    )
    .unwrap();
    assert_eq!(state(&rt.editor.borrow()), "ab#[c|]#");
    let e = handle(&rt, &req("command.run", json!({"name": "nope"}))).unwrap_err();
    assert!(e.message.contains("unknown command"));
}

#[test]
fn unknown_method_error_code() {
    let rt = rt("#[a|]#");
    assert_eq!(
        handle(&rt, &req("x.y", Value::Null)).unwrap_err().code,
        METHOD_NOT_FOUND
    );
}

#[test]
fn buffer_edit_is_one_undo_step() {
    let rt = rt("#[h|]#ello");
    let id = rt.editor.borrow().view().buffer;
    handle(
        &rt,
        &req(
            "buffer.edit",
            json!({"id": id, "from": 5, "to": 5, "text": "!"}),
        ),
    )
    .unwrap();
    handle(
        &rt,
        &req(
            "buffer.edit",
            json!({"id": id, "from": 0, "to": 1, "text": "J"}),
        ),
    )
    .unwrap();
    let t = handle(&rt, &req("buffer.read", json!({"id": id}))).unwrap();
    assert_eq!(t["text"], "Jello!");
    rt.dispatch("edit.undo", &vec![], None).unwrap();
    assert_eq!(rt.editor.borrow().text().to_string(), "hello!");
}

#[cfg(unix)]
#[test]
fn socket_round_trip() {
    use std::sync::Arc;
    let endpoint = std::env::temp_dir()
        .join(format!("orbit-test-{}.sock", std::process::id()))
        .display()
        .to_string();
    let rt = rt("#[a|]#");
    let mut server = orbit::rpc::Server::start(&endpoint, Arc::new(|| {})).unwrap();
    let ep = endpoint.clone();
    let client = std::thread::spawn(move || orbit::ctl::call(&ep, "command.list", Value::Null));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !client.is_finished() && std::time::Instant::now() < deadline {
        server.poll(&rt);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let list = client.join().unwrap().unwrap();
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "file.save"));
}
