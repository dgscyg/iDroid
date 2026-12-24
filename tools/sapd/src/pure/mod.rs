// SPDX-License-Identifier: MIT
//! The pure-formula SAP signer: the closed form of the SAP (`sign-sap-setup`)
//! signature — no emulator, no Apple binaries, no setup handshake, no network.
//!
//! This is the signature computed rather than emulated: the 87,184 W1
//! instructions (and the W2 slot / digest chain) folded into 13 layers of
//! ordinary 32-bit arithmetic, taken from `sapd-pure`
//! (`docs/SAPD_ALGO_SPEC.md`, §1–§20):
//!
//! ```text
//! payload → whiten → wbuf(64B) → seed (16× G) → expand (64× F) → fold (A..D)
//!         → 40B → E_in → E table → state16 → slots16 → digest → assemble(501B)
//! ```
//!
//! What it buys: signing costs ~5 ms of pure CPU instead of an emulated guest,
//! needs no `sapd-home` asset cache, no network and no Apple code in the tree, and
//! runs the same on the phone and on the host.
//!
//! Three boundaries, from `sapd-pure/STATUS.md`, that the caller must know:
//!
//! - **B1/B2 payload length.** `0..=33` bytes is the verified band (19 reference
//!   payloads, `41`/`42` byte-for-byte against the VM oracle). `34..=39` produces
//!   bytes but is not validated; `>= 40` re-whitens the salt slots and the chain's
//!   entry assumption no longer holds. [`PureSigner::sign`] signs any length and
//!   reports the band in [`SignOutcome::verified`].
//! - **B3 the 40-byte blob** is a mirror constant, not a fold output; it is inside
//!   the chain already, nothing to do at runtime.
//! - **B5 the shell.** 485 of the 501 bytes (`sig[0..17)` fingerprint and
//!   `sig[33..501)`) plus every table constant come from **one** device /
//!   CommerceKit snap. A second device or app version has to re-capture them:
//!   sign one payload with the VM backend and hand the 501 bytes to
//!   [`PureSigner::from_signature`] (CLI: `sapd pure capture`). The compiled-in
//!   shell is that reference snap.
//!
//! The ported sources are kept verbatim next to this file: [`algo`]
//! (`sapd-pure/src/algo/sapd_algo.rs`), [`w1_round`] (`w1_round.rs`), [`sign`]
//! (`sapd_sign.rs`), [`chain`] (`sapd_full.rs`). Only their module plumbing was
//! changed (`#[path]` module declarations dropped, `use super::…`), plus
//! [`sign::assemble_with`] so a caller-supplied shell can be spliced in.

pub mod algo;
pub mod chain;
pub mod sign;
pub mod w1_round;

#[cfg(test)]
mod vectors;

pub use sign::{DIGEST_LEN, DIGEST_OFF, SIG_LEN};

/// Highest payload length with reference vectors behind it.
pub const VERIFIED_MAX_PAYLOAD: usize = 33;

/// Length from which the chain's own model stops holding (salt slots get
/// re-whitened, the 64-byte window is no longer `G`'s input).
pub const MODEL_MAX_PAYLOAD: usize = 39;

use std::path::Path;

/// One signer: the chain plus the shell it assembles onto.
#[derive(Clone)]
pub struct PureSigner {
    shell: [u8; SIG_LEN],
}

/// What one signing call produced, and whether the input was inside the
/// verified band.
#[derive(Clone)]
pub struct SignOutcome {
    pub signature: Vec<u8>,
    pub payload_len: usize,
    pub verified: bool,
}

impl Default for PureSigner {
    fn default() -> Self {
        Self::compiled()
    }
}

impl PureSigner {
    /// The compiled-in shell: the reference snap's 485 constant bytes and
    /// 17-byte session fingerprint.
    pub fn compiled() -> Self {
        PureSigner { shell: sign::TEMPLATE }
    }

