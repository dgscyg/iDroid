//! SAPD 501-byte signature shell — the last layer of `sign-sap-setup`.
//!
//! Input: a 16-byte digest.  Output: the 501-byte signature that the guest
//! writes at `0x4000000007c0`.
//!
//! Layout (measured, see `docs/SAPD_NATIVE_STRIP.md` §4, §12):
//!
//! ```text
//! sig[  0.. 17)  session fingerprint + 0x61                       (17 const)
//! sig[ 17.. 33)  digest[i] + 0x9f                                 (16 variable)
//! sig[ 33..405)  96-byte session blob + key material + padding    (372 const)
//! sig[405..501)  96-byte stack blob copied by the guest           (96 const)
//! ```
//!
//! 485 constant bytes come from `sapd-pure/data/sig_template.hex` (digest slot
//! zeroed).  `sig_vm_41.bin` and `sig_vm_42.bin` differ in exactly the 16 bytes
//! `17..33`; nothing else moves with the payload.
//!
//! The `encode()` step and the 16-way scatter belong to W2 *upstream* of this
//! file: they turn the 16 gathered stack slots into the pre-digest, and the
//! `+0x9f` below is what lands in the signature.  Both are implemented here so
//! the whole chain can be exercised, and `--selftest` reports which layer the
//! oracle actually pins (answer: `+0x9f` on the digest, 501/501; re-applying
//! `encode`+scatter to an already-formed digest is wrong, 0/16).
//!
//! Build (this file only — never `sapd_pure.rs`):
//! `rustc -O sapd-pure\algo\sapd_sign.rs -o sapd-pure\algo\sapd_sign.exe`

use std::process::ExitCode;

pub const SIG_LEN: usize = 501;
pub const DIGEST_OFF: usize = 17;
pub const DIGEST_LEN: usize = 16;
pub const CONST_BYTES: usize = SIG_LEN - DIGEST_LEN;

/// 485-byte constant part with the 16 digest bytes zeroed.
const TEMPLATE_HEX: &[u8] = include_bytes!("sig_template.hex");

const fn nibble(b: u8) -> u8 {
    if b >= b'0' && b <= b'9' {
        b - b'0'
    } else if b >= b'a' && b <= b'f' {
        b - b'a' + 10
    } else if b >= b'A' && b <= b'F' {
        b - b'A' + 10
    } else {
        0xff
    }
}

const fn parse_template(src: &[u8]) -> [u8; SIG_LEN] {
    let mut out = [0u8; SIG_LEN];
    let mut i = 0usize;
    let mut o = 0usize;
    while o < SIG_LEN {
        // skip whitespace
        while i < src.len() && (src[i] == b'\n' || src[i] == b'\r' || src[i] == b' ' || src[i] == b'\t') {
            i += 1;
        }
        if i + 1 >= src.len() {
            break;
        }
        let hi = nibble(src[i]);
        let lo = nibble(src[i + 1]);
        assert!(hi != 0xff && lo != 0xff, "sig_template.hex: bad hex digit");
        out[o] = (hi << 4) | lo;
        i += 2;
        o += 1;
    }
    assert!(o == SIG_LEN, "sig_template.hex: short template");
    out
}

/// Constant part of the signature, digest slot zeroed.
pub const TEMPLATE: [u8; SIG_LEN] = parse_template(TEMPLATE_HEX);

/// 16-way scatter used by W2 when it lifts the gathered slots into the
/// pre-digest: `pre[i] <- slot[PERM[i]]` (docs §11.5.2 / §12).
pub const PERM: [usize; 16] = [2, 0, 1, 10, 8, 3, 14, 6, 4, 12, 11, 5, 15, 9, 13, 7];

const fn invert_perm(p: [usize; 16]) -> [usize; 16] {
    let mut inv = [0usize; 16];
    let mut i = 0usize;
    while i < 16 {
        inv[p[i]] = i;
        i += 1;
    }
    inv
}

pub const PERM_INV: [usize; 16] = invert_perm(PERM);

