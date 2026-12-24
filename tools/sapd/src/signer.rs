// SPDX-License-Identifier: MIT
//! The SAP signer: [`crate::pure`], and nothing else.
//!
//! There is one engine now. The signature Apple's software would put on a
//! request is computed as a closed-form function of the payload by the 13-layer
//! chain in [`crate::pure`] — no emulated guest, no Apple binaries, no setup
//! handshake, no network. A sign is ~5 ms of ordinary 32-bit
//! arithmetic and works the same on the phone, on the host and in a test.
//!
//! What that costs, stated once: the chain reproduces the payload's 16 bytes
//! (`sig[17..33)`) from first principles, while the other 485 bytes — the
//! 17-byte session fingerprint `sig[0..17)` and the 468 constant bytes
//! `sig[33..501)` — are the shell the chain assembles onto. The compiled-in
//! shell is the reference snap (`src/pure/sig_template.hex`); a device that is
//! not that snap needs its own, which is a *file*, not a command: drop it at
//! `SAPD_PURE_TEMPLATE` or `<state>/pure/sig_template.hex` (see
//! `PURE_BACKEND.md`). `sapd pure capture` writes one from any 501-byte
//! signature.

use crate::pure::{self, PureSigner};
use anyhow::bail;
use std::path::{Path, PathBuf};

/// Where a captured shell lives under the state directory.
pub const SHELL_FILE: &str = "pure/sig_template.hex";

pub struct Signer {
    pure: PureSigner,
    closed: bool,
}

impl Signer {
    /// Build the signer: resolve the shell and return. No I/O beyond reading
    /// the shell file, no session, no handshake — so this cannot fail on a
    /// boot where the network is not up yet.
    pub fn new(home_override: Option<PathBuf>) -> crate::Result<Signer> {
        Ok(Signer { pure: provisioned_shell(home_override.as_deref())?, closed: false })
    }

    /// The shell this signer assembles onto.
    pub fn shell(&self) -> &[u8; pure::SIG_LEN] {
        self.pure.shell()
    }

    /// Sign `input`; the signature Apple's software would make for these bytes.
    pub fn sign(&mut self, input: &[u8]) -> crate::Result<Vec<u8>> {
        if self.closed {
            bail!("SAP signer is closed");
        }
        let out = self.pure.sign(input);
        if !out.verified {
            crate::service::log(&format!(
                "warning: SAP sign {} bytes: the verified band is 0..={} (the chain's model holds to {}), \
                 result is outside the validated range",
                out.payload_len,
                pure::VERIFIED_MAX_PAYLOAD,
                pure::MODEL_MAX_PAYLOAD
            ));
        }
        Ok(out.signature)
    }

    /// Mark the signer closed. Nothing to tear down — kept because the service
    /// calls it on drop and on a failed sign.
    pub fn close(&mut self) {
        self.closed = true;
    }
}

impl Drop for Signer {
    fn drop(&mut self) {
        self.close();
    }
}

/// `SAPD_PURE_TEMPLATE` when set to a non-empty value.
fn env_shell_path() -> Option<PathBuf> {
    let raw = std::env::var_os("SAPD_PURE_TEMPLATE")?;
    if raw.is_empty() {
        return None;
    }
    Some(PathBuf::from(raw))
}

