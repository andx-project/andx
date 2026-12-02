use std::process::ExitCode;

use clap::Parser;

use andx::cli::{self, Cli};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let ui = cli.ui();

    match cli::execute(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            ui.error(&err);
            let code = err.exit_code();
            ExitCode::from(u8::try_from(code).unwrap_or(2))
        }
    }
}
