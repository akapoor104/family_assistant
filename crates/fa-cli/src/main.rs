//! Admin tool: setup keys, backup and restore, and plugin validate, test
//! and install.
//!
//! Output meant for the admin goes to standard output; prompts go to
//! standard error, so the recovery sheet can be piped to a printer.

mod admin;
mod ai_check;
mod archive;
mod backup;
mod drive;
mod fsutil;
mod key_rotate;
mod keyfile;
mod member;
mod owner;
mod plugin;
mod plugin_list;
mod prune;
mod remote;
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

/// How to reach Google, for the Drive commands. The same `FA_GOOGLE_*`
/// settings the server reads.
#[derive(clap::Args)]
struct GoogleArgs {
    /// Google OAuth client id (the one used for sign-in).
    #[arg(long, env = "FA_GOOGLE_CLIENT_ID")]
    google_client_id: Option<String>,
    /// Google OAuth client secret.
    #[arg(long, env = "FA_GOOGLE_CLIENT_SECRET", hide_env_values = true)]
    google_client_secret: Option<String>,
    /// Token endpoint, for tests and proxies.
    #[arg(long, env = "FA_GOOGLE_TOKEN_URL", hide = true)]
    google_token_url: Option<String>,
    /// Google API base (Drive), for tests and proxies.
    #[arg(long, env = "FA_GOOGLE_API_URL", hide = true)]
    google_api_url: Option<String>,
}

impl GoogleArgs {
    fn settings(self) -> remote::Settings {
        remote::Settings {
            client_id: self.google_client_id.filter(|v| !v.is_empty()),
            client_secret: self.google_client_secret.filter(|v| !v.is_empty()),
            token_url: self.google_token_url.filter(|v| !v.is_empty()),
            api_url: self.google_api_url.filter(|v| !v.is_empty()),
        }
    }
}

/// The local backup succeeded but the copy to Google Drive did not. Exit
/// status 2 (1 is for everything else), so a cron mail can tell them apart.
#[derive(Debug)]
struct DriveFailed(String);

impl std::fmt::Display for DriveFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DriveFailed {}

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
        /// Keep every backup in the folder (and on Drive).
        #[arg(long)]
        no_prune: bool,
        /// Also copy the backup to the Google Drive folder the app created
        /// (an admin connects Drive in Settings, System). The local backup
        /// is kept if the copy fails; the exit status is then 2.
        #[arg(long, env = "FA_BACKUP_DRIVE")]
        drive: bool,
        /// Master key file, to read the Drive connection (with --drive).
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: Option<PathBuf>,
        #[command(flatten)]
        google: GoogleArgs,
    },
    /// Rebuilds a data folder from a backup. Asks for the backup secret key
    /// from the recovery sheet unless --identity-file is given.
    Restore {
        /// The backup file.
        #[arg(long, required_unless_present = "drive", conflicts_with = "drive")]
        from: Option<PathBuf>,
        /// Fetch the backup from Google Drive first (the newest, or the one
        /// named by --drive-name) into --backup-dir, then restore it. Needs
        /// --grant-data-dir and --key-file to find the Drive connection.
        #[arg(long)]
        drive: bool,
        /// Name of the Drive backup to fetch, such as
        /// fa-backup-20261206T020005Z.tar.gz.age. See `fa-cli drive list`.
        #[arg(long, requires = "drive")]
        drive_name: Option<String>,
        /// Where a Drive backup is downloaded to (kept afterwards).
        #[arg(long, env = "FA_BACKUP_DIR", requires = "drive")]
        backup_dir: Option<PathBuf>,
        /// The existing data folder whose database holds the Drive
        /// connection (the old, damaged or moved-aside one). After a total
        /// loss there is none: download the file from Drive in a browser and
        /// use --from.
        #[arg(long, requires = "drive")]
        grant_data_dir: Option<PathBuf>,
        #[command(flatten)]
        google: GoogleArgs,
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
    /// Backups on Google Drive.
    #[command(subcommand)]
    Drive(DriveCommand),
    /// Master key and backup key tasks.
    #[command(subcommand)]
    Key(KeyCommand),
    /// Plugin tasks: validate, test and install a plugin folder.
    #[command(subcommand)]
    Plugin(PluginCommand),
    /// AI setup checks.
    #[command(subcommand)]
    Ai(AiCommand),
    /// Family admin tasks, run from the server's console.
    #[command(subcommand)]
    Admin(AdminCommand),
    /// One member's data: export it or delete it.
    #[command(subcommand)]
    Member(MemberCommand),
    /// Deletes finished work older than 90 days (delivered events and jobs,
    /// read inbox items, expired sessions and codes) and audit entries older
    /// than two years. The server does this daily; this runs it now. Pending
    /// events, tasks, records and files are never touched.
    Prune {
        /// Only count what would be removed.
        #[arg(long)]
        dry_run: bool,
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The master key file.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
    },
}

