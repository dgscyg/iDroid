//! sapd_full —— 公式版各段拼成的端到端程序。
//!
//! 链条（每一层都单独打印、单独计数）：
//!
//! ```text
//! payload → whiten → wbuf(64B) → seed(16 轮 G) → expand(64 轮 F)
//!         → fold(A..D) → 40B → expand_ein → e_table → state16 → slots16
//!         → digest（16 条 gather） → assemble（501B）
//! ```
//!
//! 只读引用，不改一行：
//! `#[path = "sapd_algo.rs"]`（`whiten`/`seed`/`expand`/`fold_*`/`expand_ein`/
//! `e_table`/`state16`/`slots16`/`lanes18`/`digest_*`/`E2E_REF`/`TABLES`/参考向量）
//! `#[path = "sapd_sign.rs"]`（`assemble`）。
//!
//! # 边界（不伪装成端到端）
//!
//! `wbuf` 起算的 `whiten / seed / expand / fold` 四层是**真算**的，随 payload 变；
//! 64B 窗口（`0x7ff3c0`）由 `window64` 闭式算出（README §13），`idx18 / s3` 由 `lanes18`
//! 从那个窗口真算（README §12）。**窗口登记表 `LANE_WINDOW_REF` 已从生产路径删除**，
//! 只剩常量本身作回归对照（`window` 阶段 19/19 × 64/64）。现在只剩**一处**登记：
//!
//! | 层 | 来源 | 随 payload 变？ |
//! |---|---|---|
//! | `fold` 末态 20 字 | 真算（`fold_all`） | 是 |
//! | `40B` | 登记常量 `FOLD_STATE_BLOB40`（`0x7d0` 的 24B + `0x7e8` 的 16B） | **否** |
//! | `E_in` / `E 表` | 由上面那个常量算出（所以也是常量） | 否 |
//! | 64B 窗口 `0x7ff3c0` | **真算**：`window64`（`wbuf_for → G → F → fold → D 末态 → mix20 → T1 → +0x9f`） | 是 |
//! | `idx` / `idx18` / `s3` | **真算**：`lanes18` 跑 lane 链（`--free` 路径的 Rust 移植） | 是 |
//! | `state16` | `idx`(17B) + `idx18`(1B) + `E 表` | 是 |
//! | `slots16` | `E 表 + state16` | 是 |
//! | `digest` | `slots16 + s3` | 是 |
//!
//! 也就是说 `sign` 对任意 payload 都出 501 字节，且 **窗口 / idx18 / s3 都不再查表**：
//! 登记表只剩 `digest` 一个用途——评分参照。剩下那一处边界（`fold 末态 → 40B`，`0/20`）
//! 没闭合，但它和窗口/idx18/s3 是两层，别混着看。
//!
//! 编译（只编这个文件，秒级；**不要**编 `sapd-pure/sapd_pure.rs`）：
//!
//! ```powershell
//! rustc -O -o sapd-pure\algo\sapd_full.exe sapd-pure\algo\sapd_full.rs
//! & sapd-pure\algo\sapd_full.exe --selftest
//! & sapd-pure\algo\sapd_full.exe sign 41
//! & sapd-pure\algo\sapd_full.exe --trace 41
//! & sapd-pure\algo\sapd_full.exe bench 41 200
//! ```

#![allow(dead_code)]

// ---------------------------------------------------------------- 只读引用

// `sapd_algo.rs` 里的 `use super::w1_round::{...}` 是 edition-2015 的 crate 根路径写法，
// 被当子模块并进来时要求 crate 根上也有 `w1_round`。这里补一个同源副本（同一文件，
// 不复制、不改一行），`sapd_algo.rs` 自己的 `mod w1_round` 保持原样。



use std::path::PathBuf;
use std::time::Instant;

use super::algo::{
    digest_from_window, e2e_ref_of, e_table, expand_ein, fold_all, g, lanes_aux, seed_bytes,
    slots16, state16, state_table, whiten, window64, window_ref_of, EIN_LEN, FOLD_STATE_BLOB40,
    SESSION_SALT, WBUF_LEN_BASE, WBUF_LEN_FIELD_AT, WBUF_LEN_STRIDE, WBUF_RESIDUE_FILL,
    WBUF_RESIDUE_MARK, WBUF_SLOTS,
};

// ---------------------------------------------------------------- 小工具

fn hex_of(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push_str(&format!("{:02x}", x));
    }
    s
}

fn words_hex(w: &[u32]) -> String {
    let mut s = String::with_capacity(w.len() * 8);
    for &x in w {
        s.push_str(&format!("{:08x}", x));
    }
    s
}

fn decode_hex(s: &str) -> Vec<u8> {
    let b: Vec<u8> = s
        .bytes()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
    let mut out = Vec::with_capacity(b.len() / 2);
    let mut i = 0usize;
    while i + 1 < b.len() {
        let hi = (b[i] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = (b[i + 1] as char).to_digit(16).unwrap_or(0) as u8;
        out.push((hi << 4) | lo);
        i += 2;
    }
    out
}

/// `Table::expect` / `super::w1_round::compact` 的格式：每字按**内存序（小端）**4 字节连写。
fn words_of_le_hex(s: &str) -> Vec<u32> {
    let b = decode_hex(s);
    let mut out = Vec::with_capacity(b.len() / 4);
    let mut i = 0usize;
    while i + 4 <= b.len() {
        out.push(u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]));
        i += 4;
    }
    out
}

