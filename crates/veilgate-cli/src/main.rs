mod commands;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "veilgate", version, about = "Privacy-first LLM gateway")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    Serve(commands::serve::ServeArgs),
    ListUsers,
    ResetPassword {
        username: String,
        #[arg(long)]
        password: Option<String>,
    },
    MakeAdmin {
        username: String,
    },
    CheckRouting {
        #[arg(long)]
        limit: Option<usize>,
    },
    DiagnoseAnalysis {
        #[arg(required = true)]
        messages: Vec<String>,
        #[arg(long)]
        no_system_prompt: bool,
        #[arg(long)]
        always_ask: bool,
    },
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli
        .command
        .unwrap_or(Command::Serve(commands::serve::ServeArgs::default()))
    {
        Command::Serve(args) => commands::serve::run(args).await,
        Command::ListUsers => commands::admin::list_users().await,
        Command::ResetPassword { username, password } => {
            commands::admin::reset_password(&username, password).await
        }
        Command::MakeAdmin { username } => commands::admin::make_admin(&username).await,
        Command::CheckRouting { limit } => commands::analysis::check_routing(limit).await,
        Command::DiagnoseAnalysis {
            messages,
            no_system_prompt,
            always_ask,
        } => commands::analysis::diagnose_analysis(messages, !no_system_prompt, always_ask).await,
    }
}
