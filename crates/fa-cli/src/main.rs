//! Admin tool: setup keys, backup and restore, and plugin validate, test
//! and install.
//!
//! Output meant for the admin goes to standard output; prompts go to
//! standard error, so the recovery sheet can be piped to a printer.

mod admin;
mod archive;
mod backup;
mod fsutil;
mod keyfile;
mod owner;
mod plugin;
mod restore;
mod retention;
mod sheet;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use owner::Owner;

#[derive(Parser)]
#[command(name = "fa-cli", version, about = "Family Assistant admin tool")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// First-time setup: creates the master key file and the backup key pair,
    /// and prints the recovery sheet. Nothing is written until the admin
    /// confirms the sheet is stored.
    Setup {
        /// Where to create the master key file. Must not exist.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
        /// Owner of the key file, as UID:GID (the user the server runs as).
        #[arg(long, env = "FA_OWNER")]
        owner: Option<Owner>,
        /// Skip the confirmation prompt: the sheet has been stored.
        #[arg(long)]
        sheet_stored: bool,
    },
    /// Writes one encrypted backup to the backup folder and prunes old ones
    /// (keeps 7 daily, 4 weekly, 12 monthly).
    Backup {
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The backup folder.
        #[arg(long, env = "FA_BACKUP_DIR")]
        to: PathBuf,
        /// Backup public key (`age1pq1...`), printed at setup.
        #[arg(long, env = "FA_BACKUP_RECIPIENT", hide_env_values = true)]
        recipient: String,
        /// A configuration file to include, such as deploy/.env. Repeatable.
        #[arg(
            long = "config",
            value_name = "FILE",
            env = "FA_BACKUP_CONFIG",
            value_delimiter = ','
        )]
        config: Vec<PathBuf>,
        /// Keep every backup in the folder.
        #[arg(long)]
        no_prune: bool,
    },
    /// Rebuilds a data folder from a backup. Asks for the backup secret key
    /// from the recovery sheet unless --identity-file is given.
    Restore {
        /// The backup file.
        #[arg(long)]
        from: PathBuf,
        /// Data folder to restore into. Must be empty or missing.
        #[arg(long, env = "FA_DATA_DIR")]
        data_dir: PathBuf,
        /// Folder to restore configuration files into, such as deploy/.
        /// Existing files there are never replaced.
        #[arg(long, env = "FA_CONFIG_DIR")]
        config_dir: Option<PathBuf>,
        /// Master key file: when given, the restored database is opened and
        /// every encrypted value checked with it.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: Option<PathBuf>,
        /// File holding the backup secret key, instead of typing it.
        #[arg(long)]
        identity_file: Option<PathBuf>,
        /// Owner of the restored data, as UID:GID (the user the server runs as).
        #[arg(long, env = "FA_OWNER")]
        owner: Option<Owner>,
    },
    /// Master key and backup key tasks.
    #[command(subcommand)]
    Key(KeyCommand),
    /// Plugin tasks: validate, test and install a plugin folder.
    #[command(subcommand)]
    Plugin(PluginCommand),
    /// Family admin tasks, run from the server's console.
    #[command(subcommand)]
    Admin(AdminCommand),
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Makes the member with this email an admin, adding them if they are not
    /// a member yet. For when every admin is locked out. They then sign in
    /// with Google as usual.
    Grant {
        /// The Google account email.
        email: String,
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The master key file.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
    },
}

