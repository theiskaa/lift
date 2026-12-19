# Lift

Lift builds and checks iOS release archives on your Mac. It keeps each inspected archive with its source commit, build number and verification seal. Native projects use Xcode. Flutter projects also need the Flutter SDK. Use a full Xcode installation with the iOS SDK for builds.

## Install from this checkout

```sh
cargo install --path . --locked
lift
lift help
```

Lift uses release version `0.1.0`. The Git commit identifies a particular revision.

## Terminal workspace

Run `lift` to open the TUI. `lift tui` opens the same view, including over SSH. `lift help` and `lift --help` print the command reference. Bare `lift` also prints help when input or output is redirected.

Choose a project, press Enter for its runs, then Enter again to see a check’s live phase timeline or an imported upload receipt. Wide terminals show the views side by side. Narrow terminals follow the current selection. A checkout with a manifest opens on its own project. Use `lift --project ID` to open another saved project, including one with only imported receipts.

| Keys | Action |
|---|---|
| ↑/↓ or j/k, Enter, Esc | Move, open the selection, go back |
| / | Filter projects by name, bundle or ID |
| a, l | Add a projects folder or locate the selected project’s checkout |
| r, d, i | Refresh discovery, inspect scan results or preview a Codemagic workflow |
| c | Choose a checkout and confirm a local check |
| v | Verify the selected checked archive against its recorded seal |
| x | Request cancellation of the selected running check |
| ?, q | Show keys or quit the workspace |

Closing the workspace detaches from its worker. Reopen Lift or use `lift status RUN --follow` to reconnect. An explicit `lift cancel RUN` or confirmed **x** asks the worker to stop at its next phase boundary. The current tool can take time to finish. The timeline records both the request and the outcome.

## Set up a project library

```sh
lift projects add ~/dev/projects
lift projects
lift init --project ~/dev/projects/my-app
lift init --project ~/dev/projects/my-app --apply
lift doctor --project ~/dev/projects/my-app
```

Choose a root once. Each `lift projects` or `lift projects scan` refreshes its saved roots, groups checkouts by the ID in `lift.toml`, and lists Codemagic files available to import. Scans support nested apps, skip hidden directories and build caches, and leave directory symlinks alone. Put an empty `.liftignore` in a directory to skip its subtree. Unmounted checkouts remain in the library. Use `lift projects locate ID PATH` to reconnect one after a move.

`init` previews a manifest using the Xcode project, shared archive schemes and Release settings. Use `--container` and `--scheme` when a repo contains multiple apps. Supply `--team` or `--bundle` if an xcconfig supplies those values dynamically. `--apply` creates the manifest and registers the checkout. Set the gate for your app and commit the manifest. `doctor` reports the local tools, scripts, version pin, signing references and checkout conditions that need attention. For a separately stored manifest, supply `--checkout PATH` to doctor.

Use the short ID from `lift projects` with `lift projects show ID` for its full UUID, destination, and checkout paths. Use `--project ID` to select a saved project. With multiple available checkouts, run inside one or choose its path. History is available by ID while the source folder is offline. To combine two IDs for the same Apple team and app, preview `lift projects merge OLD --into ID`, then repeat with `--apply`. Both IDs continue to find the original run and upload records.

## Import a Codemagic workflow

```sh
lift import codemagic --workflow ios-testflight
lift import codemagic --workflow ios-testflight --apply
lift doctor
```

The preview reads the selected workflow from disk. Add `--ref REF` to read a historical Git revision. For example, from the Lift repository:

```sh
lift import codemagic --project ../opentranscribe --ref 292fadd --workflow ios-testflight
```

The report identifies the source settings and script positions it translated and lists local setup and review items. The importer keeps exact Flutter pins and recognized repo commands. Original shell, cloud credentials, triggers and publishing settings stay in the source YAML. Resolve each item under `migration.review` in the resulting manifest before running a release check. For a project configured entirely through the Codemagic Workflow Editor, use `lift init` and supply the local scripts.

`--apply` writes the manifest and its import baseline together. Reimporting identical YAML preserves local edits. When upstream settings change, Lift compares the prior proposal, your manifest, and the new proposal. Conflicting fields appear in the preview. Choose `--keep-local FIELD` or `--take-import FIELD` for each conflict and apply again. Automation can supply `--expect-source HASH --expect-target HASH` from the JSON preview to require the same inputs.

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

`lift runs` shows all projects when called outside a project. Within a project it shows that app’s history. Open a row with `lift status ID`. Checks have short hexadecimal IDs and imported upload receipts have IDs such as `r2`. Full check UUIDs also work with status and verification. An imported receipt records the upload. Apple processing and tester availability require separate evidence.

History lives in `~/Library/Application Support/Lift/history.sqlite3`. Set `LIFT_HOME` to use another directory. Terminal output is human-readable. Redirected output and `--json` produce JSON. Use `--human` to pipe the formatted view and `NO_COLOR=1` for monochrome terminal output.

## Development

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

See the [implementation status and roadmap](PLAN.md#implementation-status) for dashboard integration, delivery and distribution. The [interactive dashboard design](design/index.html) uses simulated runs.
