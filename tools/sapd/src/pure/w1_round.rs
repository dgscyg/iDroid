//! W1 round function `F` and the 64-round expansion, ported 1:1 from
//! `work/as_round.py` (see `docs/SAPD_ALGO_SPEC.md` section 4.4).
//!
//! Pure arithmetic only: no interpreter, no Mem, no I/O besides `main`.
//!
//! Layout convention (identical to the VM's state table at `0x5000007fc7c0`):
//!
//! ```text
//!   B[-4] B[-3] B[-2] B[-1]     4 stack words below the seed area
//!   B[0]  .. B[11]              12 seed words (48 bytes)
//!   B[12] .. B[75]              64 words produced by the round loop
//! ```
//!
//! `B[i] = f(B[i-3], B[i-8], B[i-14], B[i-16])` for `i = 12..=75`.
//!
//! Build:
//!   rustc -O -o sapd-pure\algo\w1_round.exe sapd-pure\algo\w1_round.rs
//! Run:
//!   w1_round.exe --selftest
//!   w1_round.exe <seed-hex> <stack-hex>

// ---------------------------------------------------------------- constants

pub const K: u32 = 0xed24_c376;
pub const C1: u32 = 0x275f_ee13;
pub const M1: u32 = 0x4ebf_dc26;
pub const C2: u32 = 0x64a8_7d75;
pub const M2: u32 = 0xc950_faea;
pub const M3: u32 = 0x6563_76a0;
pub const C3: u32 = 0x621d_d956;
pub const C4: u32 = 0x32b1_bb50;
pub const M4: u32 = 0x0efd_5fec;
pub const C5: u32 = 0x0ac4_4d40;
pub const C6: u32 = 0x077e_aff6;
pub const M5: u32 = 0x77df_bdce;
pub const C7: u32 = 0x6504_8144;

// ------------------------------------------------------------- round function

/// One W1 round. All arithmetic is mod 2^32.
///
/// `a = B[i-3]`, `b = B[i-8]`, `c = B[i-14]`, `d = B[i-16]`.
#[inline]
pub fn f(a: u32, b: u32, c: u32, d: u32) -> u32 {
    let t1 = b.wrapping_add(K) ^ a.wrapping_add(K);
    let t2 = t1
        .wrapping_sub(t1.wrapping_mul(2) & M1)
        .wrapping_add(C1);
    let t3 = c.wrapping_add(K) ^ t2 ^ C1;
    let t4 = t3
        .wrapping_sub(t3.wrapping_mul(2) & M2)
        .wrapping_add(C2);
    let t5 = d.wrapping_add(K) ^ t4 ^ C2;
    let s = t5.wrapping_mul(2) & M3;
    let t6 = t5.wrapping_sub(s).wrapping_mul(2).wrapping_add(M3) ^ C3;
    let t7 = t5.wrapping_sub(s).wrapping_add(C4);
    let s2 = t7.wrapping_mul(4) & M4 ^ C5;
    let t8 = t6.wrapping_add(s2).wrapping_sub(C6);
    let lo = t8 & M5;
    let hi = (t7 >> 31) | t8;
    let hi = hi ^ M5;
    hi.wrapping_add(lo.wrapping_mul(2)).wrapping_sub(C7)
}

// ------------------------------------------------------------------ expansion

/// Word `k` of the history window; `k < 0` reads the stack words (`B[-4]..B[-1]`).
#[inline]
fn word(tab: &[u32; 76], stack: &[u32; 4], k: isize) -> u32 {
    if k < 0 {
        stack[(k + 4) as usize]
    } else {
        tab[k as usize]
    }
}

/// Expand 12 seed words + 4 stack words into the 64 output words `B[12..76)`.
pub fn expand(seed: &[u32; 12], stack: &[u32; 4]) -> [u32; 64] {
    let mut tab = [0u32; 76];
    tab[..12].copy_from_slice(seed);
    for i in 12..76 {
        let i = i as isize;
        tab[i as usize] = f(
            word(&tab, stack, i - 3),
            word(&tab, stack, i - 8),
            word(&tab, stack, i - 14),
            word(&tab, stack, i - 16),
        );
    }
    let mut out = [0u32; 64];
    out.copy_from_slice(&tab[12..76]);
    out
}

// ------------------------------------------------------------------ rendering

/// Each word as its 4 bytes in memory order (little-endian), no separators.
pub fn compact(words: &[u32]) -> String {
    let mut s = String::with_capacity(words.len() * 8);
    for w in words {
        for byte in w.to_le_bytes() {
            s.push_str(&format!("{byte:02x}"));
        }
    }
    s
}