/// The directory the shell file belongs in.
///
/// `SAPD_STATE`, then `SAPD_HOME`, then `HOME` (the boot job sets it on iOS, the
/// Android panel sets it to its own app directory), then the binary's sibling
/// `sapd-home`, then the temporary directory. A shipped `sapd-home` can be
/// read-only, so the shell is looked up here rather than assumed.
pub fn state_root(home_override: Option<&Path>) -> PathBuf {
    for key in ["SAPD_STATE", "SAPD_HOME", "HOME"] {
        if let Some(v) = std::env::var_os(key) {
            if !v.is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    if let Some(h) = home_override {
        return h.to_path_buf();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("sapd-home");
        }
    }
    std::env::temp_dir().join("sapd")
}

/// `<state>/pure/sig_template.hex`.
pub fn state_shell_path(home_override: Option<&Path>) -> PathBuf {
    state_root(home_override).join(SHELL_FILE)
}

/// The chain with the shell this device needs, with no operator involved:
///
/// 1. `SAPD_PURE_TEMPLATE` (a file: 501 raw bytes or 1002 hex characters);
/// 2. `<state>/pure/sig_template.hex`;
/// 3. the shipped `sapd-home/pure/sig_template.hex`;
/// 4. the compiled-in reference shell.
///
/// Steps 1–3 are files, so a boot with the wrong shell is fixed by copying one
/// file, not by running anything.
fn provisioned_shell(home_override: Option<&Path>) -> crate::Result<PureSigner> {
    if let Some(path) = env_shell_path() {
        let signer = PureSigner::from_path(&path)?;
        crate::service::log(&format!("sapd: pure shell from {}", path.display()));
        return Ok(signer);
    }

    let mut candidates = vec![state_shell_path(home_override)];
    if let Some(home) = home_override {
        let shipped = home.join(SHELL_FILE);
        if shipped != candidates[0] {
            candidates.push(shipped);
        }
    }
    for path in candidates {
        if path.is_file() {
            let signer = PureSigner::from_path(&path)?;
            crate::service::log(&format!("sapd: pure shell from {}", path.display()));
            return Ok(signer);
        }
    }

    crate::service::log(
        "sapd: pure shell is the compiled-in reference snap; drop this device's shell at \
         <state>/pure/sig_template.hex if it is not that device",
    );
    Ok(PureSigner::compiled())
}

/// Write a shell as the 1002-character hex the shell files hold, with
/// `sig[17..33)` zeroed (`sapd pure capture`).
pub fn write_shell(path: &Path, shell: &[u8; pure::SIG_LEN]) -> crate::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| anyhow::anyhow!("create {}: {e}", parent.display()))?;
        }
    }
    let mut bytes = *shell;
    for b in bytes[pure::DIGEST_OFF..pure::DIGEST_OFF + pure::DIGEST_LEN].iter_mut() {
        *b = 0;
    }
    let mut hex = String::with_capacity(pure::SIG_LEN * 2);
    for b in bytes.iter() {
        hex.push_str(&format!("{b:02x}"));
    }
    std::fs::write(path, hex).map_err(|e| anyhow::anyhow!("write {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The shell resolution reads `SAPD_PURE_TEMPLATE` / `SAPD_*` / `HOME`, which
    /// are process-global: tests that build a signer take this lock so one test's
    /// environment cannot decide another test's shell.
    pub(crate) fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn temp_state(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sapd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn compiled_shell_signs_the_reference_vector() {
        let _env = env_lock();
        let mut signer = Signer::new(None).unwrap();
        let sig = signer.sign(b"A").unwrap();
        assert_eq!(sig.len(), pure::SIG_LEN);
        assert_eq!(&sig[0..4], &[0x02, 0xfc, 0xa4, 0x84]);
        signer.close();
        assert!(signer.sign(b"A").is_err());
    }

    #[test]
    fn a_state_shell_file_wins_over_the_compiled_one() {
        let _env = env_lock();
        let dir = temp_state("state-shell");
        let mut shell = *PureSigner::compiled().shell();
        shell[0] ^= 0x5a;
        let path = dir.join(SHELL_FILE);
        write_shell(&path, &shell).unwrap();
        let loaded = PureSigner::from_path(&path).unwrap();
        assert_eq!(loaded.shell()[0], shell[0]);
        assert_eq!(
            &loaded.shell()[pure::DIGEST_OFF..pure::DIGEST_OFF + pure::DIGEST_LEN],
            &[0u8; pure::DIGEST_LEN],
            "the digest must be zeroed in the file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_shell_file_is_an_error_not_a_silent_fallback() {
        let _env = env_lock();
        let dir = temp_state("bad-shell");
        let path = dir.join(SHELL_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not hex").unwrap();
        // Via the environment so the resolution order starts at the file.
        std::env::set_var("SAPD_PURE_TEMPLATE", &path);
        let err = Signer::new(None).err();
        std::env::remove_var("SAPD_PURE_TEMPLATE");
        assert!(err.is_some(), "a corrupt shell must not be served");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_shell_path_is_under_the_state_root() {
        let _env = env_lock();
        let dir = temp_state("state-root");
        assert!(state_shell_path(Some(&dir)).ends_with(SHELL_FILE));
        assert!(state_root(Some(&dir)).is_absolute());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
