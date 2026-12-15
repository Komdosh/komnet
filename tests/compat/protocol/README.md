# Signed protocol fixtures

`v2.fixture` contains seven records captured from the reference at
`9777e30471413235f4e1c09dad0b36772ddedaf8`. Each has the input bytes, the
canonical payload from `canonicalForm` and the file bytes from
`serializeMessage`. The reference core signed the messages with `signMessage`
and a disposable Ed25519 key. Only the public key is retained. The folded input
uses an equivalent YAML spelling to check reading and re-emission separately.

Run `cargo test --locked -p komnet-protocol --test interop` with OpenSSH on
PATH. The test verifies the reference signatures against the Rust payloads.
It also generates a fresh key in a temporary directory, signs the Rust
payloads, and verifies against the recorded reference bytes. Adding an extra
newline must invalidate each signature.

During the migration, the reference parser also read all seven Rust-signed files
and OpenSSH verified its canonical output. The reference async verification
helper itself waited for stdin beyond a three-second timeout on Node 26.15.
The test supplies the payload through a file descriptor and checks the verifier
exit code directly. This proves wire compatibility independently of that
legacy subprocess issue.
