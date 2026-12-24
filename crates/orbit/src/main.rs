fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match orbit::cli::parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let Some(ctl) = cli.ctl {
        std::process::exit(orbit::ctl::main(&ctl));
    }
    if let Some(mcp) = cli.mcp {
        std::process::exit(orbit::mcp::main(&mcp));
    }
    if let Some(ssh) = cli.ssh {
        std::process::exit(orbit::ssh::main(&ssh));
    }
    if cli.help {
        println!("{}", orbit::cli::HELP);
        return;
    }
    if cli.version {
        println!("orbit {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if cli.health {
        let app = orbit::app::App::new(orbit::app::AppOptions {
            clean: cli.clean,
            config_dir: orbit::app::default_config_dir(),
            runtime_dir: orbit::app::default_runtime_dir(),
            palette: None,
        });
        match app {
            Ok(app) => print!("{}", orbit::lsp::health(&app.rt)),
            Err(e) => {
                eprintln!("orbit: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Err(e) = orbit::run::run(&cli.files, cli.clean) {
        eprintln!("orbit: {e}");
        std::process::exit(1);
    }
}
