# The engine

`sapd` has one engine: the closed-form chain in `src/pure/`. It computes the
SAP (`sign-sap-setup`) signature from the payload by arithmetic alone —
13 layers, no lookup table standing in for a layer:

```
payload → whiten → wbuf(64B) → seed (16× G) → expand (64× F) → fold (A..D)
        → 40B → E_in → E table → state16 → slots16 → digest → assemble(501B)
```

`src/pure/algo.rs` (1.13 MB), `w1_round.rs`, `sign.rs` and `chain.rs` are the
sapd-pure sources kept verbatim; only the module plumbing changed (`#[path]`
declarations dropped, `use super::…`, `include_bytes!("sig_template.hex")`),
plus `assemble_with` so a caller-supplied shell can be spliced in.

There is no emulator, no Apple binary, no Mach-O loader, no
asset fetch, no setup handshake and no network socket in the crate. One
dependency (`anyhow`), no build script, no `links`/native library — the same
source builds for the phone, the host and the test harness.

## What a boot looks like

Nothing to run, nothing to configure:

```
sapd: listening on 127.0.0.1:8099
sapd: engine pure (closed-form chain; shell /private/var/hakios_sapd/sapd-home/pure/sig_template.hex)
sapd: pure shell from /private/var/hakios_sapd/sapd-home/pure/sig_template.hex
sapd: signer ready
sign(120 bytes) -> signature 501 bytes
```

The signer builds on the first sign (or during warm-up at boot) and only reads
one file, so it cannot fail on a boot where Wi-Fi is not up yet. A sign is
~5 ms of 32-bit arithmetic and allocates nothing but the 501 output bytes.

## The shell: the one file that can matter

The chain reproduces the payload's 16 bytes (`sig[17..33)`) from first
principles. The other 485 bytes — the 17-byte fingerprint `sig[0..17)` and the
468 constant bytes `sig[33..501)` — are a *shell* the chain assembles onto
(`src/pure/sign.rs`, `assemble_with`). The compiled-in shell is the reference
snap: `src/pure/sig_template.hex`.

Resolution order, first hit wins, and the log names the winner:

| # | source |
|---|---|
| 1 | `SAPD_PURE_TEMPLATE` — a file of 501 raw bytes or 1002 hex characters |
| 2 | `<state>/pure/sig_template.hex` |
| 3 | `<sapd-home>/pure/sig_template.hex` (shipped next to the binary) |
| 4 | the compiled-in reference shell |

`<state>` is `SAPD_STATE`, else `SAPD_HOME`, else `HOME` (the boot job sets it
on iOS; the Android panel sets it to its app directory), else the binary's
sibling `sapd-home`, else the temporary directory — `src/signer.rs`,
`state_root`.

On a device that is not the reference snap, drop its shell at (2). A shell is
just a file, so this is a copy, not a command:

```sh
# from any 501-byte signature of that device (X-Apple-ActionSignature, a saved
# reply, …): writes <state>/pure/sig_template.hex with sig[17..33) zeroed
sapd pure capture <501-byte-signature-hex>
sapd pure capture reply.bin --out /private/var/hakios_sapd/sapd-home/pure/sig_template.hex
```

Verified against the reference snap: capturing `sign 41` reproduces the
package's own `data/sig_template.hex` byte for byte.

What is *not* modelled: `shell = f(device, setup reply)`. The 485 bytes were
measured from one session (package boundary B5), so a different device or
CommerceKit version needs its own shell — the chain cannot derive it, and
nothing in this crate pretends to. Two devices, one snap: same shell.

## Checking it

```sh
cargo test                       # 9 reference vectors + shell/state tests
sapd pure selftest               # the chain's own 19-payload selftest
sapd pure sign 41                # 1002 hex chars = 501 bytes
sapd sign 41                     # same, through the service's signer
```

Measured on this tree (host, 2026-12-24):

| check | result |
|---|---|
| `cargo test` | 19 passed, 0 failed (`[实测]`) |
| `chain_reproduces_every_reference_vector` | 9/9 payloads byte-identical to `data/vectors.json` (`[实测]`) |
| `sapd pure sign 41` vs `sapd-pure/bin/sapd_full.exe sign 41` | 501/501 bytes identical (`[实测]`) |
| `POST /sign` 0x41 / 0x4142 through a default `sapd serve` | 501 bytes, 501/501 identical to the reference (`[实测]`) |
| `sapd pure capture` on `sign 41` | equals `data/sig_template.hex` (`[实测]`) |
| `sapd pure selftest` | `selftest: OK 19 个 payload × 501/501`, first bad layer `none`, exit 0 (`[实测]`) |
| a device whose shell is not the compiled one | needs the file at (2); the chain cannot mint it (`[未闭合]`) |

## Boundaries

- **Payload length.** `0..=33` bytes is the verified band. `34..=39` produces
  bytes but has no reference vector; `>= 40` re-whitens the salt slots and the
  chain's entry assumption stops holding. `Signer::sign` signs any length and
  logs a warning outside the band (`pure::sign_strict` errors instead).
- **The 40-byte blob** is a mirror constant inside the chain; nothing to
  configure.
- **The shell** is per device / CommerceKit version — see above.
- **Straight-line variant** (`sapd_pure.exe`, 23.8 MiB, only the recorded
  payload length) is not integrated: the formula version is the general one.

## Files

| path | role |
|---|---|
| `src/pure/mod.rs` | `PureSigner` (shell in, 501 bytes out), `SignOutcome`, `selftest()`, band constants |
| `src/pure/algo.rs` | the 13 layers, per-stage ledger, reference tables |
| `src/pure/w1_round.rs` | `F` and the 64-round expansion |
| `src/pure/sign.rs` | the 501-byte shell, `assemble` / `assemble_with` / `digest_of` |
| `src/pure/chain.rs` | end-to-end driver (`sign`, `sign_with`, `selftest`) |
| `src/pure/sig_template.hex` | the compiled-in shell (reference snap) |
| `src/pure/vectors.rs` | the 9 `payload → 501B` reference vectors the tests compare against |
| `src/signer.rs` | `Signer` — resolve the shell (`state_root`), sign |
| `src/main.rs` | `serve`, `sign HEX`, `pure selftest|sign|capture` |
| `src/service.rs` | the HTTP surface on `127.0.0.1:8099`, warm-up, log lines |
| `scripts/build-sapd.sh` | host + android cargo build, nothing else |