fn hits_bytes(got: &[u8], want: &[u8]) -> usize {
    let n = got.len().min(want.len());
    let mut h = 0usize;
    for i in 0..n {
        if got[i] == want[i] {
            h += 1;
        }
    }
    h
}

fn hits_words(got: &[u32], want: &[u32]) -> usize {
    let n = got.len().min(want.len());
    let mut h = 0usize;
    for i in 0..n {
        if got[i] == want[i] {
            h += 1;
        }
    }
    h
}

fn fnv1a64(b: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 白化块 `wbuf[0..64)`：全部用 `sapd_algo.rs` 的 pub 常数重组（`wbuf_for` 私有）。
/// `--selftest` 用 `WBUF_REF` 和 `g()` 交叉验证这段重组没有走样。
fn wbuf_of(payload: &[u8]) -> [u8; 64] {
    let mut w = [0u8; 64];
    for i in 0..16 {
        w[i] = whiten(SESSION_SALT[i]);
    }
    let k = payload.len().min(WBUF_SLOTS);
    for i in 0..k {
        w[16 + i] = whiten(payload[i]);
    }
    for i in (16 + k)..WBUF_LEN_FIELD_AT {
        w[i] = WBUF_RESIDUE_FILL;
    }
    let start = 16 + payload.len();
    if start < WBUF_LEN_FIELD_AT {
        w[start] = WBUF_RESIDUE_MARK;
    }
    let v = WBUF_LEN_BASE.wrapping_add(WBUF_LEN_STRIDE.wrapping_mul(payload.len() as u16));
    w[WBUF_LEN_FIELD_AT] = whiten((v >> 8) as u8);
    w[WBUF_LEN_FIELD_AT + 1] = whiten(v as u8);
    w
}

/// 一次完整链条的全部中间态。`None` = 该层缺输入（登记表里没有这个 payload）。
struct Chain {
    payload: Vec<u8>,
    wbuf: [u8; 64],
    seeds: [u32; 16],
    b: [u32; 76],
    fold: super::algo::FoldOut,
    blob40: [u8; 40],
    ein: [u8; EIN_LEN],
    etab: [u8; EIN_LEN],
    etab_b: [u8; EIN_LEN],
    aux: Option<[u8; 64]>,
    /// lane 链吃的那 64 字节窗口（`window64` 闭式算出）
    lane_win: [u8; 64],
    /// lane 链算出来的 s3（16 条 gather 各一个字节）
    lane_s3: Option<[u8; 16]>,
    st16: Option<[u32; 16]>,
    slots: Option<[u8; 16]>,
    digest: Option<[u8; 16]>,
    sig: Option<[u8; super::sign::SIG_LEN]>,
}

fn run(payload: &[u8]) -> Chain {
    let wbuf = wbuf_of(payload);
    let seeds = seed_bytes(payload, &SESSION_SALT);
    let b = state_table(&seeds);
    let mut pre = [0u32; 4];
    pre.copy_from_slice(&seeds[0..4]);
    let fold = fold_all(&b, &pre);

    // 边界 1：40B 是登记常量，不是 fold 末态的产物（`--selftest` 里对过账）。
    let blob40 = FOLD_STATE_BLOB40;
    let ein = expand_ein(&blob40);
    let (etab, etab_b) = e_table(&ein);

    let mut c = Chain {
        payload: payload.to_vec(),
        wbuf,
        seeds,
        b,
        fold,
        blob40,
        ein,
        etab,
        etab_b,
        aux: None,
        lane_win: [0u8; 64],
        lane_s3: None,
        st16: None,
        slots: None,
        digest: None,
        sig: None,
    };

    // 已闭合：窗口由 `window64` 闭式算出（`LANE_WINDOW_REF` 已从生产路径删除），
    // idx18 / s3 由 lane 链（`sapd_algo::lanes18`）从这个窗口真算。
    let win = window64(payload);
    let (dg, idx, x, s3) = digest_from_window(&win);
    let aux = lanes_aux(&idx, x);
    let st = state16(&c.ein, &c.etab, &aux);
    let sl = slots16(&c.etab, &st);
    let sg = super::sign::assemble(&dg);
    c.aux = Some(aux);
    c.lane_win = win;
    c.lane_s3 = Some(s3);
    c.st16 = Some(st);
    c.slots = Some(sl);
    c.digest = Some(dg);
    c.sig = Some(sg);
    c
}

/// `sign` 不再打任何 BOUNDARY（idx18/s3 已由 lane 链真算），只有 `--trace` 会打这条
/// 40B 的说明——那是**另一处**边界，和 idx18/s3 不是一层。
const SIGN_PRINTS_BOUNDARY: bool = false;

fn boundary_line(payload: &[u8]) {
    eprintln!("[BOUNDARY] 40B 目前是登记常量 FOLD_STATE_BLOB40（fold 末态 → 40B 未闭合，0/20）");
    if payload.len() > 33 {
        eprintln!(
            "[BOUNDARY] payload={}B > 33B：wbuf/seed 的白化块模型仅 0..33 字节实测闭合，结果不可当结论用",
            payload.len()
        );
    }
}

// ---------------------------------------------------------------- 参考向量

fn oracle(name: &str) -> Option<(String, Vec<u8>)> {
    let mut cands: Vec<PathBuf> = Vec::new();
    cands.push(PathBuf::from(format!("work/oracle/{}", name)));
    cands.push(PathBuf::from(format!("../work/oracle/{}", name)));
    cands.push(PathBuf::from(format!("../../work/oracle/{}", name)));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.push(d.join("..").join("..").join("work/oracle").join(name));
            cands.push(
                d.join("..")
                    .join("..")
                    .join("..")
                    .join("work/oracle")
                    .join(name),
            );
        }
    }
    for p in cands {
        if let Ok(b) = std::fs::read(&p) {
            return Some((p.display().to_string(), b));
        }
    }
    None
}

