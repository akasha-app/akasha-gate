# Release Gate

From the root of a clean checkout, enter `nix develop` and run `just ci`.
This builds a test archive in `dist/`, extracts it, and checks the version
and the skill. The test archive uses the development toolchain. Never
upload it.

Keep the package version at `0.0.0`. Choose a new tag such as `v0.3.0` on a
commit with green CI. Review the archive and dependency licenses before
publishing. Write release notes by hand and publish a GitHub Release.
Pushing a tag alone does not start distribution.

GitHub builds the archives for Linux on x86_64 and ARM64 with rustup, and
the one for Apple Silicon on Linux in `nix develop .#cross`. A Mac then
signs that archive and starts the program in it before anything is attached.
The tag supplies the version in temporary copies of the
manifests. The Nix job checks the tagged GitHub source archive. After all
builds pass, the upload job attaches the tarballs and their SHA-256 files. A
failed job can leave a published release without assets. Rerun the workflow
to replace the assets without changing the notes.

Verify each checksum and compare `akasha-gate --version` with the tag
without its leading `v`. Check that the archive holds the skill and no
keys, records or databases. The checksums detect corruption. They do not
authenticate the publisher. No crates are published.

## Homebrew

With the archives attached, the workflow dispatches to
[akasha-app/homebrew-tap](https://github.com/akasha-app/homebrew-tap), whose
own workflow moves `Formula/akasha-gate.rb` to the tag and its checksums.
Pre-releases reach it too. A tag with a suffix, such as `v0.5.0-rc.1`,
does not.

The job needs the organization secret `HOMEBREW_TAP_DISPATCH_TOKEN`, a
fine-grained token that may write the contents of the tap and nothing else.
Without it the job fails and the release keeps its archives. Rerun that job
once the secret is there.

## macOS signing

The macOS release job runs in the GitHub `release` environment. Grant this
repository access to the two organization secrets for signing. Set
`MACOS_SIGNING_P12` to the base64-encoded PKCS#12 and
`MACOS_SIGNING_PASSWORD` to its password. Only the signing step receives
these values. It adds a disposable keychain to the runner's search list,
signs the staged executable as `app.akasha.gate`, and verifies the extracted
binary against the certificate and identifier. A missing identity fails the
release.

For a local rehearsal, set `MACOS_SIGNING_IDENTITY` to the existing
certificate's 40-digit SHA-1 identity hash in the login keychain. Run
`bash scripts/sign-macos.sh dist/akasha-gate-v0.0.0-ci-aarch64-apple-darwin.tar.gz`
after `just package`. The script replaces that archive after verification.
The self-signed certificate provides identity continuity. It does not
provide Apple notarization or automatic Gatekeeper trust. Nix and ordinary
CI builds receive no release signing keys.
