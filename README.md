# Lift

Lift builds and checks iOS release archives on your Mac. It keeps each inspected archive with its source commit, build number and verification seal. Native projects use Xcode. Flutter projects also need the Flutter SDK. Use a full Xcode installation with the iOS SDK for builds.

## Install from this checkout

```sh
cargo install --path . --locked
lift --help
```

## Check a TestFlight build

From a clean checkout containing a committed `lift.toml`:

```sh
lift testflight --check
lift testflight --check --detach
lift status RUN_ID --follow
lift verify RUN_ID
lift runs
```

The first two commands are alternatives. By default Lift follows the worker and prints each phase. With `--detach` it returns the run ID as soon as the worker records it. Closing the terminal during a check leaves the worker running. `lift status RUN_ID` shows its events, result, and archive path. `lift verify` recomputes the saved archive’s SHA-256 tree digest, including paths, executable modes, file contents and symlink targets. This release stops after inspection and sealing.

To use a manifest kept outside the app checkout:

```sh
lift testflight --check --project examples/echo --checkout ../porthole
lift testflight --check --project examples/opentranscribe --checkout ../opentranscribe
```

The examples include the app-specific inspection hooks alongside the manifests. Echo also needs its maintainer’s `internal/scripts/check.sh`. Keep its checkout under your home directory. Its Swift fixture test compares absolute paths and fails under the macOS temporary directory, where Foundation uses both `/var` and `/private/var` for the same files. OpenTranscribe uses its existing local Apple build-number helper and signing profile. In a fresh app, set `build.project` or `build.workspace`, the shared scheme, a numbering policy, the Apple team and bundle ID, and `release.gate`. See the [native manifest](examples/echo/lift.toml) and [Flutter manifest](examples/opentranscribe/lift.toml).

**Build numbers.** `git-count` requires full Git history and checks for collisions against imported uploads and earlier checks. With `remote-next`, the repo’s `release.latest` command prints the highest remote integer build number. Supply zero only for a confirmed empty destination. Lift reserves one more than the highest remote, local upload or reservation under a SQLite transaction. A failed check can leave a gap. `--request-id UUID` makes a retried start return the same run. Every independent start gets a fresh request ID.

**Build inputs.** Commands are arrays of arguments and run from the checkout. `{manifest}` expands to the folder containing `lift.toml`. A native gate can use local maintainer tools. List nonsecret scripts or lockfiles under `release.inputs` to fingerprint them before the gate and verify them again before sealing. Flutter preparation and archiving use a private clone of the selected commit. Its generated settings and temporary defines are removed at completion. The optional `release.env_file` supports dotenv assignments and process environment values take priority. The latest-build and inspection hooks receive their declared inputs. Use `latest_optional_env` for an override that the latest-build helper can default, such as a key directory. Dart defines travel through a private file. Tool output is suppressed. Lift records phase names, timings from event timestamps, and exit statuses. An inspecting hook may return a configured warning code (10–63) to record the corresponding manifest message.

**Recovery.** Lift holds a lock for the checkout while a check runs. After an unexpected worker exit, the active tool retains that lock until it finishes. A status lookup or the next check can then mark the old run interrupted and clean its private scratch directory. Start a new check to rebuild an interrupted archive. A completed archive stays in `runs/RUN_ID/Release.xcarchive` under the Lift data directory.

## Inspect an archive

```sh
lift inspect path/to/App.xcarchive
lift inspect path/to/App.xcarchive --project path/to/checkout
```

Lift reads the main app and every direct `.appex` in its `PlugIns` directory. It checks the archive’s bundle ID, version and build against the payload, compares extension versions and build numbers with the app, and matches each executable’s UUIDs to its dSYM for every architecture. A successful inspection prints the matched UUIDs. This command reads the archive locally.

A project manifest can also declare the expected team, bundle ID, and exact set of extensions. Use `[inspect].version` or `[inspect].build` with string values to check a specific release. Lift finds the nearest ancestor `lift.toml`. Use `--project` to select another manifest or its containing folder. The [Echo](examples/echo/lift.toml) and [OpenTranscribe](examples/opentranscribe/lift.toml) manifests work with the archives in their respective checkouts.

## Import and view upload receipts

```sh
lift import history path/to/uploads.tsv --project path/to/checkout
lift import history path/to/uploads.tsv --project path/to/checkout --apply
lift runs
lift runs --project path/to/checkout --json
```

The first command previews additions, enriched receipts, and existing entries. Applying records the entire file in one SQLite transaction. Rerunning the import preserves existing run IDs. Contradictory receipts produce an error naming the source row. Both legacy header orders are supported. The importer retains the original local timestamp and all contributing source locations. A recorded IPA path can be missing on this Mac.

`lift runs` shows all projects when called outside a project. Within a project it shows that app’s history. An imported receipt records the upload. Apple processing and tester availability require separate evidence.

History lives in `~/Library/Application Support/Lift/history.sqlite3`. Set `LIFT_HOME` to use another directory. Terminal output is human-readable. Redirected output and `--json` produce JSON.

## Development

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

The [implementation plan](PLAN.md) covers project discovery, the Codemagic importer, distribution and the TUI. The [interactive dashboard design](design/index.html) uses simulated runs.