#[derive(Subcommand)]
enum PluginCommand {
    /// Checks the manifest and code, renders every view and the summary
    /// against the schemas, and checks scenario and asset files.
    Validate {
        /// Plugin folder (source or version folder).
        dir: PathBuf,
        /// The component, if not `plugin.wasm` in the folder or the
        /// workspace's release build.
        #[arg(long)]
        wasm: Option<PathBuf>,
    },
    /// Runs the scenario files in `<dir>/tests/` against an in-memory host.
    Test {
        /// Plugin folder.
        dir: PathBuf,
        /// The component (see `validate`).
        #[arg(long)]
        wasm: Option<PathBuf>,
    },
    /// Validates, then copies the version into
    /// `<data-dir>/plugins/<id>/<version>/`, where the running server picks it
    /// up (an admin approves new permissions in Settings).
    Install {
        /// Plugin folder.
        dir: PathBuf,
        /// The component (see `validate`).
        #[arg(long)]
        wasm: Option<PathBuf>,
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum KeyCommand {
    /// Re-creates the master key file from the recovery sheet.
    Restore {
        /// Where to create the master key file. Must not exist.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
        /// Owner of the key file, as UID:GID.
        #[arg(long, env = "FA_OWNER")]
        owner: Option<Owner>,
    },
    /// Prints the backup public key for the backup secret key on the sheet.
    Recipient,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cli.command)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn prompt(text: &str) {
    eprintln!("{text}");
    let _ = std::io::stderr().flush();
}

async fn run(command: Command) -> Result<()> {
    match command {
        Command::Setup {
            key_file,
            owner,
            sheet_stored,
        } => setup(&key_file, owner, sheet_stored),
        Command::Backup {
            data_dir,
            to,
            recipient,
            config,
            no_prune,
        } => {
            let recipient: age::pq::Recipient = recipient.trim().parse().map_err(|e| {
                anyhow::anyhow!("FA_BACKUP_RECIPIENT is not a backup public key: {e}")
            })?;
            let report = backup::run(&backup::Request {
                data_dir: &data_dir,
                backup_dir: &to,
                recipient: &recipient,
                config: &config,
                prune: !no_prune,
                now: chrono::Utc::now(),
            })
            .await?;
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
            println!(
                "backup written: {} ({} bytes)",
                report.path.display(),
                report.bytes
            );
            for path in &report.pruned {
                println!("pruned: {}", path.display());
            }
            Ok(())
        }
        Command::Restore {
            from,
            data_dir,
            config_dir,
            key_file,
            identity_file,
            owner,
        } => {
            let identity = match identity_file {
                Some(path) => {
                    let file = std::fs::File::open(&path)
                        .with_context(|| format!("opening {}", path.display()))?;
                    sheet::read_identity(&mut std::io::BufReader::new(file), |_| {})?
                }
                None => sheet::read_identity(&mut std::io::stdin().lock(), prompt)?,
            };
            let report = restore::run(
                &restore::Request {
                    from: &from,
                    data_dir: &data_dir,
                    config_dir: config_dir.as_deref(),
                    key_file: key_file.as_deref(),
                    owner,
                },
                &identity,
            )
            .await?;
            print_restore(&report, &data_dir);
            Ok(())
        }
        Command::Key(KeyCommand::Restore { key_file, owner }) => {
            if key_file.exists() {
                bail!(
                    "{} already exists; it is never replaced",
                    key_file.display()
                );
            }
            let key = sheet::read_master_key(&mut std::io::stdin().lock(), prompt)?;
            keyfile::write_new(&key_file, &key, owner)?;
            println!(
                "master key written to {} (check {})",
                key_file.display(),
                sheet::check_code(&key)
            );
            Ok(())
        }
        Command::Key(KeyCommand::Recipient) => {
            let identity = sheet::read_identity(&mut std::io::stdin().lock(), prompt)?;
            println!("FA_BACKUP_RECIPIENT={}", identity.to_public());
            Ok(())
        }
        Command::Plugin(command) => run_plugin(command).await,
        Command::Admin(AdminCommand::Grant {
            email,
            data_dir,
            key_file,
        }) => {
            match admin::run(&data_dir, &key_file, &email).await? {
                admin::Outcome::Created(id) => println!("added {email} as an admin ({id})"),
                admin::Outcome::Promoted(id) => println!("{email} is now an admin ({id})"),
                admin::Outcome::AlreadyAdmin(id) => println!("{email} is already an admin ({id})"),
            }
            Ok(())
        }
    }
}

fn print_findings(findings: &plugin::Findings) {
    for note in &findings.notes {
        println!("  {note}");
    }
    for error in &findings.errors {
        println!("  error: {error}");
    }
}

async fn run_plugin(command: PluginCommand) -> Result<()> {
    match command {
        PluginCommand::Validate { dir, wasm } => {
            let wasm = plugin::find_wasm(&dir, wasm.as_deref())?;
            let findings = plugin::validate_dir(&dir, &wasm).await?;
            print_findings(&findings);
            if !findings.errors.is_empty() {
                bail!("{} problem(s) found", findings.errors.len());
            }
            println!("valid");
            Ok(())
        }
        PluginCommand::Test { dir, wasm } => {
            let wasm = plugin::find_wasm(&dir, wasm.as_deref())?;
            let results = plugin::test_dir(&dir, &wasm).await?;
            let failed = results.iter().filter(|r| !r.failures.is_empty()).count();
            for r in &results {
                let file = r
                    .file
                    .file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default();
                if r.failures.is_empty() {
                    println!("ok    {file}: {}", r.name);
                } else {
                    println!("FAIL  {file}: {}", r.name);
                    for f in &r.failures {
                        println!("      {}", f.replace('\n', "\n      "));
                    }
                }
            }
            if failed > 0 {
                bail!("{failed} of {} scenario(s) failed", results.len());
            }
            println!("{} scenario(s) passed", results.len());
            Ok(())
        }
        PluginCommand::Install {
            dir,
            wasm,
            data_dir,
        } => {
            let wasm = plugin::find_wasm(&dir, wasm.as_deref())?;
            let (target, findings) = plugin::install_dir(&dir, &wasm, &data_dir).await?;
            print_findings(&findings);
            if !findings.errors.is_empty() {
                bail!("not installed: {} problem(s) found", findings.errors.len());
            }
            println!("installed into {}", target.display());
            println!("the server picks it up within a minute; approve new permissions in Settings");
            Ok(())
        }
    }
}

fn setup(key_file: &Path, owner: Option<Owner>, sheet_stored: bool) -> Result<()> {
    if key_file.exists() {
        bail!(
            "{} already exists; setup has been done. It is never replaced",
            key_file.display()
        );
    }
    let key = fa_store::MasterKey::generate()?;
    let identity = age::pq::Identity::generate();
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();

    let mut out = std::io::stdout().lock();
    out.write_all(sheet::render(&key, &identity, &today).as_bytes())?;
    out.flush()?;
    drop(out);

    if !sheet_stored {
        prompt(
            "\nPrint or write down the sheet above and put it somewhere safe.\n\
             Type \"stored\" once it is, or anything else to stop without writing anything:",
        );
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        if !answer.trim().eq_ignore_ascii_case("stored") {
            bail!("stopped: nothing was written. Run setup again to get a new sheet");
        }
    }

    keyfile::write_new(key_file, &key, owner)?;
    println!("\nmaster key written to {}", key_file.display());
    println!(
        "Add this line to deploy/.env. It is the backup public key: it can lock\n\
         backups but not open them.\n"
    );
    println!("FA_BACKUP_RECIPIENT={}", identity.to_public());
    Ok(())
}

fn print_restore(report: &restore::Report, data_dir: &Path) {
    let m = &report.manifest;
    println!(
        "restored backup of {} (fa {}) into {}: {} files",
        m.created_at,
        m.fa_version,
        data_dir.display(),
        report.data_files
    );
    for path in &report.config_written {
        println!("configuration restored: {}", path.display());
    }
    for name in &report.config_skipped {
        println!("configuration not restored (no --config-dir): {name}");
    }
    for path in &report.config_kept {
        println!(
            "configuration not restored: {} exists and was kept",
            path.display()
        );
    }
    match (report.members, report.secrets_checked) {
        (Some(members), Some(secrets)) => println!(
            "database opened with the master key: {members} members, {secrets} encrypted values checked"
        ),
        _ => println!(
            "database check passed; give --key-file to also check the master key against it"
        ),
    }
}
