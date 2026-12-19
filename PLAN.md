# Lift

Lift builds and checks iOS release archives on a Mac. The CLI and TUI share a run history and control the same detached worker. This plan tracks the remaining work to ship checked archives to Apple and control runs from a local web dashboard. The [dashboard prototype](design/index.html) uses sample data and runs directly in a browser.

## Implementation status

| Milestone | Working today | Remaining |
|---|---|---|
| 1 · Inspect and inventory | Archive inspection, SQLite history, idempotent receipt imports, project and run listings | |
| 2 · Check a release | Detached native and Flutter checks, persistent phase events, sealed archives, verification and recovery. Local acceptance recorded Echo build 2378 and OpenTranscribe build 37 as checked. | A portable tracked gate for a fresh Echo checkout remains an app-level decision. |
| 3 · Find and migrate | Saved folders, scan on launch or request, nested manifests, worktree grouping, locate and explicit merge, init/doctor, Codemagic preview/apply and three-way configuration merge | Continuous filesystem watching |
| 4 · Control runs | CLI and Ratatui workspace share checks and receipts. Launch, inspect events, detach, reconnect, request cancellation and verify a seal. The TUI also previews discovered Codemagic workflows. | Rust-hosted localhost dashboard, open/focus/close lifecycle, web event replay, and browsable sanitized step logs. The HTML design uses sample data. |
| 5 · Deliver TestFlight | Historical upload receipts can be inspected. | IPA export and validation, upload from a checked archive, receipt reconciliation and Apple processing state |
| 6 · Promote and distribute | Install from the source checkout with Cargo. | App Store promotion, release packaging, public binaries/Homebrew and clean-Mac acceptance |

Lift’s release version stays at `0.1.0`. Git commits distinguish revisions.

## Where to start

Build `lift inspect <archive> --project <checkout>` and `lift runs` first. Give them the two apps that have already shipped. Echo 0.1.0 (2377) exercises native Xcode. OpenTranscribe 0.6.0 (35) exercises Flutter, a signed framework, and a Live Activity extension. Both archives and the corresponding IPAs exist in the sibling repos’ `dist/` directories. Use local copies for acceptance and small synthetic fixtures in the Lift test suite.

The first merge is complete when a reopened process can identify both app bundles, expected extensions, versions, build numbers and dSYM matches, and can show the three historical upload receipts. An old receipt proves an upload. Only a new Lift check can produce a run eligible for `--from`. The next merge can then implement `lift testflight --check` against a concrete contract.

## From install to first check

- Ship a prebuilt macOS binary through a Homebrew tap and a downloadable release. Publish the supported Mac architectures and test installation outside the developer checkout. A public install from the current private repo requires a public artifact channel. The Rust binary embeds the HTML, CSS and JavaScript and uses the system webview. Users install one executable.
- Bare `lift` and `lift tui` open the terminal workspace, including over SSH. Outside an interactive session bare `lift` prints help. `lift help` and `lift --help` always print the command reference. The planned `lift ui` opens or focuses the local dashboard. A direct release command stays in the terminal. A window opens on demand.
- Choose a projects folder once. Show saved projects immediately. Discover manifests in the background. A fresh repo can run `lift init` to confirm a detected scheme and write its own manifest. A Codemagic repo can preview an import instead.
- `lift doctor` checks the selected app’s gate, manifest, tools, build-number source, signing profile and declared local inputs. Report what is missing, which phase needs it, and how to supply it. Echo’s gate is gitignored today. Either provide a tracked gate with equivalent checks or configure the maintainers’ local copy. A fresh clone reports the missing dependency. OpenTranscribe already tracks its gate and dependency fetcher.

## Project model and storage

