# Lift

Lift inspects iOS release archives and keeps a local history of uploaded builds. This first version supports native Xcode and Flutter archives. It runs on macOS with Xcode command line tools.

## Install from this checkout

```sh
cargo install --path . --locked
lift --help
```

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

The [implementation plan](PLAN.md) covers checks, release workers, signing, delivery and the TUI. The [interactive dashboard design](design/index.html) uses simulated runs.