fn oracle_for(payload: &[u8]) -> Option<(String, Vec<u8>)> {
    match payload {
        [0x41] => oracle("sig_vm_41.bin"),
        [0x42] => oracle("sig_vm_42.bin"),
        [0x41, 0x42] => oracle("sig_vm_4142.bin"),
        _ => None,
    }
}

// ---------------------------------------------------------------- 每层命中数

/// 一条层记录：`(层名, 命中, 总数, 是否"登记值"而非算出来的)`。
struct LayerHit {
    name: &'static str,
    hits: usize,
    total: usize,
    registered: bool,
    note: String,
}

fn layer_hits(c: &Chain) -> Vec<LayerHit> {
    let mut v: Vec<LayerHit> = Vec::new();

    // whiten：256 点双射 + 逆函数自洽
    let mut seen = [false; 256];
    let mut bij = 0usize;
    for p in 0..=255u8 {
        let w = whiten(p) as usize;
        if !seen[w] {
            seen[w] = true;
            bij += 1;
        }
    }
    let mut inv_ok = 0usize;
    for p in 0..=255u8 {
        if super::algo::p_of(whiten(p)) == Some(p) {
            inv_ok += 1;
        }
    }
    v.push(LayerHit {
        name: "whiten",
        hits: bij.min(inv_ok),
        total: 256,
        registered: false,
        note: format!("256 点双射 {}/256, 逆函数自洽 {}/256", bij, inv_ok),
    });

    // wbuf：对 WBUF_REF（只有 0/1/2/4/11/17/32/33 字节有向量）
    let (wbuf_hits, wbuf_total, wbuf_note) =
        match super::algo::WBUF_REF.iter().find(|r| r.payload == &c.payload[..]) {
            Some(r) => {
                let want = decode_hex(r.wbuf);
                (
                    hits_bytes(&c.wbuf, &want),
                    64,
                    "对 WBUF_REF 64 字节".to_string(),
                )
            }
            None => (0, 0, "无 WBUF_REF 向量".to_string()),
        };
    v.push(LayerHit {
        name: "wbuf",
        hits: wbuf_hits,
        total: wbuf_total,
        registered: false,
        note: wbuf_note,
    });

    // g：拿重组的 wbuf 再走一遍 `g()`，必须回到 seed_bytes 的 16 个字（交叉验证 wbuf 重组）
    let mut g_ok = 0usize;
    for j in 0..16 {
        if g(
            c.wbuf[4 * j],
            c.wbuf[4 * j + 1],
            c.wbuf[4 * j + 2],
            c.wbuf[4 * j + 3],
        ) == c.seeds[j]
        {
            g_ok += 1;
        }
    }
    v.push(LayerHit {
        name: "g",
        hits: g_ok,
        total: 16,
        registered: false,
        note: "wbuf 重组 → g() 回读 16 字（与 seed_bytes 自洽）".to_string(),
    });

    // seed：对 SEED_REF 的 16 个字
    let (seed_hits, seed_total, seed_note) = match super::algo::seed_ref_of(&c.payload) {
        Some(r) => {
            let want = super::algo::seed_ref_words(r);
            (
                hits_words(&c.seeds, &want),
                16,
                "对 SEED_REF 16 字".to_string(),
            )
        }
        None => (0, 0, "无 SEED_REF 向量".to_string()),
    };
    v.push(LayerHit {
        name: "seed",
        hits: seed_hits,
        total: seed_total,
        registered: false,
        note: seed_note,
    });

    // expand：B[12..76) 对 TABLES 的 64 个字
    let (exp_hits, exp_total, exp_note) =
        match super::algo::TABLES.iter().find(|t| t.payload == &c.payload[..]) {
            Some(t) => {
                let want = words_of_le_hex(t.expect);
                (
                    hits_words(&c.b[12..76], &want),
                    64,
                    "对 work/w1_tables.json 64 字".to_string(),
                )
            }
            None => (0, 0, "无 TABLES 向量".to_string()),
        };
    v.push(LayerHit {
        name: "expand",
        hits: exp_hits,
        total: exp_total,
        registered: false,
        note: exp_note,
    });

    // fold：20 字末态对 FOLD_END_REF
    let (fold_hits, fold_total, fold_note) =
        match super::algo::FOLD_END_REF.iter().find(|r| r.payload == &c.payload[..]) {
            Some(r) => (
                hits_words(&c.fold.words(), &r.end),
                20,
                "对 FOLD_END_REF 20 字".to_string(),
            ),
            None => (0, 0, "无 FOLD_END_REF 向量".to_string()),
        };
    v.push(LayerHit {
        name: "fold",
        hits: fold_hits,
        total: fold_total,
        registered: false,
        note: fold_note,
    });

    // 40B：登记常量。附带反证：fold 末态（槽序 + spill）与这 40 字节完全不同
    let mut ds = [0u8; 20];
    for (i, w) in c.fold.d_slots().iter().enumerate() {
        ds[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    let ds_hits = hits_bytes(&ds, &c.blob40[0..20]);
    v.push(LayerHit {
        name: "40B",
        hits: 40,
        total: 40,
        registered: true,
        note: format!(
            "登记常量（fold 末态 20B 对前 20B 命中 {}/20 → 该层未由 fold 推导）",
            ds_hits
        ),
    });

    // E_in / E 表：对实测表
    let ein_ref = decode_hex(super::algo::EIN_REF_HEX);
    let a_ref = decode_hex(super::algo::ETAB_REF_HEX);
    let b_ref = decode_hex(super::algo::ETAB_B_REF_HEX);
    v.push(LayerHit {
        name: "e_in",
        hits: hits_bytes(&c.ein, &ein_ref),
        total: EIN_LEN,
        registered: false,
        note: "对 EIN_REF（40B 常量 → 2787B，与 payload 无关）".to_string(),
    });
    v.push(LayerHit {
        name: "e_table",
        hits: hits_bytes(&c.etab, &a_ref) + hits_bytes(&c.etab_b, &b_ref),
        total: EIN_LEN * 2,
        registered: false,
        note: "E 表 + 旁表，各 2787B".to_string(),
    });

    // window：payload → 64B 窗口（`window64` 闭式；对 LANE_WINDOW_REF 作回归对照）
    match super::algo::window_ref_hits(&c.payload) {
        Some(h) => v.push(LayerHit {
            name: "window",
            hits: h,
            total: 64,
            registered: false,
            note: "window64 对 LANE_WINDOW_REF 64 字节（回归对照，生产路径不读）".to_string(),
        }),
        None => v.push(LayerHit {
            name: "window",
            hits: 0,
            total: 0,
            registered: false,
            note: "无 LANE_WINDOW_REF 向量（闭式照常算）".to_string(),
        }),
    }

    // lanes：window64(64B) → idx/idx18/s3（`lanes18` 真算；对 E2E_REF 的登记值作回归对照）
    match (c.aux, c.lane_s3, e2e_ref_of(&c.payload)) {
        (Some(a), Some(s3), Some(r)) => {
            let mut hi = 0usize;
            for i in 0..17 {
                if a[i] == r.idx[i] {
                    hi += 1;
                }
            }
            let hx = if a[super::algo::STATE16_XBYT_IDX] == r.xbyt { 1 } else { 0 };
            let mut hs = 0usize;
            for i in 0..16 {
                if s3[i] == r.s3[i] {
                    hs += 1;
                }
            }
            v.push(LayerHit {
                name: "lanes",
                hits: hi + hx + hs,
                total: 34,
                registered: false,
                note: format!(
                    "idx {}/17 idx18 {}/1 s3 {}/16（window64(闭式) → lanes18 真算）",
                    hi, hx, hs
                ),
            });
        }
        _ => v.push(LayerHit {
            name: "lanes",
            hits: 0,
            total: 0,
            registered: false,
            note: "无 E2E_REF 回归向量".to_string(),
        }),
    }

    // state16 / slots / digest / sig
    match (c.st16, super::algo::state16_ref_of(&c.payload)) {
        (Some(st), Some(want)) => v.push(LayerHit {
            name: "state16",
            hits: hits_words(&st, want),
            total: 16,
            registered: false,
            note: "对 STATE16_REF 16 字（输入 idx18 是登记值）".to_string(),
        }),
        (Some(_), None) => v.push(LayerHit {
            name: "state16",
            hits: 0,
            total: 0,
            registered: false,
            note: "已算出，但无 STATE16_REF（只有 41/42/4142 有实测）".to_string(),
        }),
        (None, _) => v.push(LayerHit {
            name: "state16",
            hits: 0,
            total: 0,
            registered: false,
            note: "缺 idx18（登记表里没有这个 payload）".to_string(),
        }),
    }
    match (c.slots, super::algo::slots_ref_of(&c.payload)) {
        (Some(sl), Some(want)) => v.push(LayerHit {
            name: "slots",
            hits: hits_bytes(&sl, want),
            total: 16,
            registered: false,
            note: "对 SLOTS_REF 16 槽".to_string(),
        }),
        (Some(_), None) => v.push(LayerHit {
            name: "slots",
            hits: 0,
            total: 0,
            registered: false,
            note: "已算出，但无 SLOTS_REF".to_string(),
        }),
        (None, _) => v.push(LayerHit {
            name: "slots",
            hits: 0,
            total: 0,
            registered: false,
            note: "缺 idx18".to_string(),
        }),
    }
    match (c.digest, e2e_ref_of(&c.payload)) {
        (Some(d), Some(r)) => v.push(LayerHit {
            name: "digest",
            hits: hits_bytes(&d, &r.digest),
            total: 16,
            registered: false,
            note: "对 E2E_REF.digest（= sig[17..33)-0x9f）".to_string(),
        }),
        _ => v.push(LayerHit {
            name: "digest",
            hits: 0,
            total: 0,
            registered: false,
            note: "缺 idx18/s3".to_string(),
        }),
    }
    match (c.sig, oracle_for(&c.payload)) {
        (Some(sg), Some((path, want))) => v.push(LayerHit {
            name: "sig",
            hits: hits_bytes(&sg, &want),
            total: super::sign::SIG_LEN,
            registered: false,
            note: format!("对 {} 501 字节", path),
        }),
        (Some(_), None) => v.push(LayerHit {
            name: "sig",
            hits: 0,
            total: 0,
            registered: false,
            note: "485 常量恒等 + digest 见上行（无 oracle bin 可逐字节比）".to_string(),
        }),
        (None, _) => v.push(LayerHit {
            name: "sig",
            hits: 0,
            total: 0,
            registered: false,
            note: "缺 digest".to_string(),
        }),
    }
    v
}

fn first_bad(hits: &[LayerHit]) -> Option<&LayerHit> {
    hits.iter().find(|h| h.total > 0 && h.hits < h.total)
}

fn cell(hits: &[LayerHit], name: &str) -> String {
    match hits.iter().find(|h| h.name == name) {
        Some(h) if h.total > 0 => format!("{}/{}", h.hits, h.total),
        _ => "n/a".to_string(),
    }
}

// ---------------------------------------------------------------- sign

fn cmd_sign(hexpayload: &str) -> i32 {
    let payload = decode_hex(hexpayload);
    if payload.is_empty() && !hexpayload.is_empty() && hexpayload != "00" {
        eprintln!("error: payload-hex 解不出字节：{hexpayload}");
        return 2;
    }
    let c = run(&payload);
    let sg = c.sig.unwrap_or([0u8; super::sign::SIG_LEN]);
    println!("{}", hex_of(&sg));
    0
}

// ---------------------------------------------------------------- --trace

fn cmd_trace(hexpayload: &str) -> i32 {
    let payload = decode_hex(hexpayload);
    let c = run(&payload);
    boundary_line(&payload);
    println!("=== sapd_full --trace payload=0x{} ({}B) ===", hex_of(&payload), payload.len());
    println!();

    println!("[1] whiten  0x{:02x}.. 公式 ((2p & 0xde) + (p ^ 0xef) + 0x72) & 0xff", super::algo::WHITEN_XOR);
    let wb: Vec<u8> = payload.iter().map(|&p| whiten(p)).collect();
    println!("    payload  {}", hex_of(&payload));
    println!("    whiten   {}", hex_of(&wb));
    println!();

    println!("[2] wbuf[0..64)  = salt(16) + 32 个 payload 槽 + 残留 + 长度字段");
    println!("    [ 0..16) salt {}", hex_of(&c.wbuf[0..16]));
    println!("    [16..48) slot {}", hex_of(&c.wbuf[16..48]));
    println!("    [48..62) resd {}", hex_of(&c.wbuf[48..62]));
    println!("    [62..64) len  {}", hex_of(&c.wbuf[62..64]));
    println!("    全 64 字节    {}", hex_of(&c.wbuf));
    println!();

    println!("[3] seed  16 轮 G → B[-4..12)");
    println!("    16 字      {}", words_hex(&c.seeds));
    println!("    pre[-4..0) {}", words_hex(&c.seeds[0..4]));
    println!("    B[0..12)   {}", words_hex(&c.seeds[4..16]));
    println!();

    println!("[4] expand  64 轮 F → B[0..76)");
    println!("    B[12..76)  {}", words_hex(&c.b[12..76]));
    println!("    B 全长     {}", words_hex(&c.b));
    println!("    B 峰值     B[0]={:08x} B[12]={:08x} B[75]={:08x}", c.b[0], c.b[12], c.b[75]);
    println!();

    println!("[5] fold  A(B[-4..16)) → B(B[16..36)) → C(B[36..56)) → D(B[56..76))");
    println!("    A 末态     {}", words_hex(&c.fold.a));
    println!("    B 末态     {}", words_hex(&c.fold.b));
    println!("    C 末态     {}", words_hex(&c.fold.c));
    println!("    D 末态     {}", words_hex(&c.fold.d));
    println!("    20 字      {}", words_hex(&c.fold.words()));
    println!("    D 槽序     {}", words_hex(&c.fold.d_slots()));
    println!("    D spill16  {}", words_hex(&c.fold.d_spill16()));
    println!();

    println!("[6] 40B  ← [BOUNDARY] 登记常量 FOLD_STATE_BLOB40（不是 fold 末态的产物）");
    let mut ds = [0u8; 20];
    for (i, w) in c.fold.d_slots().iter().enumerate() {
        ds[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    println!("    blob40     {}", hex_of(&c.blob40));
    println!("    fold 末态  {} ({}B, 与前 20B 命中 {}/20)", hex_of(&ds), ds.len(), hits_bytes(&ds, &c.blob40[0..20]));
    println!();

    println!("[7] E_in  40B → 2787B（基础填充 2787 轮 + 256 步覆写）");
    println!("    头 64B     {}", hex_of(&c.ein[0..64]));
    println!("    FNV1a64    {:016x}   全长 {}B", fnv1a64(&c.ein), EIN_LEN);
    println!();

    println!("[8] E 表  idx=(E_in[k]+0xad)&0xff");
    println!("    E  头 64B  {}", hex_of(&c.etab[0..64]));
    println!("    E  FNV     {:016x}", fnv1a64(&c.etab));
    println!("    旁 头 64B  {}", hex_of(&c.etab_b[0..64]));
    println!("    旁 FNV     {:016x}", fnv1a64(&c.etab_b));
    println!();

    println!("[8a] window64  payload → 64B 窗口 0x7ff3c0（闭式：wbuf → G → F → fold → D 末态 → mix20 → T1 → +0x9f）");
    println!("    [0x00..0x10) {}", hex_of(&c.lane_win[0x00..0x10]));
    println!("    [0x10..0x24) {}", hex_of(&c.lane_win[0x10..0x24]));
    println!("    [0x24..0x30) {}", hex_of(&c.lane_win[0x24..0x30]));
    println!("    [0x30..0x40) {}", hex_of(&c.lane_win[0x30..0x40]));
    println!("    全 64 字节    {}", hex_of(&c.lane_win));
    match super::algo::window_ref_hits(&c.payload) {
        Some(h) => println!("    对登记窗口  {}/64（仅回归对照）", h),
        None => println!("    对登记窗口  n/a"),
    }
    println!();
    println!("[8b] lanes18  窗口(64B) → idx / idx18 / s3（lane 链，真算）");
    if let Some(a) = c.aux {
        println!("    idx         {}", hex_of(&a[0..17]));
    }
    match c.lane_s3 {
        Some(s3) => println!("    s3          {}", hex_of(&s3)),
        None => println!("    s3          n/a"),
    }
    println!();

    println!("[9] state16  ← idx（17B）+ idx18（0x7fe3bf 那 1B），由 lanes18 算出");
    match c.aux {
        Some(a) => {
            println!("    idx18       {}", hex_of(&a[0..17]));
            println!("    0x7fe3bf    {:02x}", a[super::algo::STATE16_XBYT_IDX]);
        }
        None => println!("    idx18       n/a（登记表里没有这个 payload）"),
    }
    match c.st16 {
        Some(st) => println!("    16 字       {}", words_hex(&st)),
        None => println!("    16 字       n/a"),
    }
    println!();

    println!("[10] slots16  E 表 + state16 → 16 槽");
    match c.slots {
        Some(sl) => println!("    16 槽       {}", hex_of(&sl)),
        None => println!("    16 槽       n/a"),
    }
    println!();

    println!("[11] digest  16 条 gather（table 号 + s3 + 三常数）");
    match c.digest {
        Some(d) => println!("    16 字节     {}", hex_of(&d)),
        None => println!("    16 字节     n/a"),
    }
    println!();

    println!("[12] sig  assemble(digest)：485 常量 + digest[i]+0x9f");
    match c.sig {
        Some(sg) => {
            println!("    501 字节    {}", hex_of(&sg));
            println!("    [0..17)     {}", hex_of(&sg[0..17]));
            println!("    [17..33)    {}", hex_of(&sg[17..33]));
            println!("    [33..405)   {}...", hex_of(&sg[33..49]));
            println!("    [405..501)  {}...", hex_of(&sg[405..421]));
        }
        None => println!("    501 字节    n/a"),
    }
    println!();

    println!("--- 每层命中数 ---");
    let hits = layer_hits(&c);
    for h in hits.iter() {
        let tag = if h.registered { " [登记]" } else { "" };
        let ratio = if h.total > 0 {
            format!("{}/{}", h.hits, h.total)
        } else {
            "n/a".to_string()
        };
        println!("    {:<8} {:>10}{}  {}", h.name, ratio, tag, h.note);
    }
    match first_bad(&hits) {
        Some(h) => println!("first-mismatch-layer = {} ({}/{})", h.name, h.hits, h.total),
        None => println!("first-mismatch-layer = none"),
    }
    0
}

// ---------------------------------------------------------------- --selftest

pub fn selftest() -> i32 {
    println!("=== sapd_full --selftest （19 个 payload × 501 字节）===");
    println!();
    println!(
        "{:<8} {:>9} {:>8} {:>9} {:>9} {:>9} {:>10} {:>11} {:>9} {:>7} {:>7} {:>7} {:>8} {:>10}",
        "payload", "wbuf", "g", "seed", "expand", "fold", "e_in", "e_table", "state16", "slots",
        "window", "lanes", "digest", "sig"
    );

    let mut all_ok = true;
    let mut sig_oracle_ok = 0usize;
    let mut sig_oracle_total = 0usize;
    let mut digest_ok = 0usize;
    let mut digest_total = 0usize;
    let mut window_ok = 0usize;
    let mut first_bad_global: Option<(String, String)> = None;

    for r in super::algo::E2E_REF.iter() {
        let c = run(r.payload);
        let hits = layer_hits(&c);
        let name = format!("0x{}", hex_of(r.payload));
        println!(
            "{:<8} {:>9} {:>8} {:>9} {:>9} {:>9} {:>10} {:>11} {:>9} {:>7} {:>7} {:>7} {:>8} {:>10}",
            name,
            cell(&hits, "wbuf"),
            cell(&hits, "g"),
            cell(&hits, "seed"),
            cell(&hits, "expand"),
            cell(&hits, "fold"),
            cell(&hits, "e_in"),
            cell(&hits, "e_table"),
            cell(&hits, "state16"),
            cell(&hits, "slots"),
            cell(&hits, "window"),
            cell(&hits, "lanes"),
            cell(&hits, "digest"),
            cell(&hits, "sig")
        );

        digest_total += 1;
        if c.digest.map(|d| d == r.digest).unwrap_or(false) {
            digest_ok += 1;
        }
        if super::algo::window_ref_hits(r.payload) == Some(64) {
            window_ok += 1;
        }
        if let Some((path, want)) = oracle_for(r.payload) {
            sig_oracle_total += 1;
            let got = c.sig.unwrap_or([0u8; super::sign::SIG_LEN]);
            let h = hits_bytes(&got, &want);
            println!(
                "         oracle {}  {}/{}   {}",
                path,
                h,
                super::sign::SIG_LEN,
                if h == super::sign::SIG_LEN { "OK" } else { "MISMATCH" }
            );
            if h == super::sign::SIG_LEN {
                sig_oracle_ok += 1;
            } else {
                all_ok = false;
                if first_bad_global.is_none() {
                    let (ln, _) = first_bad(&hits)
                        .map(|x| (x.name.to_string(), x.hits))
                        .unwrap_or(("sig".to_string(), h));
                    first_bad_global = Some((name.clone(), ln));
                }
            }
        }
        if let Some(b) = first_bad(&hits) {
            if b.hits < b.total {
                all_ok = false;
                if first_bad_global.is_none() {
                    first_bad_global = Some((name.clone(), b.name.to_string()));
                }
            }
        }
    }

    println!();

    // 窗口硬向量：41 的窗口变量段（`0x10..0x24`）逐字节写死
    // （= LANE_WINDOW_REF 的 41 那 20 字节，抄成字面量，不经过任何查表）
    const WIN41_VAR: [u8; 20] = [
        0xad, 0x84, 0xfd, 0x6b, 0xf7, 0xea, 0x40, 0x6d, 0x42, 0xa5, 0xbc, 0x17, 0x3a, 0x7e, 0xc1,
        0x1b, 0xbc, 0x1d, 0xdd, 0x67,
    ];
    let w41 = window64(&[0x41]);
    let win41_ok = hits_bytes(&w41[0x10..0x24], &WIN41_VAR) == 20;
    println!(
        "window-vector-41 var[0x10..0x24) {}  20/20   {}",
        hex_of(&w41[0x10..0x24]),
        if win41_ok { "OK" } else { "MISMATCH" }
    );
    if !win41_ok {
        all_ok = false;
    }

    // lane 链反证：把 41 的窗口塞给 42 的位子 → digest 回到 41（证明随窗口走，不是背答案）
    let c41 = run(&[0x41]);
    let r42 = e2e_ref_of(&[0x42]).expect("42 registered");
    let w41_ref = window_ref_of(&[0x41]).expect("41 登记窗口（回归对照）");
    let (dg_cross, _i, _x, _s) = digest_from_window(&w41_ref);
    println!(
        "lane-window-cross 41 的窗口算出的 digest 对 41: {}/16，对 42: {}/16（→ 链随 64B 窗口走）",
        hits_bytes(&dg_cross, &e2e_ref_of(&[0x41]).unwrap().digest),
        hits_bytes(&dg_cross, &r42.digest)
    );
    println!(
        "window64(41) == LANE_WINDOW_REF(41)  {}/64（闭式 vs 快照，回归对照）",
        hits_bytes(&w41, &w41_ref)
    );

    // 40B 边界反证：fold 末态 ≠ 40B
    let mut ds = [0u8; 20];
    for (i, w) in c41.fold.d_slots().iter().enumerate() {
        ds[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    println!(
        "boundary-40B    fold 末态 20B 对 FOLD_STATE_BLOB40 前 20B: {}/20（→ 40B 是登记常量，fold→40B 未闭合）",
        hits_bytes(&ds, &c41.blob40[0..20])
    );

    // 硬向量 `sign 4142`：`sig[17..33)` 必须等于 9e86124b2e991caaf3a825b06ac06313
    const SIG4142_DIGEST: [u8; 16] = [
        0x9e, 0x86, 0x12, 0x4b, 0x2e, 0x99, 0x1c, 0xaa, 0xf3, 0xa8, 0x25, 0xb0, 0x6a, 0xc0, 0x63,
        0x13,
    ];
    let c4142 = run(&[0x41, 0x42]);
    let sg4142 = c4142.sig.unwrap_or([0u8; super::sign::SIG_LEN]);
    let v4142_ok = hits_bytes(&sg4142[17..33], &SIG4142_DIGEST) == 16 && sg4142.len() == 501;
    println!(
        "sign-vector-4142  sig[17..33) = {}  {}/16  {}",
        hex_of(&sg4142[17..33]),
        hits_bytes(&sg4142[17..33], &SIG4142_DIGEST),
        if v4142_ok { "OK" } else { "MISMATCH" }
    );
    if !v4142_ok {
        all_ok = false;
    }

    // 未登记 payload：链照走、501 字节照出、`sign` 不打 BOUNDARY
    let ca = run(&[0xaa, 0xbb]);
    let aabb_len = ca.sig.map(|sg| sg.len()).unwrap_or(0);
    let aabb_ok = aabb_len == 501 && !SIGN_PRINTS_BOUNDARY;
    println!(
        "sign-aabb 0xaabb → {} 字节、无 BOUNDARY 字样: {}（window64 闭式无登记，digest={}）",
        aabb_len,
        if aabb_ok { "OK" } else { "FAIL" },
        ca.digest.map(|d| hex_of(&d)).unwrap_or_else(|| "n/a".to_string())
    );
    if !aabb_ok {
        all_ok = false;
    }
    println!();

    println!(
        "window 命中 {}/{} payload × 64 字节；digest 命中 {}/{} payload × 16 字节；oracle 逐字节 {}/{} × 501 字节",
        window_ok, digest_total, digest_ok, digest_total, sig_oracle_ok, sig_oracle_total
    );
    println!("window-ref-unused={}", super::algo::WINDOW_REGISTRY_UNUSED);
    if let Some((p, l)) = first_bad_global {
        println!("首个不对的层: {} @ {}", l, p);
    } else {
        println!("首个不对的层: none");
    }
    if all_ok && digest_ok == digest_total && window_ok == digest_total {
        println!(
            "selftest: OK  {} 个 payload × {}/{} 字节（41/42 与 oracle 逐字节）",
            digest_total,
            super::sign::SIG_LEN,
            super::sign::SIG_LEN
        );
        0
    } else {
        println!("selftest: FAIL");
        1
    }
}

// ---------------------------------------------------------------- bench

fn cmd_bench(hexpayload: &str, n: usize) -> i32 {
    let payload = decode_hex(hexpayload);
    let mut samples = Vec::with_capacity(n);
    for _ in 0..n {
        let t = Instant::now();
        let c = run(&payload);
        let el = t.elapsed().as_secs_f64() * 1e3;
        std::hint::black_box(&c);
        samples.push(el);
    }
    let mut sorted = samples.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let sum: f64 = samples.iter().sum();
    println!("payload=0x{}  n={}", hex_of(&payload), n);
    println!("min    {:.4} ms", sorted[0]);
    println!("median {:.4} ms", sorted[sorted.len() / 2]);
    println!("avg    {:.4} ms", sum / samples.len() as f64);
    println!("max    {:.4} ms", sorted[sorted.len() - 1]);
    println!(
        "note   每次调用都重新解 hex 表（E_in 6 张、E 表 4 张、state16 16×256、U 表 1×256），未做 OnceLock 缓存"
    );
    0
}

// ---------------------------------------------------------------- crate facade

/// Run the whole 13-layer chain and return the digest-bearing 501-byte
/// signature built on the compiled-in shell.
pub fn sign(payload: &[u8]) -> [u8; super::sign::SIG_LEN] {
    sign_with(payload, &super::sign::TEMPLATE)
}

/// As [`sign`], but assembling onto `shell` — the 485 constant bytes + 17-byte
/// session fingerprint of the session the caller captured. `shell[17..33)` is
/// overwritten with this payload's digest, everything else is copied verbatim.
pub fn sign_with(payload: &[u8], shell: &[u8; super::sign::SIG_LEN]) -> [u8; super::sign::SIG_LEN] {
    let c = run(payload);
    match c.digest {
        Some(d) => super::sign::assemble_with(&d, shell),
        None => *shell,
    }
}
