fn main() {
    std::process::exit(komnet_cli::run(
        &std::env::args().skip(1).collect::<Vec<_>>(),
    ));
}
