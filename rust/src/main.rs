// SPDX-License-Identifier: GPL-3.0-or-later
#[path = "../../engine/native/rust/src/boundaries.rs"]
mod boundaries;
mod bus;
mod control;
mod decoder;
#[path = "../../engine/native/rust/src/embedded.rs"]
mod embedded;
#[path = "../../engine/native/rust/src/keys.rs"]
mod keys;
mod model_ffi;
mod process;
mod protocol;
mod store;
mod ui;

pub use bus::{apply_settings, open_settings, panel_action};
use serde_json::{json, Value};
use std::{fs, os::unix::process::CommandExt, process::Command};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn run(args: process::Args) -> Result<()> {
    let rest = &args.rest;
    let value = match args.command.as_str() {
        "--version" | "version" => {
            println!("server-ime {} (Rust)", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "--help" | "help" | "-h" => {
            println!(
                "server-ime [--config FILE] [--data-dir DIR] [--state-dir DIR] COMMAND
  start | run [--managed-ibus]       Start the native product
  stop | status | settings          Manage the active service
  exec -- COMMAND [ARGS...]         Launch an application on its bus
  config get | apply FILE | reset   Apply settings live
  capabilities | learning-status | reload-lexicon
  lexicon init | status | verify | repair | words | phrase | import | export
  lexicon learning | learn | backup | backups | native | eval | engine-probe
  engine [--help]                   JSON Lines conversion service
  decode TEXT                       Convert one composition offline"
            );
            return Ok(());
        }
        "capabilities" => store::capabilities(),
        "lexicon" => store::lexicon_cli(&args.data, rest)?,
        "engine" => return protocol::run(&args.home, rest),
        "decode" => {
            let raw = rest.first().ok_or("Missing input")?;
            if raw.chars().count() > 128 || raw.chars().any(char::is_control) {
                return Err("Invalid composition".into());
            }
            let settings = store::load_settings(&args.config)?;
            let mut decoder = decoder::Decoder::new(&args.home)?;
            let rows = decoder.decode(raw, &settings);
            json!({"candidates":rows.iter().map(|r|json!({"text":r.text,"end":r.end})).collect::<Vec<_>>()})
        }
        "start" => args.start()?,
        "run" => return args.run(),
        "_service" => return bus::run(&args),
        "stop" | "status" => args.status(args.command == "stop")?,
        "exec" => {
            args.environment()?;
            let cmd = if rest.first().is_some_and(|s| s == "--") {
                &rest[1..]
            } else {
                &rest[..]
            };
            let name = cmd.first().ok_or("Missing program")?;
            return Err(Command::new(name).args(&cmd[1..]).exec().into());
        }
        "settings" | "learning-status" | "reload-lexicon" | "config" => {
            let mut req = json!({"op":args.command});
            if args.command == "config" {
                let op = rest.first().ok_or("Expected get, apply FILE or reset")?;
                if !matches!(op.as_str(), "get" | "apply" | "reset") {
                    return Err("Invalid config command".into());
                }
                req["op"] = json!(op);
                if op == "apply" {
                    let file = rest.get(1).ok_or("Missing configuration file")?;
                    if fs::metadata(file)?.len() > 65536 {
                        return Err("Config too large".into());
                    }
                    req["settings"] = serde_json::from_slice::<Value>(&fs::read(file)?)?;
                }
            }
            args.environment()?;
            bus::request(req)?
        }
        _ => return Err("Unknown command, see --help".into()),
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
fn main() {
    unsafe {
        libc::umask(0o077);
    }
    if let Err(err) = process::Args::parse().and_then(run) {
        eprintln!("server-ime: {err}");
        std::process::exit(1)
    }
}