| Object | Identity and ownership |
|---|---|
| Project | A stable ID written once into versioned `lift.toml`. The app owns its display name, release policy, checks and config. |
| Checkout | Canonical manifest path, project ID and current Git worktree. Two worktrees can share a project while keeping separate checkouts. Each run names the one used. |
| Destination | Apple team, platform and main bundle ID. The reservation also records marketing version and numbering policy. All local projects releasing the same app coordinate here. |
| Run | Immutable ID, source commit, checkout, release mode, config snapshot, tool versions, timestamps and checked artifact identity. Store app/version/build and retain that snapshot after renames or project merges. |
| Step, event and artifact | Ordered events with increasing sequence, step attempts and outcomes, sanitized logs, file paths and checksums. Delivery receipts and remote processing states are separate records. |

Keep SQLite plus private per-run directories under `~/Library/Application Support/Lift/`. Store searchable metadata and transitions in SQLite, large archives/IPAs and sanitized logs as files. Stage files in the run directory, verify them, rename into place, then commit the checkpoint. Recover leftover staging files and interrupted transitions at startup. Store credential references in manifests and resolve them from a local profile, protected file or Keychain.

A scan walks saved roots, deduplicates overlapping paths, supports nested manifests and prunes VCS internals, dependency caches and build outputs. Avoid following directory symlinks recursively. Watch for relevant changes while a frontend is open and rescan on launch or request. Discovery reads config and never executes hooks. A missing volume marks a checkout unavailable. **Locate folder** reconnects it. Imported history survives moves and unmounts.

**Merging projects.** Two checkouts carrying the same project ID are grouped automatically. Two distinct IDs with similar names or remotes stay separate. For an accidental duplicate, preview an explicit registry merge showing destinations, checkouts and conflicting runs. Apply compatible merges in one transaction, retain the old ID as an alias and preserve original run provenance. Different Apple destinations or contradictory receipts need an explicit resolution. Renaming a project affects its display name. Git source merges stay with the developer’s existing Git workflow. Lift captures the resulting commit and rechecks it for release.

## Portable manifest

A proposed native configuration for Echo looks like this. `init` generates the ID. The gate below requires Echo’s maintainer checkout.

```toml
schema = 1
id = "4ff4f0cd-26ba-48d4-9586-94e94303392a"
name = "Echo"

[apple]
bundle = "dev.theiskaa.echo"
profile = "personal"

[build]
project = "Apps/Mobile/Echo.xcodeproj"
scheme = "Mobile"
number = "git-count"

[release]
branches = ["main", "feat/ipad"]
gate = ["sh", "internal/scripts/check.sh"]
```

The Apple profile supplies the expected team and credential references. Echo gets its marketing version from the selected target. For OpenTranscribe, select the Runner workspace, read the version from pubspec, use the Apple maximum numbering policy, list the expected extension, and prepare Flutter’s settings before the Xcode archive. Support project-specific preparation, inspection and post-release commands with an explicit working directory, argument list, declared inputs, and meaningful exit status. Pass the archive path and resolved release metadata to inspection hooks. Keep lists of debug symbols or app-specific usage descriptions with the app. Pin or fingerprint any ignored hooks and their declared inputs before reusing a gate result. Rerun the gate when its inputs cannot be identified.

## Release engine

| Phase | Required behavior |
|---|---|
| Preflight | Resolve a clean commit, config, expected targets, toolchain and required local inputs. Enforce the project’s allowed release line before shipping. Reserve the number atomically for the destination. Commit-count needs full history and a collision check. Apple-based numbering uses the numeric maximum across pages and local reservations. A successful empty account can use a configured starting number. A failed lookup is an error. |
| Gate and prepare | Run the repo gate, check the source still matches, then prepare dependencies and settings. Serialize builds that mutate the same checkout or use isolated staging. Only steps that need a secret receive it. Suppress untrusted sensitive output or filter it before terminal, event stream or disk. Clean up generated settings on success, failure and restart. |
| Archive and inspect | Run Xcode with the resolved scheme/configuration, expected number, and signing behavior. Check bundle identity, version, minimum OS, signatures, expected extensions, and required dSYMs. Run app checks. Seal the archive and its manifest, including symlink targets and content digests. `--check` stops here. OpenTranscribe can need Apple access during this phase. |
| Export and validate | On continuation, verify the sealed archive and destination eligibility. Export without version rewriting, inspect the resulting IPA including embedded extensions/profiles, hash it and validate it with Apple. An archive changed since inspection requires a new check. Resume a failed validation with the same verified IPA. |
| Upload and record | Persist upload intent and artifact identity before sending. Persist Apple’s receipt on acknowledgement. A lost reply or worker death can leave delivery unknown. Reconcile by destination, version, build and receipt where available. Keep ambiguous ownership pending while Apple processes the delivery. Retry only after resolving the previous attempt. |
| Distribution | Track Apple processing, rejection and actual tester availability separately. TestFlight groups, What to Test, Echo’s tag/GitHub release and subsequent App Store review are explicit actions on a recorded build. Store each action’s outcome independently. App Store submission uses the processed build, required version metadata and an explicit release policy. |

