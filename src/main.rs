use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "korsai") {
        args.next();
    }
    if args.peek().is_some_and(|arg| arg == "check") {
        args.next();
    }
    let (request, configuration) = match korsai::parse(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("korsai: {error}\n\n{}", korsai::USAGE);
            return ExitCode::from(2);
        }
    };
    match request {
        korsai::Request::Help => {
            println!("{}", korsai::USAGE);
            ExitCode::SUCCESS
        }
        korsai::Request::Version => {
            println!("korsai {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        korsai::Request::Setup => match korsai::setup(&configuration) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("korsai: {error}");
                ExitCode::from(2)
            }
        },
        korsai::Request::Fix(fixing) => match korsai::fix(&configuration, fixing) {
            Ok(fixed) => {
                print!("{}", korsai::render_fixed(&fixed));
                if fixed.left.diagnostics.is_empty() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(error) => {
                eprintln!("korsai: {error}");
                ExitCode::from(2)
            }
        },
        korsai::Request::Run => match korsai::check(&configuration) {
            Ok(report) => {
                if let Some(path) = &configuration.write_baseline {
                    let noun = if report.baselined == 1 {
                        "finding"
                    } else {
                        "findings"
                    };
                    eprintln!(
                        "korsai: recorded {} {noun} in {}",
                        report.baselined,
                        path.display()
                    );
                }
                let rendered = korsai::render(&configuration, &report);
                if let Err(error) = std::io::stdout().write_all(rendered.as_bytes())
                    && error.kind() != std::io::ErrorKind::BrokenPipe
                {
                    eprintln!("korsai: failed to write output: {error}");
                    return ExitCode::from(2);
                }
                if report.diagnostics.is_empty() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(error) => {
                eprintln!("korsai: {error}");
                ExitCode::from(2)
            }
        },
    }
}