    /// Rebase the chain onto a captured session: any 501-byte signature the VM
    /// backend produced (`sig[17..33)` is ignored, it is the payload's digest).
    pub fn from_signature(signature: &[u8]) -> crate::Result<Self> {
        if signature.len() != SIG_LEN {
            return Err(anyhow::anyhow!(
                "SAP signature shell must be {SIG_LEN} bytes, got {}",
                signature.len()
            ));
        }
        let mut shell = [0u8; SIG_LEN];
        shell.copy_from_slice(signature);
        Ok(PureSigner { shell })
    }

    /// Parse a shell from hex (the `sapd_sign --selftest` / `data/sig_template.hex`
    /// shape: 1002 hex characters, whitespace ignored).
    pub fn from_hex(text: &str) -> crate::Result<Self> {
        let mut bytes = Vec::with_capacity(SIG_LEN);
        let mut hi: Option<u8> = None;
        for c in text.bytes() {
            if c.is_ascii_whitespace() {
                continue;
            }
            let v = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => return Err(anyhow::anyhow!("SAP shell hex has a non-hex character {:?}", c as char)),
            };
            match hi.take() {
                Some(h) => bytes.push((h << 4) | v),
                None => hi = Some(v),
            }
        }
        if hi.is_some() {
            return Err(anyhow::anyhow!("SAP shell hex has an odd number of digits"));
        }
        Self::from_signature(&bytes)
    }

    /// Read a shell from a file holding either 501 raw bytes or its hex form.
    pub fn from_path(path: &Path) -> crate::Result<Self> {
        let raw = std::fs::read(path)
            .map_err(|e| anyhow::anyhow!("read SAP shell {}: {e}", path.display()))?;
        if raw.len() == SIG_LEN {
            return Self::from_signature(&raw);
        }
        let text = String::from_utf8(raw)
            .map_err(|_| anyhow::anyhow!("{} is neither {SIG_LEN} raw bytes nor hex", path.display()))?;
        Self::from_hex(&text)
    }

    /// The shell this signer assembles onto.
    pub fn shell(&self) -> &[u8; SIG_LEN] {
        &self.shell
    }

    /// The shell as the 1002-character hex line `sapd pure capture` writes.
    pub fn shell_hex(&self) -> String {
        let mut out = String::with_capacity(SIG_LEN * 2);
        for b in self.shell.iter() {
            out.push_str(&format!("{b:02x}"));
        }
        out
    }

    /// Sign `payload`: the 501 bytes Apple's software would produce for it.
    /// Never fails; the input band is reported instead of enforced, because the
    /// VM backend signs any length too.
    pub fn sign(&self, payload: &[u8]) -> SignOutcome {
        let signature = chain::sign_with(payload, &self.shell).to_vec();
        SignOutcome { signature, payload_len: payload.len(), verified: payload.len() <= VERIFIED_MAX_PAYLOAD }
    }

    /// Sign and reject the bands the chain was never validated on (the shape the
    /// HTTP surface uses when it is told to be strict).
    pub fn sign_strict(&self, payload: &[u8]) -> crate::Result<Vec<u8>> {
        if payload.len() > MODEL_MAX_PAYLOAD {
            return Err(anyhow::anyhow!(
                "SAP payload is {} bytes; the pure chain is verified to {VERIFIED_MAX_PAYLOAD} \
                 and its model holds to {MODEL_MAX_PAYLOAD}",
                payload.len()
            ));
        }
        Ok(self.sign(payload).signature)
    }

    /// Does the shell's replica still agree with a signature the VM produced?
    /// Compares `sig[17..33)` only — the 485 shell bytes are identical by
    /// construction once [`from_signature`](Self::from_signature) was used.
    pub fn digest_matches(&self, payload: &[u8], reference: &[u8]) -> bool {
        if reference.len() != SIG_LEN {
            return false;
        }
        self.sign(payload).signature[DIGEST_OFF..DIGEST_OFF + DIGEST_LEN]
            == reference[DIGEST_OFF..DIGEST_OFF + DIGEST_LEN]
    }
}

