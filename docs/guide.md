# Lift guide

## First build

Run `lift` or `lift help` to see the commands. Inside a configured app repository, run:

```sh
lift build --dry-run        # preview the steps
lift build                  # create and verify an iOS archive on this Mac
lift testflight --from RUN  # upload the archive when you choose
```

For a new project, run `lift init` inside its repository, review the settings and run `lift init --apply`. Configure its checks and signing settings and commit the manifest before building. To see your apps together, run `lift projects add ~/dev/projects` and open `lift ui`.

## Local dashboard

`lift ui` opens the dashboard in your browser. Use **Choose folder…** to find apps on your Mac, or enter a path. Open **Library** to browse saved apps and watched folders. Switch projects with ⌘K or Ctrl+K. Click **Preview build** to see the steps. **Start build** begins the local build. Open a row under **Build history** to follow a build or read a receipt. A verified archive has a separate **Upload to TestFlight…** action that asks you to confirm its build number. Click **Close** or run `lift close` to stop the dashboard. Closing a browser tab leaves the dashboard available to reopen. Builds and deliveries keep running.

Use `lift ui --no-open` to print the private session URL without launching a browser. Keep the entire URL private. Close that session with `lift close`. The host serves the interface from the executable and listens on loopback.

## Set up a project library

```sh
lift project add ~/dev/projects
lift ls
lift project inspect ID
lift run ls --project ID
lift init --project ~/dev/projects/my-app
lift init --project ~/dev/projects/my-app --apply
lift doctor --project ~/dev/projects/my-app
```

Run `lift project` or `lift run` to see the available actions. `lift ls`, `lift list` and `lift project ls` list the same projects. Use `-q` for one ID per line, or `-q --short=false` for full IDs. Run history accepts the same list flags. Use `lift run inspect ID` to open a check or a saved upload receipt such as `r1`.

Choose a root once. Each `lift projects` or `lift projects scan` refreshes its saved roots, groups checkouts by the ID in `lift.toml`, and lists Codemagic files available to import. Scans support nested apps, skip hidden directories and build caches, and leave directory symlinks alone. Put an empty `.liftignore` in a directory to skip its subtree. Unmounted checkouts remain in the library. Use `lift projects locate ID PATH` to reconnect one after a move. The dashboard watches saved roots while open. If a manifest lives outside its source repo, save the pair once with `lift projects link ID --manifest PATH --checkout REPO`. Lift can then find that project when opened from its checkout.

`init` previews a manifest using the Xcode project, shared archive schemes and Release settings. Use `--container` and `--scheme` when a repo contains multiple apps. Supply `--team` or `--bundle` if an xcconfig supplies those values dynamically. `--apply` creates the manifest and registers the checkout. Set the gate for your app and commit the manifest. `doctor` reports the local tools, scripts, version pin, signing references and checkout conditions that need attention. For a separately stored manifest, supply `--checkout PATH` to doctor.

Use the short ID from `lift projects` with `lift projects show ID` for its full UUID, destination, and checkout paths. Use `--project ID` to select a saved project. With multiple available checkouts, run inside one or choose its path. History is available by ID while the source folder is offline. To combine two IDs for the same Apple team and app, preview `lift projects merge OLD --into ID`, then repeat with `--apply`. Both IDs continue to find the original run and upload records.

## Import a Codemagic workflow

```sh
lift import codemagic --workflow ios-testflight
lift import codemagic --workflow ios-testflight --apply
lift doctor
```

After adding a folder, open **Project library** in the dashboard to choose a discovered workflow. Review the translation, target file and any conflicts. Choose **Write manifest** to apply the preview. A changed source or target requires a fresh preview. Use the CLI to resolve individual conflicting fields.

The preview reads the selected workflow from disk. Add `--ref REF` to read a historical Git revision. For example, from the Lift repository:

```sh
lift import codemagic --project ../opentranscribe --ref 292fadd --workflow ios-testflight
```

The report identifies the source settings and script positions it translated and lists local setup and review items. The importer keeps exact Flutter pins and recognized repo commands. Original shell, cloud credentials, triggers and publishing settings stay in the source YAML. Resolve each item under `migration.review` in the resulting manifest before running a release check. For a project configured entirely through the Codemagic Workflow Editor, use `lift init` and supply the local scripts.

`--apply` writes the manifest and its import baseline together. Reimporting identical YAML preserves local edits. When upstream settings change, Lift compares the prior proposal, your manifest, and the new proposal. Conflicting fields appear in the preview. Choose `--keep-local FIELD` or `--take-import FIELD` for each conflict and apply again. Automation can supply `--expect-source HASH --expect-target HASH` from the JSON preview to require the same inputs.

## Check a TestFlight build

From a clean checkout containing a committed `lift.toml`:

```sh
lift testflight --dry-run
lift testflight --check
lift testflight --check --detach
lift status RUN_ID --follow
lift verify RUN_ID
lift runs
```

A dry run reads the manifest and describes the configured phases through delivery. Add `--check` to preview only the local build, or use `--from RUN_ID --dry-run` to preview the next action for a checked archive. It skips tool execution, build-number reservation and archive creation. Use `doctor` for prerequisite checks. Choose foreground or detached mode for an actual build. By default Lift follows the worker and prints each phase. With `--detach` it returns the run ID as soon as the worker records it. Closing the terminal during a check leaves the worker running. `lift status RUN_ID` shows its events, result, and archive path. `lift verify` recomputes the saved archive’s SHA-256 tree digest, including paths, executable modes, file contents and symlink targets.