A full `lift testflight` follows all phases. `--from RUN` continues the checked run. A verified checkpoint determines the next step. Repeating the request from two clients claims at most one worker and upload attempt. A per-Mac reservation cannot coordinate an independent Mac or Codemagic, so recheck remote eligibility before delivery and show conflicts. In that case a fresh number requires a fresh checked archive. If the check ran on a nonrelease branch, the run can ship only when its exact commit satisfies current release policy.

## Rust implementation and process lifetime

Start with one Cargo package, a library and the `lift` binary. Group the library modules around project configuration and discovery, imports, release state, artifacts, Apple tools, and worker control. Keep CLI, TUI and web rendering at the edges. Use a typed command/query layer over the library. Keep Git, Xcode, Flutter, Apple and the clock behind narrow interfaces so failure tests can drive the real transition logic.

Every frontend uses the same operations to start, continue, cancel, query and subscribe. A start request carries an idempotency key. Claim the run and request in a transaction. A detached worker with a verifiable process identity owns its child process group and per-run lease. Keep durable event sequence numbers and a heartbeat. If the worker disappears, reconcile the checkpoint before claiming or restarting it. A user can cancel the local process group. During delivery, resolve what happened at Apple before reporting a definitive outcome.

The dashboard host binds an ephemeral loopback port and opens or focuses one system webview. Serve embedded assets, use an unguessable session capability and validate the origin of mutating requests. Stream sanitized events with SSE, and reconnect using the last event sequence. Closing the last dashboard window or calling `lift close` stops its HTTP listener. A TUI exit or CLI follow interruption detaches the viewer. These actions leave independent workers, run history and receipts available. A later frontend can open SQLite and reattach. The project scan and file watcher can stop while the UI is closed.

## Commands and TUI

| Intent | Command |
|---|---|
| Open, focus, close views | `lift`, `lift ui`, `lift tui`, `lift close` |
| Configure and diagnose | `lift init`, `lift doctor`, global `--project PATH\|ID` |
| Organize | `lift projects`, `lift projects add ROOT`, `lift projects scan`, `lift projects locate ID PATH`, `lift projects merge OLD --into ID [--apply]` |
| Import | `lift import codemagic --workflow NAME [--ref REF] [--apply]`, `lift import history FILE [--apply]` |
| Inspect and check | `lift inspect ARCHIVE`, `lift testflight --check` |
| Ship | `lift testflight`, `lift testflight --from RUN`. Long operations accept `--detach`. Later, `lift appstore --from RUN`. |
| Observe and control | `lift runs`, `lift status RUN [--follow]`, `lift logs RUN [--step STEP] [--follow]`, `lift cancel RUN` |

Resolve an explicit checkout first, then the closest ancestor manifest. Outside a project, show the library for global commands or name the selection a release command needs. Follow Atlas’s explicit help and JSON conventions. One result yields one JSON value. Following a stream yields NDJSON with a sequence and final status. Keep diagnostics on stderr, prompts out of noninteractive commands, and distinguish invalid invocation from operation failure through exit codes.