/// W2's per-byte encoder (guest `0x1260c5`):
/// `encode(x) = ((x ^ 0xfb) + ((2x) & 0xf6) + 0x66) & 0xff`.
#[inline]
pub const fn encode(x: u8) -> u8 {
    ((x ^ 0xfb).wrapping_add(x << 1 & 0xf6).wrapping_add(0x66)) as u8
}

const fn build_encode_inv() -> [u8; 256] {
    let mut inv = [0u8; 256];
    let mut x = 0usize;
    while x < 256 {
        inv[encode(x as u8) as usize] = x as u8;
        x += 1;
    }
    inv
}

pub const ENCODE_INV: [u8; 256] = build_encode_inv();

#[inline]
pub const fn decode(x: u8) -> u8 {
    ENCODE_INV[x as usize]
}

/// Assemble the 501-byte signature from a 16-byte digest.
///
/// This is the path the oracle pins: `sig[17+i] = digest[i] + 0x9f`, everything
/// else copied verbatim from `TEMPLATE`.  No `encode`, no scatter — those act on
/// the pre-digest upstream, so a digest fed in here is already in the scattered
/// order.
pub fn assemble(digest: &[u8; DIGEST_LEN]) -> [u8; SIG_LEN] {
    let mut out = TEMPLATE;
    let mut i = 0usize;
    while i < DIGEST_LEN {
        out[DIGEST_OFF + i] = digest[i].wrapping_add(0x9f);
        i += 1;
    }
    out
}

/// [`assemble`] onto a caller-supplied shell instead of `TEMPLATE`.
///
/// `shell` is a 501-byte signature of one captured session with
/// `shell[17..33)` irrelevant (it is overwritten): the 17-byte session
/// fingerprint `shell[0..17)` and the 468 constant bytes `shell[33..501)` are
/// what make the formula's output belong to a given device/CommerceKit pair.
pub fn assemble_with(digest: &[u8; DIGEST_LEN], shell: &[u8; SIG_LEN]) -> [u8; SIG_LEN] {
    let mut out = *shell;
    let mut i = 0usize;
    while i < DIGEST_LEN {
        out[DIGEST_OFF + i] = digest[i].wrapping_add(0x9f);
        i += 1;
    }
    out
}

/// Inverse of [`assemble`]'s digest encoding: recover the digest from a
/// 501-byte signature (`digest[i] = sig[17+i] - 0x9f`).
pub fn digest_of(sig: &[u8; SIG_LEN]) -> [u8; DIGEST_LEN] {
    let mut d = [0u8; DIGEST_LEN];
    let mut i = 0usize;
    while i < DIGEST_LEN {
        d[i] = sig[DIGEST_OFF + i].wrapping_sub(0x9f);
        i += 1;
    }
    d
}

/// The upstream W2 layer: 16 gathered slots -> `encode` -> scatter -> `+0x9f`.
/// `sig[17+i] = encode(pre[PERM[i]]) + 0x9f`.
pub fn assemble_pre(pre: &[u8; DIGEST_LEN]) -> [u8; SIG_LEN] {
    let mut out = TEMPLATE;
    let mut i = 0usize;
    while i < DIGEST_LEN {
        out[DIGEST_OFF + i] = encode(pre[PERM[i]]).wrapping_add(0x9f);
        i += 1;
    }
    out
}

/// Scatter+encode lifted backwards, i.e. the pre-digest slots that produce
/// `digest` through [`assemble_pre`].  Used by `--selftest` to show the two
/// layers compose into [`assemble`] exactly.
pub fn pre_of_digest(digest: &[u8; DIGEST_LEN]) -> [u8; DIGEST_LEN] {
    let mut pre = [0u8; DIGEST_LEN];
    let mut j = 0usize;
    while j < DIGEST_LEN {
        pre[j] = decode(digest[PERM_INV[j]]);
        j += 1;
    }
    pre
}

fn hex_nibble(c: u8) -> Option<u8> {
    let v = nibble(c);
    if v == 0xff {
        None
    } else {
        Some(v)
    }
}