To build from a separately stored manifest, pass `--project` and `--checkout`. Use `lift projects link` to remember the pair for future builds.

The corresponding CLI checks are:

```sh
lift testflight --check --project examples/echo --checkout ../porthole
lift testflight --check --project examples/opentranscribe --checkout ../opentranscribe
```

The examples include the app-specific inspection hooks alongside the manifests. For Echo, [provision its gate from a maintainer checkout](../examples/echo/README.md). Keep its checkout under your home directory. Its Swift fixture test compares absolute paths and fails under the macOS temporary directory, where Foundation uses both `/var` and `/private/var` for the same files. OpenTranscribe uses its existing local Apple build-number helper and signing profile. In a fresh app, set `build.project` or `build.workspace`, the shared scheme, a numbering policy, the Apple team and bundle ID, and `release.gate`. See the [native manifest](../examples/echo/lift.toml) and [Flutter manifest](../examples/opentranscribe/lift.toml).

**Build numbers.** `git-count` requires full Git history and checks for collisions against imported uploads and earlier checks. With `remote-next`, the repo’s `release.latest` command prints the highest remote integer build number. Supply zero only for a confirmed empty destination. Lift reserves one more than the highest remote, local upload or reservation under a SQLite transaction. A failed check can leave a gap. `--request-id UUID` makes a retried start return the same run. Every independent start gets a fresh request ID.

**Build inputs.** Commands are arrays of arguments and run from the checkout. `{manifest}` expands to the folder containing `lift.toml`. A native gate can use local maintainer tools. List nonsecret scripts or lockfiles under `release.inputs` to fingerprint them before the gate and verify them again before sealing. Flutter preparation and archiving use a private clone of the selected commit. Its generated settings and temporary defines are removed at completion. The optional `release.env_file` supports dotenv assignments and process environment values take priority. The latest-build and inspection hooks receive their declared inputs. Use `latest_optional_env` for an override that the latest-build helper can default, such as a key directory. Dart defines travel through a private file. Tool output is suppressed. Lift records phase names, timings from event timestamps, and exit statuses. An inspecting hook may return a configured warning code (10–63) to record the corresponding manifest message.

**Recovery.** Lift holds a lock for the checkout while a check runs. After an unexpected worker exit, the active tool retains that lock until it finishes. A status lookup or the next check can then mark the old run interrupted and clean its private scratch directory. Start a new check to rebuild an interrupted archive. A completed archive stays in `runs/RUN_ID/Release.xcarchive` under the Lift data directory.

## Deliver a checked build

```sh
lift testflight --from RUN_ID            # export, validate and upload the checked archive
lift delivery status RUN_ID
lift delivery processing RUN_ID          # read the remote build and beta state
```

For a new build and delivery in one command, run `lift testflight`. Add `--detach` to return the run ID immediately. `lift testflight --check` stops with a local archive. Follow either operation with `lift status RUN_ID --follow`. Use `lift logs RUN_ID --follow` for live events, `--step STAGE` to filter, or `--after SEQ` to resume. JSON log streams emit one event per line.

Delivery checks the archive seal, allowed release branch, exported IPA content, signing and Apple validation. A failed validation can be retried with the same verified IPA. Once upload begins, Lift saves the intent before contacting Apple. A missing acknowledgment leaves the outcome uncertain. Use `lift delivery reconcile RUN_ID` to recover the available evidence. An inconclusive result remains visible and blocks a second upload. The processing command distinguishes an acknowledged upload from a processed build.

For delivery, configure the credential references in `build.provisioning` or set `LIFT_ASC_KEY_ID`, `LIFT_ASC_ISSUER_ID` and `LIFT_ASC_KEY_PATH`. Apple API queries use those environment variables or `LIFT_ASC_TOKEN`. Keep the key outside the repo.

## Manage a delivered build

The commands below preview their changes. Tester settings require a processed build. App Review requires an acknowledged, processed build and an existing editable App Store version with its metadata prepared in App Store Connect.

```sh
lift delivery beta RUN_ID --group "Internal QA" --locale en-US --notes-file what-to-test.txt
lift appstore --from RUN_ID --version 1.2.0 --metadata existing --release manual
lift tag --from RUN_ID --name ios/1.2.0 --notes release-notes.md
```

Add `--apply` to update tester groups or notes. The checked manifest may supply defaults through `testflight.groups` and `testflight.what_to_test`. For App Review, choose `manual` or `automatic` and add `--submit` to submit. For tagging, `--apply` creates a local tag at the delivered commit. The default tag is `ios/VERSION` and notes default to the delivered commit’s changelog. To draft a GitHub release, first push the matching tag yourself, then include `--github-draft OWNER/REPO --apply`.

## Inspect an archive

```sh
lift inspect path/to/App.xcarchive
lift inspect path/to/App.xcarchive --project path/to/checkout
```

Lift reads the main app and every direct `.appex` in its `PlugIns` directory. It checks the archive’s bundle ID, version and build against the payload, compares extension versions and build numbers with the app, and matches each executable’s UUIDs to its dSYM for every architecture. A successful inspection prints the matched UUIDs. This command reads the archive locally.

A project manifest can also declare the expected team, bundle ID, and exact set of extensions. Use `[inspect].version` or `[inspect].build` with string values to check a specific release. Lift finds the nearest ancestor `lift.toml`. Use `--project` to select another manifest or its containing folder. The [Echo](../examples/echo/lift.toml) and [OpenTranscribe](../examples/opentranscribe/lift.toml) manifests work with the archives in their respective checkouts.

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
