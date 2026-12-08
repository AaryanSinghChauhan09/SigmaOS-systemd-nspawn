#![forbid(unsafe_code)]
//! SigmaOS-systemd-nspawn — container config CLI.
//!
//! Commands:
//!   parse <file>          parse .nspawn file
//!   resolve <machine>     merged config + rootfs for a machine
//!   argv <machine>        systemd-nspawn argv (dry-run)
//!   list                  machines under /var/lib/machines + .nspawn files
//!   validate <file>       warn on unknown sections/keys
//!
//! Env: SIGMAOS_NSPAWN_DIRS, SIGMAOS_MACHINES_DIR.

use std::path::Path;
use std::process::ExitCode;

use systemd_nspawn::{
    container_rootfs, default_nspawn_dirs, load_nspawn_config, nspawn_argv, parse_nspawn,
    resolve_container, validate_config,
};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-systemd-nspawn: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: sigmaos-systemd-nspawn <parse|resolve|argv|list|validate> ...");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "parse" => {
            let Some(f) = args.get(1) else { return usage() };
            match std::fs::read_to_string(f) {
                Ok(text) => {
                    let cfg = parse_nspawn(&text);
                    for sec in &cfg.sections {
                        println!("[{sec}]");
                        if let Some(keys) = cfg.entries.get(sec) {
                            for (k, vals) in keys {
                                println!("  {k} = {}", vals.join(" | "));
                            }
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "resolve" => {
            let Some(m) = args.get(1) else { return usage() };
            let spec = resolve_container(m);
            println!("name: {}", spec.name);
            println!(
                "rootfs: {}",
                spec.rootfs
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "(none)".into())
            );
            println!("boot: {:?}", spec.boot_kernel);
            println!("params: {:?}", spec.kernel_params);
            println!("private_network: {}", spec.private_network);
            println!("interface: {:?}", spec.interface);
            println!("sections: {:?}", spec.config.sections);
            ExitCode::SUCCESS
        }
        "argv" => {
            let Some(m) = args.get(1) else { return usage() };
            let spec = resolve_container(m);
            println!("{}", nspawn_argv(&spec).join(" "));
            ExitCode::SUCCESS
        }
        "list" => {
            // Machines: dirs under /var/lib/machines.
            let machines = Path::new("/var/lib/machines");
            if let Ok(rd) = std::fs::read_dir(machines) {
                for e in rd.flatten() {
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        println!("machine\t{}", e.file_name().to_string_lossy());
                    }
                }
            }
            // .nspawn files.
            for dir in default_nspawn_dirs() {
                if let Ok(rd) = std::fs::read_dir(&dir) {
                    for e in rd.flatten() {
                        let n = e.file_name().to_string_lossy().to_string();
                        if n.ends_with(".nspawn") {
                            println!("nspawn\t{}", e.path().display());
                        }
                    }
                }
            }
            ExitCode::SUCCESS
        }
        "validate" => {
            let Some(f) = args.get(1) else { return usage() };
            match std::fs::read_to_string(f) {
                Ok(text) => {
                    let cfg = parse_nspawn(&text);
                    let warns = validate_config(&cfg);
                    if warns.is_empty() {
                        println!(
                            "ok: {} sections, {} keys",
                            cfg.sections.len(),
                            cfg.entries.values().map(|m| m.len()).sum::<usize>()
                        );
                    }
                    for w in warns {
                        println!("warning: {w}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "rootfs" => {
            let Some(m) = args.get(1) else { return usage() };
            match container_rootfs(m) {
                Some(p) => {
                    println!("{}", p.display());
                    ExitCode::SUCCESS
                }
                None => fail(format!("no rootfs for {m}")),
            }
        }
        "config" => {
            let Some(m) = args.get(1) else { return usage() };
            let cfg = load_nspawn_config(m);
            if cfg.sections.is_empty() {
                println!("(no .nspawn config for {m})");
            }
            for sec in &cfg.sections {
                println!("[{sec}]");
                if let Some(keys) = cfg.entries.get(sec) {
                    for (k, vals) in keys {
                        println!("  {k} = {}", vals.join(" | "));
                    }
                }
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
