fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("ctl") {
        std::process::exit(orbit::ctl::main(&args[1..]));
    }
    println!("orbit {}", env!("CARGO_PKG_VERSION"));
}
