// SPDX-License-Identifier: MIT
//! sapd — the App Store's action signature, made on the phone.
//!
//! A small HTTP service around the SAP (Mescal) signing engine, so the App
//! Store / Weather storefront chain can put a real `X-Apple-ActionSignature` on
//! its requests.
//!
//! The engine is [`pure`]: the signature as a closed-form computation over the
//! payload — 13 layers of ordinary 32-bit arithmetic taken from
//! `docs/SAPD_ALGO_SPEC.md` (whiten → wbuf → seed → expand → fold → 40B → E_in →
//! E table → state16 → slots → window → digest → 501B). No emulator, no Mach-O
//! loader, no Apple binaries, no setup handshake, no network. The old emulated
//! engine (`machine`, `shims`, `machimage`, `assets`, `xar`, `cpio`, `httpc`,
//! `protocol`) is gone from the tree.
//!
//! Layout:
//! - [`pure`]: the chain, the shell (`assemble` / `assemble_with`), the
//!   reference vectors and the chain's own selftest;
//! - [`signer`]: `Signer` — resolve the shell, sign, done;
//! - [`service`]: the HTTP surface (`POST /sign`, `GET /healthz`) on
//!   `127.0.0.1:8099` only.
//!
//! What it signs is a signature, not a bypass: Apple's servers still decide what
//! a signature may buy.

pub mod pure;
pub mod service;
pub mod signer;

/// A result alias for the crate.
pub type Result<T> = std::result::Result<T, anyhow::Error>;