#[derive(Subcommand)]
enum DriveCommand {
    /// Lists the backups in the Google Drive folder, oldest first.
    List {
        /// The server's data folder (its database holds the Drive connection).
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The master key file.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
        #[command(flatten)]
        google: GoogleArgs,
    },
}

#[derive(Subcommand)]
enum MemberCommand {
    /// Writes everything that belongs to one member (records, attachments,
    /// tasks, notifications, settings, notes) as a tar archive. The file is
    /// NOT encrypted and holds sensitive data: keep it private.
    Export {
        /// The member's id (`m_...`).
        member: String,
        /// The archive to create (mode 600). Must not exist.
        #[arg(long)]
        out: PathBuf,
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The master key file.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
        /// Owner of the archive, as UID:GID.
        #[arg(long, env = "FA_OWNER")]
        owner: Option<Owner>,
    },
    /// Permanently deletes one member and their data. Asks you to type the
    /// member's name. Household data and the audit log stay; backups still
    /// hold the data until they expire.
    Delete {
        /// The member's id (`m_...`).
        member: String,
        /// For scripts: repeat the member id instead of typing the name.
        #[arg(long, value_name = "MEMBER_ID")]
        confirm: Option<String>,
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The master key file.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
    },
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
    /// Lists installed plugins beside the image's bundled set: live and
    /// pending versions, family availability, and what to do next.
    /// Read-only.
    List {
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The master key file.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
        /// The bundle folder holding index.json (`/app/plugins` in the image).
        #[arg(long, env = "FA_PLUGIN_BUNDLE")]
        bundle: Option<PathBuf>,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum AiCommand {
    /// Whether each AI step the settings turn on is reachable, accepts its
    /// key and has its model. Only lists models: costs nothing, sends no
    /// family data. Reads the server's FA_* settings from the environment.
    Check,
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
    /// Replaces the MASTER key and re-encrypts everything sealed under it
    /// (sensitive records, secrets, attachments, sensitive task titles,
    /// inbox items, cached AI answers). Stop the server first. A backup is
    /// taken first. The old key file is kept as `<key file>.old`; replace
    /// section 1 of the recovery sheet with the new key (printed at the end)
    /// and take a new backup: backups made before the rotation need the OLD
    /// master key. If it is interrupted, run it again. The backup key pair
    /// (the age key in section 2 of the sheet, FA_BACKUP_RECIPIENT) is a
    /// different key and is not changed.
    Rotate {
        /// The master key file to replace.
        #[arg(long, env = "FA_MASTER_KEY_FILE")]
        key_file: PathBuf,
        /// The server's data folder.
        #[arg(long, env = "FA_DATA_DIR", default_value = "./data")]
        data_dir: PathBuf,
        /// The backup folder, for the backup taken first.
        #[arg(long = "to", env = "FA_BACKUP_DIR")]
        backup_dir: Option<PathBuf>,
        /// Backup public key (`age1pq1...`).
        #[arg(long, env = "FA_BACKUP_RECIPIENT", hide_env_values = true)]
        recipient: Option<String>,
        /// A configuration file to include in that backup. Repeatable.
        #[arg(
            long = "config",
            value_name = "FILE",
            env = "FA_BACKUP_CONFIG",
            value_delimiter = ','
        )]
        config: Vec<PathBuf>,
        /// Owner of the new key file and rewritten data, as UID:GID.
        #[arg(long, env = "FA_OWNER")]
        owner: Option<Owner>,
    },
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
            if e.is::<DriveFailed>() {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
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
            drive,
            key_file,
            google,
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
            if drive {
                let Some(key_file) = key_file else {
                    return Err(DriveFailed(
                        "the local backup is written, but --drive needs --key-file (FA_MASTER_KEY_FILE)"
                            .into(),
                    )
                    .into());
                };
                match remote::push(
                    &data_dir,
                    &key_file,
                    &google.settings(),
                    &report.path,
                    !no_prune,
                )
                .await
                {
                    Ok(pushed) => {
                        println!("copied to Google Drive: {}", pushed.uploaded);
                        for name in &pushed.pruned {
                            println!("pruned on Drive: {name}");
                        }
                        if let Some(warning) = &pushed.warning {
                            eprintln!("warning: {warning}");
                        }
                    }
                    Err(fail) => {
                        return Err(DriveFailed(format!(
                            "the local backup is written, but the copy to Google Drive failed: {fail}"
                        ))
                        .into());
                    }
                }
            }
            Ok(())
        }
        Command::Restore {
            from,
            drive: _,
            drive_name,
            backup_dir,
            grant_data_dir,
            google,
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
            let from = match from {
                Some(from) => from,
                None => {
                    let (Some(grant_dir), Some(key_file), Some(backup_dir)) =
                        (&grant_data_dir, &key_file, &backup_dir)
                    else {
                        bail!(
                            "--drive needs --grant-data-dir, --key-file and --backup-dir \
                             (FA_BACKUP_DIR)"
                        );
                    };
                    let store = remote::open_store(grant_dir, key_file).await?;
                    let fetched = async {
                        let drive = remote::Remote::open(&store, &google.settings()).await?;
                        drive.fetch(drive_name.as_deref(), backup_dir).await
                    }
                    .await;
                    store.close().await;
                    let path = fetched?;
                    println!("downloaded from Google Drive: {}", path.display());
                    path
                }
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
        Command::Drive(DriveCommand::List {
            data_dir,
            key_file,
            google,
        }) => {
            let store = remote::open_store(&data_dir, &key_file).await?;
            let listed = async {
                remote::Remote::open(&store, &google.settings())
                    .await?
                    .list()
                    .await
            }
            .await;
            store.close().await;
            let backups = listed?;
            if backups.is_empty() {
                println!("no backups in the Google Drive folder");
            }
            for b in &backups {
                let size = b
                    .file
                    .size
                    .map_or_else(String::new, |n| format!("  {n} bytes"));
                println!("{}{size}", b.file.name);
            }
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
        Command::Key(KeyCommand::Rotate {
            key_file,
            data_dir,
            backup_dir,
            recipient,
            config,
            owner,
        }) => {
            let recipient: Option<age::pq::Recipient> = recipient
                .filter(|r| !r.trim().is_empty())
                .map(|r| {
                    r.trim().parse().map_err(|e| {
                        anyhow::anyhow!("FA_BACKUP_RECIPIENT is not a backup public key: {e}")
                    })
                })
                .transpose()?;
            let report = key_rotate::run(&key_rotate::Request {
                data_dir: &data_dir,
                key_file: &key_file,
                backup_dir: backup_dir.as_deref(),
                recipient: recipient.as_ref(),
                config: &config,
                owner,
                now: chrono::Utc::now(),
            })
            .await?;
            print_rotation(&report, &key_file);
            Ok(())
        }
        Command::Prune {
            dry_run,
            data_dir,
            key_file,
        } => {
            let now = chrono::Utc::now().fixed_offset();
            let report = prune::run(&data_dir, &key_file, now, dry_run).await?;
            for line in prune::lines(&report, dry_run) {
                println!("{line}");
            }
            Ok(())
        }
        Command::Key(KeyCommand::Recipient) => {
            let identity = sheet::read_identity(&mut std::io::stdin().lock(), prompt)?;
            println!("FA_BACKUP_RECIPIENT={}", identity.to_public());
            Ok(())
        }
        Command::Plugin(command) => run_plugin(command).await,
        Command::Ai(AiCommand::Check) => {
            let findings = ai_check::run(|name| std::env::var(name).ok()).await?;
            for f in &findings {
                println!("{f}");
            }
            if ai_check::failed(&findings) {
                bail!("an AI step that is set up does not work (see the fail lines above)");
            }
            Ok(())
        }
        Command::Member(MemberCommand::Export {
            member,
            out,
            data_dir,
            key_file,
            owner,
        }) => member::run_export(&data_dir, &key_file, &member, &out, owner).await,
        Command::Member(MemberCommand::Delete {
            member,
            confirm,
            data_dir,
            key_file,
        }) => member::run_delete(&data_dir, &key_file, &member, confirm).await,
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
        PluginCommand::List {
            data_dir,
            key_file,
            bundle,
            json,
        } => {
            let rows = plugin_list::rows(&data_dir, &key_file, bundle.as_deref()).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                print!("{}", plugin_list::table(&rows));
            }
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

fn print_rotation(report: &key_rotate::Report, key_file: &Path) {
    if report.only_cleaned_up {
        println!("an earlier rotation had finished; the unfinished-rotation marker is cleared");
    } else {
        if let Some(path) = &report.backup {
            println!("backup taken first: {}", path.display());
        }
        println!(
            "re-encrypted {} of {} sealed values under the new master key",
            report.resealed, report.values
        );
        if report.missing_files > 0 {
            println!(
                "warning: {} attachment(s) are listed in the database but missing on disk",
                report.missing_files
            );
        }
    }
    println!("new master key file: {}", key_file.display());
    println!("old master key kept as: {}", report.old_key_file.display());
    println!();
    println!("What to do now:");
    println!("  1. Start the server.");
    println!("  2. Update the recovery sheet. Replace section 1 (MASTER KEY) with the text");
    println!("     below and destroy the old section 1. Section 2 (BACKUP SECRET KEY) is a");
    println!("     different key and does not change.");
    println!("  3. Take a new backup now (`fa-cli.sh backup`). Backups made before this");
    println!("     rotation can only be restored with the OLD master key: keep the old sheet");
    println!(
        "     section until they are gone, then delete {}.",
        report.old_key_file.display()
    );
    println!();
    print!("{}", *report.sheet_section);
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
