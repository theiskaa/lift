# Lift

![macOS 13+](https://img.shields.io/badge/macOS-13%2B-lightgrey) ![Apple silicon and Intel](https://img.shields.io/badge/Mac-Apple%20silicon%20%2B%20Intel-lightgrey) ![MIT](https://img.shields.io/badge/license-MIT-green)

Lift builds iOS apps on your Mac. Preview what will run, let Xcode create the archive, and send that exact build to TestFlight when you’re ready. The terminal and local browser dashboard share the same projects, build logs, and upload receipts.

## Install

Requires macOS 13 or later. The release contains one universal executable for Apple silicon and Intel.

```sh
curl --proto '=https' --proto-redir '=https' -fsSL https://github.com/theiskaa/lift/releases/download/v0.1.0/install.sh | sh
```

The installer verifies the archive checksum and code signature, places Lift in `~/.local/bin`, and registers its agent skill for Codex and Claude Code. It runs as your user. If your shell can’t find `lift`, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile. To build apps, install Xcode with the iOS SDK. Flutter projects also need their configured Flutter SDK.

The curl URL becomes available when the 0.1.0 release is published. From a source checkout, you can install today with `cargo install --path . --locked`, then run `lift skill install`.

## First build

Open the dashboard, choose the folder containing your apps, and select **Preview build**. **Start build** saves the archive on this Mac. You can close the browser while it runs.

```sh
lift ui
```

For an app you haven’t configured, run `lift init` in its repository. Review the detected scheme, run `lift init --apply`, and configure the project’s release checks before committing `lift.toml`. Lift can also import an existing Codemagic workflow.

Prefer the terminal? From a configured checkout:

```sh
lift build --dry-run       # Show the steps
lift build                 # Create and verify the local archive
lift run ls                # Find its run ID
lift testflight --from ID  # Upload that archive when you're ready
```

## Coding agents

With the curl install, start a new Codex or Claude Code session and ask it to *preview this app’s next iOS build with Lift*. The skill reads its instructions from the installed CLI, so it knows which commands that version supports. Run `lift skill show` to read the same guide, `lift skill install` to register it after a source or Homebrew install, or `lift skill remove` to remove the entries. The standalone plugin is also included in the repository. [Agent plugin](agent-plugin/README.md)

## Projects and releases

Use `lift ls` to see saved apps, `lift doctor` to check a checkout, and `lift run logs ID --follow` to follow a build. Lift keeps records in `~/Library/Application Support/Lift`. Your project’s `lift.toml` defines the scheme, versioning policy, checks and credential references. Apple signing keys stay on your Mac.

The guide covers project discovery, Codemagic migration, Flutter builds, receipt recovery, tester groups and App Review. [Lift guide](docs/guide.md) · [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE)