/// 4 words per line, single spaces -- layout identical to the dumps, each word
/// rendered as its 4 bytes in memory order (little-endian), so that
/// `78f1d702` in the output is the byte sequence `78 f1 d7 02` = `0x02d7f178`.
pub fn pretty(words: &[u32]) -> String {
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if i % 4 == 0 {
            if i != 0 {
                out.push('\n');
            }
        } else {
            out.push(' ');
        }
        for byte in w.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

// ------------------------------------------------------------------- parsing

fn hex_word(tok: &str) -> Result<u32, String> {
    let t = tok.trim().trim_start_matches("0x").trim_start_matches("0X");
    u32::from_str_radix(t, 16).map_err(|e| format!("bad hex word {tok:?}: {e}"))
}

/// Parse `n` words.
///
/// * `le:` / `bytes:` prefix -> the rest is a little-endian *byte stream*
///   (`8 * n` hex chars), exactly as the bytes sit in the state table / dump.
/// * separated form (comma / whitespace) -> each token is a word *value*:
///   `b25b3c8a,12db3c8a,...`
/// * contiguous form (`8 * n` hex chars, no separators) -> word *values*:
///   `b25b3c8a12db3c8a...`
fn parse_words(s: &str, n: usize) -> Result<Vec<u32>, String> {
    let s = s.trim();
    let byte_stream = s.starts_with("le:") || s.starts_with("bytes:");
    if byte_stream {
        let body = if let Some(r) = s.strip_prefix("le:") {
            r
        } else {
            s.strip_prefix("bytes:").unwrap()
        };
        let digits: String = body.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if digits.len() != n * 8 {
            return Err(format!(
                "le: form needs {} hex chars ({} bytes), got {}",
                n * 8,
                n * 4,
                digits.len()
            ));
        }
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let mut b = [0u8; 4];
            for (j, slot) in b.iter_mut().enumerate() {
                let p = i * 8 + j * 2;
                *slot = u8::from_str_radix(&digits[p..p + 2], 16)
                    .map_err(|e| format!("bad byte at {p}: {e}"))?;
            }
            out.push(u32::from_le_bytes(b));
        }
        return Ok(out);
    }

    let separated = s.contains(',') || s.chars().any(|c| c.is_whitespace());
    let toks: Vec<String> = if separated {
        s.split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string())
            .collect()
    } else {
        let digits: String = s
            .trim_start_matches("0x")
            .trim_start_matches("0X")
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        if digits.len() != n * 8 {
            return Err(format!(
                "expected {n} hex words ({} chars) or le:<...> bytes, got {} chars",
                n * 8,
                digits.len()
            ));
        }
        (0..n).map(|i| digits[i * 8..i * 8 + 8].to_string()).collect()
    };
    if toks.len() != n {
        return Err(format!("expected {n} words, got {}", toks.len()));
    }
    toks.iter().map(|t| hex_word(t)).collect()
}

// ------------------------------------------------------------------ selftest

/// Fixed stack words read by rounds `i = 12..=15` from `0x5000007fc7b0..c7bc`.
pub const STACK: [u32; 4] = [0xacc5_d5b7, 0xad66_3ec7, 0x00ef_ffe4, 0x17a8_3c8a];

struct Vector {
    name: &'static str,
    payload: u8,
    w: u8,
    seed: [u32; 12],
    expected: &'static str,
}

