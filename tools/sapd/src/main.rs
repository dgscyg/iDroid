// SPDX-License-Identifier: MIT
//! sapd: the App Store's action signature, made on the phone.
//!
//! The phone binary: listens on `127.0.0.1:8099` and signs the AMS Mescal
//! requests the store daemons send, so the storefront/catalog/Today/Weather
//! chain can carry a real `X-Apple-ActionSignature`.
//!
//! Nothing to configure, nothing to run by hand: the service needs no assets, no
//! network and no first-run initialisation, so the boot job starts it and it
//! signs. Subcommands exist for checking the chain and for writing a shell file
//! — they are not part of a normal boot.
//!
//!   sapd [serve]                 the HTTP service (default)
//!   sapd sign HEX                one signature, printed as hex
//!   sapd pure selftest           the chain's own selftest
//!   sapd pure sign HEX           sign without starting the service
//!   sapd pure capture SIG --out FILE
//!                                turn a 501-byte signature into a shell file
//!   sapd --help

use std::path::{Path, PathBuf};

use sapd::pure::PureSigner;
use sapd::service::Service;

const USAGE: &str = "usage: sapd [serve] | sapd sign HEX | sapd pure selftest | sapd pure sign HEX | \
                     sapd pure capture SIG [--out FILE] | sapd --help";

/// The sapd-home override: `$SAPD_HOME`, or the binary's sibling `sapd-home`.
/// Not needed for signing — it is where a shell file shipped next to the binary
/// is found.
fn home_override() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("SAPD_HOME") {
        if !h.is_empty() {
            return Some(PathBuf::from(h));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let home = exe.parent()?.join("sapd-home");
        if home.is_dir() {
            return Some(home);
        }
    }
    None
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("serve") => serve(),
        Some("sign") => {
            let Some(hex) = args.get(1) else {
                eprintln!("sapd sign needs a payload in hex (e.g. `sapd sign 41`)\n{USAGE}");
                std::process::exit(2);
            };
            let Some(payload) = decode_hex(hex) else {
                eprintln!("sapd: payload {hex:?} is not hex");
                std::process::exit(2);
            };
            let mut signer = match sapd::signer::Signer::new(home_override()) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("sapd: {e:#}");
                    std::process::exit(1);
                }
            };
            match signer.sign(&payload) {
                Ok(sig) => println!("{}", encode_hex(&sig)),
                Err(e) => {
                    eprintln!("sapd: {e:#}");
                    std::process::exit(1);
                }
            }
            signer.close();
        }
        Some("pure") => pure(&args[1..]),
        Some("--help" | "-h") => println!("{USAGE}"),
        Some(other) => {
            eprintln!("sapd: unknown command {other}\n{USAGE}");
            std::process::exit(2);
        }
    }
}

fn serve() {
    let service = Service::new(home_override());
    if let Err(e) = service.serve() {
        eprintln!("sapd: {e:#}");
        std::process::exit(1);
    }
}

/// `sapd pure selftest | sign HEX | capture SIG [--out FILE]`
fn pure(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("selftest") => std::process::exit(sapd::pure::selftest()),
        Some("sign") => {
            let Some(hex) = args.get(1) else {
                eprintln!("sapd pure sign needs a payload in hex (e.g. `sapd pure sign 41`)\n{USAGE}");
                std::process::exit(2);
            };
            let Some(payload) = decode_hex(hex) else {
                eprintln!("sapd: payload {hex:?} is not hex");
                std::process::exit(2);
            };
            let signer = template_from_env_or_state();
            let out = signer.sign(&payload);
            println!("{}", encode_hex(&out.signature));
            eprintln!(
                "sapd: payload {} bytes, digest at sig[17..33), verified band 0..={}{}",
                out.payload_len,
                sapd::pure::VERIFIED_MAX_PAYLOAD,
                if out.verified { "" } else { " (OUTSIDE the validated range)" }
            );
        }
        Some("capture") => capture(&args[1..]),
        Some(other) => {
            eprintln!("sapd: unknown pure command {other:?}\n{USAGE}");
            std::process::exit(2);
        }
        None => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

/// `sapd pure capture SIG [--out FILE]`: read a 501-byte signature (hex, or a
/// file of 501 raw bytes / hex), keep its 485 constant bytes and 17-byte
/// fingerprint, zero `sig[17..33)`, and write the shell the chain assembles
/// onto.
fn capture(args: &[String]) {
    let Some(source) = args.first() else {
        eprintln!("sapd pure capture needs a 501-byte signature (hex or file)\n{USAGE}");
        std::process::exit(2);
    };
    let mut out_path: Option<PathBuf> = None;
    if let Some(flag) = args.iter().position(|a| a == "--out") {
        match args.get(flag + 1) {
            Some(p) => out_path = Some(PathBuf::from(p)),
            None => {
                eprintln!("sapd: --out needs a path\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let signer = match capture_shell(source) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sapd: {e:#}");
            std::process::exit(1);
        }
    };
    let target = out_path.unwrap_or_else(|| sapd::signer::state_shell_path(None));
    match sapd::signer::write_shell(&target, signer.shell()) {
        Ok(()) => {
            println!("{}", target.display());
            eprintln!("sapd: `sapd serve` picks this shell up on its next start");
        }
        Err(e) => {
            eprintln!("sapd: {e:#}");
            std::process::exit(1);
        }
    }
}

/// A signature given as hex text, or as a path to 501 raw bytes / a hex file.
fn capture_shell(source: &str) -> sapd::Result<PureSigner> {
    let path = Path::new(source);
    if path.is_file() {
        return PureSigner::from_path(path);
    }
    if !source.is_empty() && source.bytes().all(|b| b.is_ascii_hexdigit() || b.is_ascii_whitespace()) {
        return PureSigner::from_hex(source);
    }
    Err(anyhow::anyhow!("{source:?} is neither an existing file nor hex"))
}

fn template_from_env_or_state() -> PureSigner {
    if let Some(path) = std::env::var_os("SAPD_PURE_TEMPLATE") {
        if !path.is_empty() {
            let path = PathBuf::from(path);
            return PureSigner::from_path(&path).unwrap_or_else(|e| {
                eprintln!("sapd: {e:#}");
                std::process::exit(1);
            });
        }
    }
    let path = sapd::signer::state_shell_path(home_override().as_deref());
    if path.is_file() {
        return PureSigner::from_path(&path).unwrap_or_else(|e| {
            eprintln!("sapd: {e:#}");
            std::process::exit(1);
        });
    }
    PureSigner::compiled()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 2);
    let mut hi: Option<u8> = None;
    for c in text.bytes() {
        if c.is_ascii_whitespace() {
            continue;
        }
        let v = (c as char).to_digit(16)? as u8;
        match hi.take() {
            Some(h) => out.push(h << 4 | v),
            None => hi = Some(v),
        }
    }
    if hi.is_some() {
        return None;
    }
    Some(out)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}
