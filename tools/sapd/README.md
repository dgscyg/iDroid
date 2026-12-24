# tools/sapd

The App Store's storefront-signing service, in Rust. It listens on
`127.0.0.1:8099` and signs the App Store / Weather chain's requests so the
catalog can be browsed without an Apple ID.

One engine, no native dependencies: the SAP signature as a closed-form
computation over the payload (`src/pure/`, 13 layers of 32-bit arithmetic). No
emulator, no Apple binaries, no asset cache, no setup handshake, no network, no
build script — `cargo build` is the whole build, and the boot job is the whole
install. Details, the shell file and the boundaries: `PURE_BACKEND.md`.

Subcommands (none needed for a normal boot): `sapd serve` (the HTTP service,
default), `sapd sign HEX`, `sapd pure selftest`, `sapd pure sign HEX`,
`sapd pure capture SIG [--out FILE]` (turn a 501-byte signature into a shell
file).

**Boundary: it signs, it does not decrypt or bypass.** Apple's servers decide
what a signature may buy; content/install/streaming stay server-gated.

Credit: the protocol shape and the original port are
`github.com/majd/ipatool/v2@v2.7.0` `internal/sap` (MIT); the signature itself is
this project's own reverse-engineering output (`src/pure/`, NOTICES.txt).