const VECTORS: [Vector; 4] = [
    Vector {
        name: "dump_00",
        payload: 0x9f,
        w: 0x00,
        seed: [
            0xb25b_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a,
            0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_4b12,
        ],
        expected: concat!(
            "78f1d7020541674f2ed804f667a63ee9",
            "8145f358d3732ed94510a2bf88490b9f",
            "d8433a660bec70333e6b0ef1b119541d",
            "768bf6df746b9b436eb160a54cce290e",
            "664a6ff110aadac4d59473136959949c",
            "d72c513fb6d6510727b626dc6ac2180a",
            "9fb8f861040a8eb771b8f6db9962140b",
            "094b8dc151faa100de89a10d402c5839",
            "14658a0c781f41df39b5ef99764d8e0b",
            "0d07ae22d2f10ee6ebec211be8171e07",
            "eb70106c7fb02c445ce9da3c15bbce7b",
            "4431cbe860d4c775f29294da038243aa",
            "ae23a19dc9eb589798f37d7fa1b447a6",
            "587fe7be26da59658891281ec39aca0f",
            "a100bf63092a01c0489f96eb45e7fba5",
            "5057d939a4975d119ddafdbcfd99e4a4",
        ),
    },
    Vector {
        name: "dump_80",
        payload: 0x1f,
        w: 0x80,
        seed: [
            0x325b_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a,
            0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_4b12,
        ],
        expected: concat!(
            "78f1d7020541674f2fd804f667a63ee9",
            "8045f358d5732ed94510a2bf86490b9f",
            "d4433a660bec70333c6b0ef1b919541d",
            "788bf6df6c6b9b437eb160a54cce290e",
            "504a6ff130aadac4d19473138959949c",
            "952c513faed651077fb626dcf2c1180a",
            "bfb8f861840a8eb771b7f6db9962140b",
            "614c8dc151fca1001a8aa10d402a5839",
            "70698a0cf01e41dfc5baef99ee548e0b",
            "2905ae22eaf90ee6f3dc211b00181e07",
            "336b106c7f902c4484ddda3c959ace7b",
            "e4eecae860dcc775b27a94da830a44aa",
            "ce03a19d496c5897d8f37e7f21b547a6",
            "b026e9bea6d9576588cd281e439bc80f",
            "a1e4c26309a200c0383399eb455f03a6",
            "e042d739c4af6511ddd20dbdddb1e4a4",
        ),
    },
    Vector {
        name: "dump_55",
        payload: 0xf4,
        w: 0x55,
        seed: [
            0x075b_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a,
            0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_4b12,
        ],
        expected: concat!(
            "78f1d7020541674f2ed8044867a63ee9",
            "8145f3a2d2732e7d4510a2bf89490b33",
            "d7433a1e0bec7033406b0e3dab1954cd",
            "778bf673766b9b9373b160054cce290e",
            "604a6fb526aada84d89473fb4f59945c",
            "042d516bb4d651573eb6264c17c2185a",
            "99b8f8a19b098eb7bbb7f6db9962140b",
            "684b8df1f5f8a1009389a135a42a5839",
            "82688a640d1f418fc8b6efd1bb528e5b",
            "b107ae9a6ef00eb691f921cbcc171e97",
            "cf7a107cbfa52c44b0e5da6caaa0ce7b",
            "1400cba8f0cdc77537bc945a2c6543aa",
            "553aa1ddde005997c59d7dff06b547a6",
            "8620e86e816e5a65b045281edc2eca0f",
            "49f3bb6359bd00c0153095cb95b301a6",
            "b2fada59fa33605120350b3da37de464",
        ),
    },
    Vector {
        name: "dump_ff",
        payload: 0x9e,
        w: 0xff,
        seed: [
            0xb15b_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a,
            0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_4b12,
        ],
        expected: concat!(
            "78f1d7020541674f2ed804f467a63ee9",
            "8145f356d3732ed54510a2bf88490b9b",
            "d8433a6e0bec70333e6b0ee5b119542d",
            "768bf6db746b9b336eb160c54cce290e",
            "664a6ffd10aada04d594732b695994dc",
            "d72c51b3b6d651f727b6262c6bc218fa",
            "9fb8f821050a8eb76fb8f6db9962140b",
            "064b8d114dfaa100df89a1853c2c5839",
            "0c658a34791f41ef2cb5efc1874d8efb",
            "1107ae4ae2f10e96cbec212be8171eb7",
            "de7010dc3fb02c4454e9da8c54bbce7b",
            "c130cb2850d4c7754293945af28043aa",
            "ee23a15dc8ea589798f17dffa0b447a6",
            "297ee78e27d659650092281ec296ca0f",
            "5909bf63f92801c020ac960b35f8fba5",
            "895bd919d4875dd18dfafd3cad99e4e4",
        ),
    },
];

/// `f` evaluated on hand-picked tuples; expected values produced by
/// `work/as_round.py`'s `F` (identical arithmetic, checked inline).
const F_TUPLES: [([u32; 4], u32); 8] = [
    ([0x0000_0000, 0x0000_0000, 0x0000_0000, 0x0000_0000], 0x12db_3c8a),
    ([0x0000_0001, 0x0000_0000, 0x0000_0000, 0x0000_0000], 0x12db_3c8c),
    ([0xffff_ffff, 0xffff_ffff, 0xffff_ffff, 0xffff_ffff], 0x12db_3c8a),
    ([0x1234_5678, 0x9abc_def0, 0x0f1e_2d3c, 0xa5a5_a5a5], 0x3f3b_80cc),
    ([0xdead_beef, 0xcafe_babe, 0xfeed_face, 0x0bad_f00d], 0xe13f_1fb6),
    ([0x02d7_f178, 0x4f67_4105, 0xf604_d82e, 0xe93e_a667], 0xdf4f_c263),
    ([0x8000_0000, 0x7fff_ffff, 0x0000_0001, 0xffff_fffe], 0x12db_3c8a),
    ([0x545b_3c8a, 0x12db_3c8a, 0x12db_3c8a, 0x12db_4b12], 0x95db_599a),
];

