# Contributing to Lift

Clone the repository on a Mac with rustup and the Xcode command-line tools. Cargo uses the toolchain pinned in `rust-toolchain.toml`.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run -- ui
```

Set `LIFT_HOME` to a temporary directory to work with an isolated library. Integration tests use disposable projects and fake release tools. For dashboard work, check keyboard navigation, a phone-sized viewport, and both color schemes. Pull requests should describe the user-visible change and how it was tested.

## Packaging 0.1.0

Install the two target libraries for the pinned toolchain, then generate and test the release in a fresh output directory:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
mkdir -p target
out=$(mktemp -d "$PWD/target/release-check.XXXXXXXX")
scripts/package-macos "$out"
scripts/test-installer "$out"
scripts/test-package-macos "$out"
```

Packaging produces a universal archive containing Lift and its license, a SHA-256 checksum file, a Homebrew formula, and a self-contained `install.sh` pinned to that exact archive. The default binary is ad-hoc signed. Set `LIFT_SIGN_IDENTITY` to use a signing identity available in your keychain. The workflow does not notarize builds.

Run the packaging workflow manually to inspect artifacts without making a release. When the source and public distribution are approved, tag the approved commit `v0.1.0`. The tag workflow runs the checks and attaches the tested files to a **draft** GitHub Release. Review the assets, make sure the repository is publicly accessible, then publish the draft. The installer URL in the README resolves once that release is public.
