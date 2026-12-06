use meniscus::{
    backend,
    cli::{self, BackendKind},
};
use tracing_subscriber::EnvFilter;

fn main() {
    // Log level comes from RUST_LOG, e.g. RUST_LOG=debug. Default: info.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };

    let result = match args.backend {
        BackendKind::Winit => backend::winit::run(&args),
    };
    if let Err(err) = result {
        eprintln!("meniscus: {err}");
        std::process::exit(1);
    }
}