fn decode_expected(hex: &str) -> [u32; 64] {
    let mut out = [0u32; 64];
    let digits: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    assert_eq!(digits.len(), 512, "expected vector must be 256 bytes");
    for i in 0..64 {
        let mut b = [0u8; 4];
        for j in 0..4 {
            b[j] = u8::from_str_radix(&digits[i * 8 + j * 2..i * 8 + j * 2 + 2], 16).unwrap();
        }
        out[i] = u32::from_le_bytes(b);
    }
    out
}

fn selftest() -> i32 {
    let mut vec_ok = 0usize;
    let mut word_ok = 0usize;
    let mut word_total = 0usize;

    for v in &VECTORS {
        let got = expand(&v.seed, &STACK);
        let want = decode_expected(v.expected);
        let mut hits = 0;
        let mut first_bad: Option<(usize, u32, u32)> = None;
        for i in 0..64 {
            word_total += 1;
            if got[i] == want[i] {
                hits += 1;
                word_ok += 1;
            } else if first_bad.is_none() {
                first_bad = Some((i, got[i], want[i]));
            }
        }
        let compact_ok = compact(&got) == compact(&want);
        assert_eq!(compact_ok, hits == 64, "byte stream and word compare disagree");
        if hits == 64 && compact_ok {
            vec_ok += 1;
            println!(
                "[PASS] {:<8} payload=0x{:02x} w=0x{:02x}  {}/64 words  B[75]={:08x}",
                v.name, v.payload, v.w, hits, got[63]
            );
        } else {
            let (i, g, w) = first_bad.unwrap();
            println!(
                "[FAIL] {:<8} payload=0x{:02x} w=0x{:02x}  {}/64 words  first bad i={} got={:08x} want={:08x}",
                v.name, v.payload, v.w, hits, i + 12, g, w
            );
        }
    }

    let mut f_ok = 0usize;
    for (args, want) in &F_TUPLES {
        let got = f(args[0], args[1], args[2], args[3]);
        if got == *want {
            f_ok += 1;
        } else {
            println!(
                "[FAIL] f({:08x},{:08x},{:08x},{:08x}) got={:08x} want={:08x}",
                args[0], args[1], args[2], args[3], got, want
            );
        }
    }

    println!(
        "vectors {}/{}  words {}/{}  f-tuples {}/{}",
        vec_ok,
        VECTORS.len(),
        word_ok,
        word_total,
        f_ok,
        F_TUPLES.len()
    );
    if vec_ok == VECTORS.len() && word_ok == word_total && f_ok == F_TUPLES.len() {
        println!("selftest: 4/4 PASS");
        0
    } else {
        println!("selftest: FAIL");
        1
    }
}

// ---------------------------------------------------------------------- main

fn usage(prog: &str) {
    eprintln!("usage:");
    eprintln!("  {prog} --selftest");
    eprintln!("  {prog} <seed-hex> <stack-hex>");
    eprintln!();
    eprintln!("seed-hex : 12 words -- 'b25b3c8a,12db3c8a,...' (word values),");
    eprintln!("           'b25b3c8a12db3c8a...' (96 hex chars, word values),");
    eprintln!("           or 'le:<96 hex chars>' (48 bytes in memory order)");
    eprintln!("stack-hex: 4 words  -- 'acc5d5b7,ad663ec7,00efffe4,17a83c8a',");
    eprintln!("           'acc5d5b7ad663ec700efffe417a83c8a', or 'le:<32 hex chars>'");
    eprintln!();
    eprintln!("stdout   : the 64 words of B[12..76], each as its 4 bytes in");
    eprintln!("           memory order (little-endian), 4 words per line.");
}

fn run(seed_s: &str, stack_s: &str) -> Result<(), String> {
    let seed_v = parse_words(seed_s, 12)?;
    let stack_v = parse_words(stack_s, 4)?;
    let mut seed = [0u32; 12];
    seed.copy_from_slice(&seed_v);
    let mut stack = [0u32; 4];
    stack.copy_from_slice(&stack_v);

    let words = expand(&seed, &stack);
    for line in pretty(&words).split('\n') {
        println!("{line}");
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let prog = args
        .first()
        .map(|s| s.rsplit(['\\', '/']).next().unwrap_or(s).to_string())
        .unwrap_or_else(|| "w1_round".to_string());

    if args.len() == 2 && args[1] == "--selftest" {
        std::process::exit(selftest());
    }
    if args.len() == 3 {
        match run(&args[1], &args[2]) {
            Ok(()) => {}
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(2);
            }
        }
        return;
    }
    usage(&prog);
    std::process::exit(64);
}
