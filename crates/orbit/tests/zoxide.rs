//! zoxide, through a fake `zoxide` (its own test binary: it sets
//! ORBIT_ZOXIDE for the whole process).
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use orbit::app::{default_runtime_dir, App, AppOptions};

#[test]
fn names_that_arent_folders_go_through_zoxide_and_visits_are_added() {
    let tmp = std::env::temp_dir().join(format!("orbit-zoxide-{}", std::process::id()));
    std::fs::create_dir_all(tmp.join("projx")).unwrap();
    let tmp = orbit_core::save::canonical(&tmp).unwrap();
    let projx = tmp.join("projx");
    let log = tmp.join("added");
    let fake = tmp.join("zoxide");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  query) echo '{}' ;;\n  add) echo \"$3\" >> '{}' ;;\nesac\n",
            projx.display(),
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("ORBIT_ZOXIDE", &fake);

    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let cwd = |a: &App| a.rt.editor.borrow().buffer().cwd.clone();
    let cd = |a: &App, to: &str| a.rt.dispatch("shell.cd", &vec![to.to_string()], None);

    // --clean: zoxide is off
    assert!(cd(&app, "projx").is_err());
    app.rt
        .exec("orbit.option.set('zoxide', true)", "=t")
        .unwrap();

    // a real folder wins; a name that isn't one goes to zoxide's match
    cd(&app, &tmp.display().to_string()).unwrap();
    assert_eq!(cwd(&app), Some(tmp.clone()));
    cd(&app, "proj").unwrap();
    assert_eq!(cwd(&app), Some(projx.clone()));

    // :e with a bare name opens zoxide's folder as a listing
    app.rt
        .dispatch("file.open", &vec!["proj".into()], None)
        .unwrap();
    assert_eq!(
        app.rt.editor.borrow().buffer().kind.as_deref(),
        Some("adapter"),
        "a folder listing, not a new file called proj"
    );

    // folders Orbit went to were added
    let deadline = Instant::now() + Duration::from_secs(5);
    let added = loop {
        let s = std::fs::read_to_string(&log).unwrap_or_default();
        if s.lines().count() >= 2 || Instant::now() > deadline {
            break s;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        added.lines().any(|l| l == tmp.display().to_string()),
        "{added}"
    );
    assert!(
        added.lines().any(|l| l == projx.display().to_string()),
        "{added}"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}
