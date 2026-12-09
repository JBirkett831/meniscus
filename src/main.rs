use meniscus::{
    backend,
    cli::{self, BackendKind},
};
use tracing_subscriber::EnvFilter;

fn main() {
    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };

    if args.list_bindings {
        let bindings =
            meniscus::model::bindings::Bindings::new(meniscus::model::bindings::Modifier::Super);
        for (keys, what) in bindings.list() {
            println!("{keys}\t{what}");
        }
        return;
    }

    if args.lock {
        if let Err(why) = meniscus::shell::greeter::lock::request_lock() {
            eprintln!("meniscus --lock: {why}");
            std::process::exit(1);
        }
        return;
    }

    // Log level comes from RUST_LOG, e.g. RUST_LOG=debug. Default: info.
    // On the real screen the console can't show logs, so they go to a file.
    // On the real screen also keep libseat's own messages: they say why the
    // screen and input devices could (not) be had.
    let default = if args.backend == BackendKind::Tty {
        "info,libseat=debug"
    } else {
        "info"
    };
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| default.into());
    let log_file = (args.backend == BackendKind::Tty)
        .then(backend::tty::log_path)
        .flatten()
        .and_then(|path| {
            std::fs::create_dir_all(path.parent()?).ok()?;
            let file = std::fs::File::create(&path).ok()?;
            eprintln!("meniscus: logging to {}", path.display());
            Some(file)
        });
    match log_file {
        Some(file) => tracing_subscriber::fmt()
            .with_env_filter(filter())
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init(),
        None => tracing_subscriber::fmt().with_env_filter(filter()).init(),
    }
    // A crash on the real screen should leave a trace in the log too.
    std::panic::set_hook(Box::new(|info| {
        tracing::error!("meniscus crashed: {info}");
        eprintln!("meniscus crashed: {info}");
    }));

    let result = match args.backend {
        BackendKind::Winit => backend::winit::run(&args),
        BackendKind::Tty => backend::tty::run(&args),
        BackendKind::Offscreen if args.shot_after.is_some() || args.greeter => {
            backend::offscreen::live(&args)
        }
        BackendKind::Offscreen => match args.bench {
            Some(frames) => backend::offscreen::bench(&args.scene, frames, args.at, args.scale)
                .map(|(median, p95)| {
                    println!(
                        "{}: {frames} frames, median {median:.2} ms, 95th percentile {p95:.2} ms",
                        args.scene
                    );
                }),
            None => backend::offscreen::screenshot(
                &args.scene,
                args.scale,
                args.at,
                std::path::Path::new(&args.out),
            ),
        },
    };
    if let Err(err) = result {
        tracing::error!("meniscus stopped: {err}");
        eprintln!("meniscus: {err}");
        std::process::exit(1);
    }
}
