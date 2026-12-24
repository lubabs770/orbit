//! `orbit --health`, run as a program.

#[test]
fn health_reports_a_broken_init_lua_and_fails() {
    let dir = std::env::temp_dir().join(format!("orbit-health-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("orbit")).unwrap();
    std::fs::write(dir.join("orbit/init.lua"), "orbit.option.set(\"x\", 1\n").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_orbit"))
        .arg("--health")
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("✗ config: "), "{text}");
    assert!(text.contains("Orbit health"), "the report still follows");
    assert_eq!(out.status.code(), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn health_names_keys_bound_to_unknown_commands_or_modes() {
    let dir = std::env::temp_dir().join(format!("orbit-health-keys-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("orbit")).unwrap();
    std::fs::write(
        dir.join("orbit/init.lua"),
        "orbit.keymap.set(\"normal\", \"Q\", \"no.such.command\")\n\
         orbit.keymap.set(\"nromal\", \"j\", \"move.down\")\n\
         orbit.keymap.set(\"normal\", \"Z\", \"later.defined\")\n\
         orbit.command.define(\"later.defined\", function() end)\n",
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_orbit"))
        .arg("--health")
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("Q (normal) runs unknown command \"no.such.command\""),
        "{text}"
    );
    assert!(
        text.contains("j is bound in unknown mode \"nromal\""),
        "{text}"
    );
    assert!(
        !text.contains("later.defined"),
        "defined after binding is fine: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
