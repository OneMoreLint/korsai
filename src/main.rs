use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let (request, configuration) = match onemorelint::parse(std::env::args().skip(1)) {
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
                let _ = std::io::stdout().write_all(rendered.as_bytes());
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
