use std::process::ExitCode;

use sonaleaf_cli::Args;
use clap::Parser;
use clap::error::ErrorKind;

use sonaleaf_cli::portable;

fn main() -> ExitCode {
    let json = std::env::args_os().any(|arg| arg == "--json");
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(error) => {
            let exit_code = error.exit_code();
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) || !json
            {
                let _ = error.print();
            } else {
                eprintln!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "schema_version": sonaleaf_cli::JSON_SCHEMA_VERSION,
                        "error": {
                            "code": "invalid_arguments",
                            "message": error.to_string(),
                            "exit_code": exit_code,
                        }
                    }))
                    .expect("argument error response is always serializable")
                );
            }
            return ExitCode::from(exit_code as u8);
        }
    };

    let mut args = args;
    let root = match portable::root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let environment = match portable::runtime_environment(&root) {
        Ok(vars) => vars,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    for (key, path) in environment {
        // SAFETY: before Tokio starts its worker threads.
        unsafe { std::env::set_var(key, path) };
    }
    if args.generates_config() && (args.db_path.is_some() || args.base.is_some()) {
        eprintln!("mcp-config follows the portable library. Remove --db-path and --base.");
        return ExitCode::FAILURE;
    }
    if !args.generates_config() && !args.verifies_recordings() && args.db_path.is_none() && args.base.is_none() {
        match portable::data(&root) {
            Ok(dir) => args.db_path = Some(dir.join("library.sqlite")),
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        }
    }
    run(args)
}

#[tokio::main]
async fn run(args: Args) -> ExitCode {
    let json = args.json;
    let result = sonaleaf_cli::run_local(args).await;
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            if json {
                eprintln!("{}", error.to_json());
            } else {
                eprintln!("error: {error}");
            }
            ExitCode::from(error.exit_code())
        }
    }
}