The TUI uses a project shelf. Enter on a project opens its runs, Enter on a run opens its steps, and Enter on a step opens the relevant log. Wide terminals show adjacent panes. Narrow ones preserve the current selection and use one pane. The contextual footer and help derive their actions from the same availability rules as the dashboard.

| Key | Action |
|---|---|
| ↑/↓ or j/k, Enter, Esc | Move selection, inspect it, return |
| /, ?, q | Filter the list, show keys, close the TUI |
| a, i | Add a folder, preview an import |
| c, s, x | Check the project, review a checked build for shipping, cancel the selected active run |

A wide TUI can show all three selections together. Here the selected row is a failed step in the design’s sample OpenTranscribe run. Enter expands its log.

```text
lift    Projects / OpenTranscribe / 36                             Local
────────────────────────────────────────────────────────────────────────
 Projects            Runs                  Steps
   Echo              › 36  Inspect failed    ✓ Preflight
 › OpenTranscribe      35  Uploaded          ✓ Gate
                                             ✓ Archive
                                           › × Inspect
────────────────────────────────────────────────────────────────────────
 Inspect   Expected xyz.opentranscribe.RecorderActivity in Runner.app
           Extension missing in archive.
────────────────────────────────────────────────────────────────────────
 ↑↓ move     enter log     esc back     / filter     ? keys     q close
```

Atlas’s CLI and monitor dispatch are the reference for command discovery and programmatic output. Its current bare terminal command prints help. Lift opens its TUI in an interactive terminal. The planned dashboard has its own explicit command. Hedos is the reference for shelf navigation, keyboard hints and state color.

## Codemagic and legacy migration

1. Read `codemagic.yaml` from disk or an explicit Git ref. Resolve YAML anchors and select a workflow. Parse scripts, environment, conditions, artifacts, signing and publishing without running any command. Keep source locations and ordering.
2. Mark each item as translated, retained as a repo command, needing local setup, or needing review. Convert only recognized operations with understood semantics. Preserve custom shell for inspection. A cloud-only path, arbitrary signing script, unsupported condition or trigger stays visible with its consequence. Unknowns that affect releases block shipping until resolved.
3. OpenTranscribe’s `292fadd:codemagic.yaml` is the acceptance case. The release workflow is manual. Automatic PR/push triggers belong to the separate credential-free workflow. Preserve that boundary and the pinned Flutter 3.50.0 setting. Its current local script permits a minimum version. Make that difference visible instead of silently relaxing the import. Map recognized Apple signing and numbering to local profiles, retain the pinned whisper fetch, and request local credentials by reference.
4. `--apply` checks source and target hashes, writes atomically, and records import provenance. Reapplying the same source is a no-op. For changed source, use the original generated snapshot, current manifest and new proposal for a three-way config merge. Preview both values for a conflict and avoid overwriting existing edits. A Workflow Editor-only app gets guided setup with the user’s scripts and credentials.
5. Import legacy history by header. Echo records build, version, commit, time, delivery. OpenTranscribe records time, version, build, commit, IPA path, delivery. Match destination plus receipt, reconcile missing receipt IDs with version/build/commit, and flag contradictory records. Preserve original timestamps with timezone assumptions, record provenance, and mark missing artifacts. Imported gate results remain historical observations.
6. Compare both app checks against the archived releases before switching publishers. Keep one active uploader per app. For rollback after a Lift upload, reconcile its receipt and numbering into the previous workflow first. Retire the old release path for each app after verifying one authorized delivery. OpenTranscribe additionally needs an upgrade on a device with existing recordings to verify data compatibility.

## Desktop design

![Lift dashboard showing a checked Echo build, its stage durations and the selected archive log](design/dashboard.png)

Open [the interactive design](design/index.html). Select a project on the left, then a timeline step to see its output. Bar position shows when a step started and its width shows its duration. Each row also names the step, state and elapsed time. Historical receipts open a compact record appropriate to the data they contain. The primary action depends on the selected run. A checked archive offers shipping, a running build offers cancel, and an imported receipt offers inspection. Repeating a command from the TUI or CLI uses the same state transitions.

