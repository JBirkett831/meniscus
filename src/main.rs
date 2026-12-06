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
        BackendKind::Offscreen if args.shot_after.is_some() => backend::offscreen::live(&args),
        BackendKind::Offscreen => match args.bench {
            Some(frames) => {
                backend::offscreen::bench(&args.scene, frames, args.at).map(|(median, p95)| {
                    println!(
                        "{}: {frames} frames, median {median:.2} ms, 95th percentile {p95:.2} ms",
                        args.scene
                    );
                })
            }
            None => backend::offscreen::screenshot(
                &args.scene,
                args.scale,
                args.at,
                std::path::Path::new(&args.out),
            ),
        },
    };
    if let Err(err) = result {
        eprintln!("meniscus: {err}");
        std::process::exit(1);
    }
}
