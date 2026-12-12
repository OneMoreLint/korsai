use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "onemorelint") {
        args.next();
    }
    let (request, configuration) = match onemorelint::parse(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("onemorelint: {error}\n\n{}", onemorelint::USAGE);
            return ExitCode::from(2);
        }
    };
    match request {
        onemorelint::Request::Help => {
            println!("{}", onemorelint::USAGE);
            ExitCode::SUCCESS
        }
        onemorelint::Request::Version => {
            println!("onemorelint {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        onemorelint::Request::Run => match onemorelint::run(&configuration) {
            Ok(diagnostics) => {
                let rendered = onemorelint::render(&configuration, &diagnostics);
                if let Err(error) = std::io::stdout().write_all(rendered.as_bytes())
                    && error.kind() != std::io::ErrorKind::BrokenPipe
                {
                    eprintln!("onemorelint: failed to write output: {error}");
                    return ExitCode::from(2);
                }
                if diagnostics.is_empty() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(error) => {
                eprintln!("onemorelint: {error}");
                ExitCode::from(2)
            }
        },
    }
}
