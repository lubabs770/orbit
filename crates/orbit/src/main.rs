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
    if cli.help {
        println!("{}", orbit::cli::HELP);
        return;
    }
    if cli.version {
        println!("orbit {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Err(e) = orbit::run::run(&cli.files, cli.clean) {
        eprintln!("orbit: {e}");
        std::process::exit(1);
    }
}