/// The chain's own selftest: 19 payloads end to end, `41`/`42` against the
/// oracle. Returns a process exit code (`0` = OK).
pub fn selftest() -> i32 {
    chain::selftest()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(hex: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(hex.len() / 2);
        let bytes = hex.as_bytes();
        let mut i = 0;
        while i + 1 < bytes.len() {
            let hi = (bytes[i] as char).to_digit(16).unwrap() as u8;
            let lo = (bytes[i + 1] as char).to_digit(16).unwrap() as u8;
            out.push((hi << 4) | lo);
            i += 2;
        }
        out
    }

    #[test]
    fn chain_reproduces_every_reference_vector() {
        let signer = PureSigner::compiled();
        for (payload_hex, sig_hex) in vectors::VECTORS {
            let payload = decode(payload_hex);
            let want = decode(sig_hex);
            let got = signer.sign(&payload).signature;
            assert_eq!(got.len(), SIG_LEN, "payload {payload_hex}");
            assert_eq!(got, want, "payload {payload_hex} is not byte-identical");
        }
    }

    #[test]
    fn digest_round_trips_through_the_shell() {
        let signer = PureSigner::compiled();
        let sig = signer.sign(b"A").signature;
        let mut arr = [0u8; SIG_LEN];
        arr.copy_from_slice(&sig);
        let digest = sign::digest_of(&arr);
        assert_eq!(sign::assemble(&digest), arr);
    }

    #[test]
    fn rebasing_onto_a_captured_shell_keeps_the_const_bytes() {
        let reference = PureSigner::compiled();
        let mut captured = reference.sign(b"A").signature;
        // Pretend this came from another session: different fingerprint, junk digest.
        captured[0] ^= 0xff;
        captured[DIGEST_OFF] ^= 0xff;
        let rebased = PureSigner::from_signature(&captured).unwrap();
        let out = rebased.sign(b"A").signature;
        assert_eq!(&out[0..DIGEST_OFF], &captured[0..DIGEST_OFF]);
        assert_eq!(&out[DIGEST_OFF + DIGEST_LEN..], &captured[DIGEST_OFF + DIGEST_LEN..]);
        assert_eq!(
            &out[DIGEST_OFF..DIGEST_OFF + DIGEST_LEN],
            &reference.sign(b"A").signature[DIGEST_OFF..DIGEST_OFF + DIGEST_LEN],
            "digest must come from the payload, not the shell"
        );
    }

    #[test]
    fn hex_shell_round_trips() {
        let signer = PureSigner::compiled();
        let back = PureSigner::from_hex(&signer.shell_hex()).unwrap();
        assert_eq!(back.shell(), signer.shell());
        assert!(PureSigner::from_hex("abc").is_err());
        assert!(PureSigner::from_signature(&[0u8; 10]).is_err());
    }

    #[test]
    fn payload_band_is_reported_not_silently_trusted() {
        let signer = PureSigner::compiled();
        assert!(signer.sign(&[]).verified);
        assert!(signer.sign(&[0u8; VERIFIED_MAX_PAYLOAD]).verified);
        assert!(!signer.sign(&[0u8; VERIFIED_MAX_PAYLOAD + 1]).verified);
        assert!(signer.sign_strict(&[0u8; MODEL_MAX_PAYLOAD]).is_ok());
        assert!(signer.sign_strict(&[0u8; MODEL_MAX_PAYLOAD + 1]).is_err());
        assert_eq!(signer.sign(&[]).signature.len(), SIG_LEN);
        assert_eq!(signer.sign(&[]).signature, signer.sign(&[]).signature);
    }

    #[test]
    fn digest_comparison_accepts_the_reference_and_rejects_a_perturbed_one() {
        let signer = PureSigner::compiled();
        let want = signer.sign(b"\x41").signature;
        assert!(signer.digest_matches(b"\x41", &want));
        let mut wrong = want.clone();
        wrong[DIGEST_OFF] ^= 1;
        assert!(!signer.digest_matches(b"\x41", &wrong));
        assert!(!signer.digest_matches(b"\x41", &[0u8; 3]));
    }
}
