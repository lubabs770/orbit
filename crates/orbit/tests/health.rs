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