The palette comes from Hedos’s near-black surface, warm grey text and brighter selection. Olive, amber and red carry state alongside text or glyphs. Keep log content selectable, focus visible, and controls accessible by keyboard. Collapse the side-by-side timeline and output into a single column on narrow windows. An empty library opens with a Choose folder action. A folder with a Codemagic config offers an import preview. A failed run opens at the failing step. An uncertain delivery shows its pending reconciliation, the artifact identity and the last known receipt.

The prototype uses tab-local browser state, accelerated timing, and two illustrative Lift runs alongside summaries of the three real uploads. It exercises project selection, step output, check, cancellation, shipping a checked run, a migration preview, folder entry and dashboard reconnect. Native folder selection, real filesystem discovery, Apple access and process control are implementation milestones.

## Merge order and acceptance

Keep each increment usable on its own. Merge fixtures and the domain contract before frontend branches depend on them. Add Rust modules as their behaviors land. Use fake Apple responses in automated tests and the two known archives for local integration checks. Real releases belong to a planned app release, outside routine tests.

| Merge | Deliverable | Evidence required to merge |
|---|---|---|
| 1 · Inspect and inventory | Manifest, per-user store, historical imports, read-only archive inspection, `runs` | Both historical formats load idempotently. Inspect Echo 2377 and OpenTranscribe 35. Disposable fixtures with a missing widget, version mismatch or wrong dSYM fail. |
| 2 · Check a release | Worker lifecycle, events, native and Flutter preparation, sealed archive and `--check` | Both real apps complete their existing checks. Missing Echo hook is actionable. Source drift, concurrent numbering, shallow commit counts and sensitive failure logs are covered. |
| 3 · Find and migrate projects | Discovery, project library, init/doctor, Codemagic preview/apply and config merge | Fresh setup, unplugged root, missing project, nested manifests, worktrees and duplicate IDs behave as specified. Historical YAML imports the right workflow. Reimports retain user edits. |
| 4 · Control runs | Atlas-style CLI, Ratatui TUI, embedded dashboard/webview, event replay | Start in TUI, follow in CLI, close/reopen dashboard mid-archive. All show the same run and sequence. Cancellation is explicit. The loopback listener exits when requested. These interfaces can develop in parallel after merge 2 using recorded event fixtures. |
| 5 · Deliver TestFlight | Export, IPA verification, validation, idempotent continuation, receipt reconciliation | Simulate lost replies and a worker crash at each irreversible boundary. Double ship requests yield one upload attempt. Then verify one planned TestFlight build per app and its remote outcome. |
| 6 · Promote and distribute | App Store review, optional release notes/tagging, packaged public install | Promote the verified processed build, observe App Review status and retain history on a metadata failure. Fresh supported Macs install without a Rust toolchain. Setup diagnoses missing Xcode/Flutter/profiles. |

Start packaging a development build at merge 1 for clean-machine testing. Choose the public binary channel and test a clean install before announcing the project. Decide Echo’s portable gate ownership at merge 2. Both initial apps exercise automatic signing. Manual signing remains an explicit compatibility decision for an app that needs it.

## Local references

- Echo’s [release script](../porthole/internal/scripts/testflight.sh) and [clean-checkout guidance](../porthole/AGENTS.md).
- OpenTranscribe’s [release script](../opentranscribe/internal/scripts/testflight.sh), [build-number query](../opentranscribe/internal/scripts/asc-latest-build.swift), [device check](../opentranscribe/internal/testflight-local.md), and historical `292fadd:codemagic.yaml`.
- [Atlas CLI](../atlas/docs/cli.md) and [command dispatch](../atlas/crates/cli/src/bin/atlas/main.rs).
- [Hedos’s shelf](../hedos/docs/shelf.md) and [palette](../hedos/cli/src/tui/palette.rs).