pub fn parse_hex16(s: &str) -> Option<[u8; DIGEST_LEN]> {
    let b = s.as_bytes();
    let clean: Vec<u8> = b
        .iter()
        .copied()
        .filter(|c| !c.is_ascii_whitespace() && *c != b'_')
        .collect();
    if clean.len() != DIGEST_LEN * 2 {
        return None;
    }
    let mut out = [0u8; DIGEST_LEN];
    let mut i = 0usize;
    while i < DIGEST_LEN {
        out[i] = (hex_nibble(clean[2 * i])? << 4) | hex_nibble(clean[2 * i + 1])?;
        i += 1;
    }
    Some(out)
}

pub fn to_hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 0x0f) as usize] as char);
    }
    s
}

/// Hard oracle vectors: (label, digest, signature file) — digest known from the
/// instruction-level VM trace, file is the VM's 501-byte output.
const HARD: &[(&str, &str, &str)] = &[
    ("vm_41", "ccc1116c4602c34885bf1c9c1ce97593", "sig_vm_41.bin"),
    ("vm_42", "246e970cea1a5caac833ff6c60e711f8", "sig_vm_42.bin"),
];

/// Structural vectors: signature files whose digest is recovered from the file
/// itself (`digest = sig[17..33) - 0x9f`).  They cannot pin the digest value,
/// but they do pin "485 constant bytes + 16-byte slot" and the round trip.
const AUX: &[&str] = &["sig_vm.bin"];

/// Every place a vector file is known to live, in probe order.
fn cands(name: &str) -> Vec<String> {
    vec![
        format!(r"data\{name}"),
        format!("data/{name}"),
        format!("../data/{name}"),
        format!(r"sapd-pure\data\{name}"),
        format!(r"work\oracle\{name}"),
        name.to_string(),
    ]
}

fn read_exact(path: &str, n: usize) -> Result<Vec<u8>, String> {
    if let Ok(v) = std::fs::read(path) {
        if v.len() == n {
            return Ok(v);
        }
    }
    let base = path.rsplit(['\\', '/']).next().unwrap_or(path);
    for p in cands(base) {
        if let Ok(v) = std::fs::read(&p) {
            if v.len() == n {
                return Ok(v);
            }
        }
    }
    Err(format!("{path}: not found in cwd, data\\, ../data or work\\oracle"))
}

/// Look for a vector file in every layout the tool is used from: the delivery
/// package (`data\`), the source tree (`../data`, `work\oracle`), or the cwd.
fn read_any(cands: &[String], n: usize) -> Result<(Vec<u8>, String), String> {
    let mut tried = Vec::new();
    for p in cands {
        match std::fs::read(p) {
            Ok(v) if v.len() == n => return Ok((v, p.clone())),
            Ok(v) => tried.push(format!("{p}: {} bytes", v.len())),
            Err(_) => tried.push(p.clone()),
        }
    }
    Err(format!("not found ({})", tried.join(" | ")))
}

