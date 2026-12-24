use std::cell::RefCell;
use std::rc::Rc;

use orbit_core::testing::{editor, state};
use orbit_core::Key;
use orbit_lua::Runtime;

fn rt(marked: &str) -> Rc<Runtime> {
    Runtime::new(Rc::new(RefCell::new(editor(marked)))).unwrap()
}

fn feed(rt: &Runtime, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        let _ = rt.handle_key(k);
    }
}

#[test]
fn define_and_bind_lua_command() {
    let rt = rt("#[a|]#bc");
    rt.exec(
        r#"
        orbit.command.define("twice", function(ctx)
          for _ = 1, 2 do orbit.command.run("move.right", nil, { count = ctx.count }) end
        end, { desc = "move twice" })
        orbit.keymap.set("normal", "Q", "twice")
        "#,
        "t",
    )
    .unwrap();
    feed(&rt, "Q");
    assert_eq!(state(&rt.editor.borrow()), "ab#[c|]#");
}

#[test]
fn lua_command_edits_undo_as_one_step() {
    let rt = rt("#[h|]#ello");
    rt.exec(
        r#"orbit.keymap.set("normal", "Q", function()
             local b = orbit.buffer.current()
             b:edit(0, 0, "X")
             b:edit({ {1, 1, "Y"}, {5, 6, "Z"} })
           end)"#,
        "t",
    )
    .unwrap();
    feed(&rt, "Q");
    assert_eq!(rt.editor.borrow().text().to_string(), "XYhellZ");
    feed(&rt, "u");
    assert_eq!(rt.editor.borrow().text().to_string(), "hello");
}

#[test]
fn byte_offsets_reject_mid_char() {
    let rt = rt("#[é|]#a");
    let r = rt.exec("orbit.buffer.current():edit(1, 1, 'x')", "t");
    assert!(r.unwrap_err().contains("inside a character"));
    rt.exec(
        "local b = orbit.buffer.current(); b:edit(2, 2, 'x'); assert(b:text() == 'éxa')",
        "t",
    )
    .unwrap();
}

#[test]
fn lua_error_is_reported_not_fatal() {
    let rt = rt("#[a|]#");
    rt.exec(
        "orbit.command.define('boom', function() error('kaboom') end)",
        "t",
    )
    .unwrap();
    let r = rt.dispatch("boom", &vec![], None);
    assert!(r.unwrap_err().contains("kaboom"));
    assert!(rt
        .editor
        .borrow()
        .last_message()
        .unwrap()
        .text
        .contains("kaboom"));
    // pcall sees the error from command.run
    rt.exec("assert(not pcall(orbit.command.run, 'boom'))", "t")
        .unwrap();
}

#[test]
fn hooks_fire_after_command_and_can_be_removed() {
    let rt = rt("#[a|]#");
    rt.exec(
        r#"
        seen = {}
        local id = orbit.on("mode.changed", function(ev) seen[#seen + 1] = ev.mode end)
        orbit.on("buffer.changed", function(ev) changed = ev.buffer.id end)
        hook_id = id
        "#,
        "t",
    )
    .unwrap();
    feed(&rt, "ix<esc>");
    rt.exec("assert(#seen == 2 and seen[1] == 'insert' and seen[2] == 'normal', table.concat(seen, ','))", "t").unwrap();
    rt.exec("assert(changed == orbit.buffer.current().id)", "t")
        .unwrap();
    rt.exec("assert(orbit.off(hook_id)); seen = {}", "t")
        .unwrap();
    feed(&rt, "i<esc>");
    rt.exec("assert(#seen == 0)", "t").unwrap();
}

#[test]
fn redefining_a_command_replaces_it() {
    let rt = rt("#[a|]#");
    rt.exec("orbit.command.define('x', function() n = 1 end); orbit.command.define('x', function() n = 2 end); orbit.command.run('x'); assert(n == 2)", "t").unwrap();
    // built-ins can be replaced too
    rt.exec(
        "orbit.command.define('move.right', function() moved = true end)",
        "t",
    )
    .unwrap();
    feed(&rt, "l");
    rt.exec("assert(moved)", "t").unwrap();
}

#[test]
fn unknown_mode_and_option_error() {
    let rt = rt("#[a|]#");
    assert!(rt.exec("orbit.mode.set('nope')", "t").is_err());
    rt.exec(
        "orbit.mode.define('nope'); orbit.mode.set('nope'); assert(orbit.mode.get() == 'nope')",
        "t",
    )
    .unwrap();
    assert!(rt.exec("orbit.option.set('bogus', 1)", "t").is_err());
    rt.exec(
        "orbit.option.set('tab_width', 2); assert(orbit.option.get('tab_width') == 2)",
        "t",
    )
    .unwrap();
}

#[test]
fn selections_are_byte_offsets() {
    let rt = rt("é#[a|]#");
    rt.exec(
        r#"local v = orbit.view.current()
           local s = v:selections()
           assert(s[1].anchor == 2 and s[1].head == 3, s[1].anchor .. ',' .. s[1].head)
           v:set_selections({ {anchor = 0, head = 2} })
           assert(tostring(v):match('orbit.view'))
           assert(v == orbit.view.current())"#,
        "t",
    )
    .unwrap();
    assert_eq!(state(&rt.editor.borrow()), "#[é|]#a");
}

#[test]
fn runaway_lua_is_stopped() {
    let rt = rt("#[a|]#");
    let t = std::time::Instant::now();
    let e = rt.exec("while true do end", "t").unwrap_err();
    assert!(e.contains("ran too long"), "{e}");
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
    // JIT-compiled loop body with work in it
    let e = rt
        .exec("local x = 0 while true do x = x + 1 end", "t")
        .unwrap_err();
    assert!(e.contains("ran too long"), "{e}");
    // inside a coroutine too
    let t = std::time::Instant::now();
    let e = rt
        .exec("coroutine.wrap(function() while true do end end)()", "t")
        .unwrap_err();
    assert!(e.contains("ran too long"), "{e}");
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
    // the editor still works afterwards
    rt.exec("orbit.message('alive')", "t").unwrap();
    // a stuck statusline segment shows ! instead of freezing the frame
    rt.exec(
        "orbit.statusline.left = { function() while true do end end }",
        "t",
    )
    .unwrap();
    let view = rt.editor.borrow().focus;
    assert_eq!(rt.statusline(view).0[0].text, "!");
}

#[test]
fn print_goes_to_the_message_line() {
    let rt = rt("#[a|]#");
    rt.exec("print('HELLO', 7, nil)", "t").unwrap();
    assert_eq!(
        rt.editor.borrow().last_message().unwrap().text,
        "HELLO\t7\tnil"
    );
}
