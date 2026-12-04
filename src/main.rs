use std::process::ExitCode;

use clap::Parser;

use andx::cli::{self, Cli};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let ui = cli.ui();

    // The JSON document is written by the dispatcher, which owns the same `Ui`
    // the command used; main only renders the human block on stderr.
    match cli::execute(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            ui.error(&err);
            let code = err.exit_code();
            ExitCode::from(u8::try_from(code).unwrap_or(2))
        }
    }
}