fn selftest() -> ExitCode {
    let mut fail = 0usize;
    let mut vectors_ok = 0usize;
    let mut bytes_ok = 0usize;
    let mut bytes_total = 0usize;

    // --- 1. template shape -------------------------------------------------
    let mut zero_slot = true;
    for i in DIGEST_OFF..DIGEST_OFF + DIGEST_LEN {
        if TEMPLATE[i] != 0 {
            zero_slot = false;
        }
    }
    if zero_slot && TEMPLATE.len() == SIG_LEN {
        println!("[PASS] template           {SIG_LEN} bytes, digest slot [17,33) zeroed, {CONST_BYTES} constant bytes");
    } else {
        println!("[FAIL] template           digest slot not zeroed");
        fail += 1;
    }

    // --- 2. encode round-trip / bijectivity --------------------------------
    let mut bijective = true;
    let mut seen = [false; 256];
    for x in 0..256usize {
        let y = encode(x as u8);
        if seen[y as usize] {
            bijective = false;
        }
        seen[y as usize] = true;
        if decode(y) != x as u8 {
            bijective = false;
        }
    }
    if bijective {
        println!("[PASS] encode/decode      256/256 bijective, inverse exact (encode(0x00)={:02x} encode(0xcc)={:02x})", encode(0x00), encode(0xcc));
    } else {
        println!("[FAIL] encode/decode      not a bijection");
        fail += 1;
    }

    // --- 3. scatter is a permutation --------------------------------------
    let mut sorted = PERM;
    sorted.sort_unstable();
    if sorted.iter().copied().eq(0..16usize) {
        println!("[PASS] scatter           PERM is a permutation of 0..16, inverse consistent");
    } else {
        println!("[FAIL] scatter           PERM is not a permutation");
        fail += 1;
    }

    // --- 4. template diff between payload 41 and 42 -----------------------
    match (read_exact(HARD[0].2, SIG_LEN), read_exact(HARD[1].2, SIG_LEN)) {
        (Ok(a), Ok(b)) => {
            let diffs: Vec<usize> = (0..SIG_LEN).filter(|i| a[*i] != b[*i]).collect();
            let only_slot = diffs.len() == DIGEST_LEN && diffs.iter().all(|i| (DIGEST_OFF..DIGEST_OFF + DIGEST_LEN).contains(i));
            if only_slot {
                println!("[PASS] diff 41 vs 42      {} bytes differ = [{}, {}) only -> {CONST_BYTES} constant bytes confirmed", diffs.len(), DIGEST_OFF, DIGEST_OFF + DIGEST_LEN);
            } else {
                println!("[FAIL] diff 41 vs 42      {} bytes differ, positions {:?} -> template model WRONG", diffs.len(), diffs);
                fail += 1;
            }
        }
        (Err(e), _) | (_, Err(e)) => {
            println!("[FAIL] diff 41 vs 42      {e}");
            fail += 1;
        }
    }

    // --- 5. per-vector byte-exact assembly --------------------------------
    for (label, dhex, path) in HARD {
        let digest = match parse_hex16(dhex) {
            Some(d) => d,
            None => {
                println!("[FAIL] {label:<18} bad digest literal");
                fail += 1;
                continue;
            }
        };
        let want = match read_exact(path, SIG_LEN) {
            Ok(v) => v,
            Err(e) => {
                println!("[FAIL] {label:<18} {e}");
                fail += 1;
                continue;
            }
        };
        let got = assemble(&digest);
        let mut matched = 0usize;
        let mut first_bad = None;
        for i in 0..SIG_LEN {
            if got[i] == want[i] {
                matched += 1;
            } else if first_bad.is_none() {
                first_bad = Some(i);
            }
        }
        bytes_ok += matched;
        bytes_total += SIG_LEN;
        let const_ok = (0..SIG_LEN)
            .filter(|i| !(DIGEST_OFF..DIGEST_OFF + DIGEST_LEN).contains(i))
            .all(|i| want[i] == TEMPLATE[i]);
        if matched == SIG_LEN && const_ok {
            vectors_ok += 1;
            let mut file_sig = [0u8; SIG_LEN];
            file_sig.copy_from_slice(&want);
            println!("[PASS] assemble {label:<10} {SIG_LEN}/{SIG_LEN} bytes, 485/485 constant bytes match template, digest_of(file)={}", to_hex(&digest_of(&file_sig)));
        } else {
            println!("[FAIL] assemble {label:<10} {matched}/{SIG_LEN} bytes, first mismatch at {:?}, const_ok={const_ok}", first_bad);
            fail += 1;
        }
    }

    // --- 5b. structural vectors (digest recovered from the file) -----------
    let mut aux_ok = 0usize;
    for path in AUX {
        let Ok(want) = read_exact(path, SIG_LEN) else {
            println!("[SKIP] struct {path:<34} missing");
            continue;
        };
        let mut file_sig = [0u8; SIG_LEN];
        file_sig.copy_from_slice(&want);
        let digest = digest_of(&file_sig);
        let const_ok = (0..SIG_LEN)
            .filter(|i| !(DIGEST_OFF..DIGEST_OFF + DIGEST_LEN).contains(i))
            .all(|i| want[i] == TEMPLATE[i]);
        let round_trip = assemble(&digest).iter().copied().eq(want.iter().copied());
        if const_ok && round_trip {
            aux_ok += 1;
            println!("[PASS] struct {path:<34} 485/485 const, round-trip {SIG_LEN}/{SIG_LEN}, digest={}", to_hex(&digest));
        } else {
            println!("[FAIL] struct {path:<34} const_ok={const_ok} round_trip={round_trip}");
            fail += 1;
        }
    }

    // --- 6. upstream layer: encode+scatter compose into assemble ----------
    let mut compose_ok = 0usize;
    let mut compose_total = 0usize;
    for (label, dhex, path) in HARD {
        let (Some(digest), Ok(want)) = (parse_hex16(dhex), read_exact(path, SIG_LEN)) else {
            continue;
        };
        compose_total += 1;
        let pre = pre_of_digest(&digest);
        let got = assemble_pre(&pre);
        if got.iter().copied().eq(want.iter().copied()) {
            compose_ok += 1;
            println!("[PASS] pre-layer {label:<9} assemble_pre(pre_of_digest(d)) == oracle, {SIG_LEN}/{SIG_LEN}");
        } else {
            println!("[FAIL] pre-layer {label:<9} composition mismatch");
            fail += 1;
        }
    }

    // --- 7. negative control: applying encode+scatter to a *digest* -------
    for (label, dhex, path) in HARD {
        let (Some(digest), Ok(want)) = (parse_hex16(dhex), read_exact(path, SIG_LEN)) else {
            continue;
        };
        let wrong = assemble_pre(&digest);
        let matched = (0..DIGEST_LEN)
            .filter(|i| wrong[DIGEST_OFF + i] == want[DIGEST_OFF + i])
            .count();
        let expect_wrong = format!("[{}]", (0..DIGEST_LEN).map(|i| format!("{:02x}", wrong[DIGEST_OFF + i])).collect::<Vec<_>>().join(" "));
        println!("[INFO] neg-ctl {label:<10} encode+scatter applied to a formed digest: {matched}/16 lanes, ours {expect_wrong} vs oracle [{}] -> not the shell step", (0..DIGEST_LEN).map(|i| format!("{:02x}", want[DIGEST_OFF + i])).collect::<Vec<_>>().join(" "));
    }

    println!();
    println!("digest vectors {vectors_ok}/{}  bytes {bytes_ok}/{bytes_total}  struct {aux_ok}/{}  pre-layer {compose_ok}/{compose_total}", HARD.len(), AUX.len());
    if fail == 0 && vectors_ok == HARD.len() && compose_ok == compose_total {
        println!("selftest: OK");
        ExitCode::SUCCESS
    } else {
        println!("selftest: FAIL ({fail} checks)");
        ExitCode::FAILURE
    }
}

fn usage() -> ExitCode {
    eprintln!("usage:");
    eprintln!("  sapd_sign --selftest                 verify against work\\oracle\\sig_vm_*.bin");
    eprintln!("  sapd_sign --digest <32-hex>          print the 501-byte signature as hex");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--selftest") => selftest(),
        Some("--digest") => {
            let Some(dhex) = args.get(1) else {
                eprintln!("--digest needs a 32-hex digest");
                return usage();
            };
            let Some(digest) = parse_hex16(dhex) else {
                eprintln!("bad digest: {dhex} (need 32 hex chars)");
                return ExitCode::FAILURE;
            };
            let sig = assemble(&digest);
            println!("{}", to_hex(&sig));
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_constant() {
        assert_eq!(TEMPLATE[16], 0x61);
        assert_eq!(&TEMPLATE[17..33], &[0u8; 16]);
        assert_eq!(TEMPLATE[0], 0x02);
    }

    #[test]
    fn encode_known_answers() {
        assert_eq!(encode(0x00), 0x61);
        assert_eq!(encode(0xcc), 0x2d);
        for x in 0..256usize {
            assert_eq!(decode(encode(x as u8)), x as u8);
        }
    }

    #[test]
    fn assemble_digest_relation() {
        let d = [0xcc, 0xc1, 0x11, 0x6c, 0x46, 0x02, 0xc3, 0x48, 0x85, 0xbf, 0x1c, 0x9c, 0x1c, 0xe9, 0x75, 0x93];
        let s = assemble(&d);
        assert_eq!(s[17], 0x6b);
        assert_eq!(&s[17..33], &[0x6b, 0x60, 0xb0, 0x0b, 0xe5, 0xa1, 0x62, 0xe7, 0x24, 0x5e, 0xbb, 0x3b, 0xbb, 0x88, 0x14, 0x32]);
        assert_eq!(digest_of(&s), d);
    }
}
