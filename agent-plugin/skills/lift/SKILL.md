---
name: lift
description: Use the Lift CLI on macOS to discover and configure iOS projects, preview local release builds, follow detached runs, and deliver a checked archive to TestFlight.
---

# Use Lift

Work from the app’s checkout or select it with `--project PATH_OR_ID`. Start with `lift ls --json`. Use `lift project inspect ID --json` to distinguish checkouts that share an app identity. Use `lift help COMMAND` for flags supported by the installed version.

## Set up or preview

- Register a projects directory with `lift projects add PATH`. Lift discovers manifests and Codemagic configurations beneath it.
- In a new iOS repo, `lift init` previews a manifest. Review its scheme and signing identity before using `lift init --apply` to write it. For a Codemagic workflow, use `lift import codemagic --help` to select and preview the translation.
- Use `lift doctor --project ID` to check local prerequisites. For a dry run, use `lift build --project ID --dry-run --json`. A preview reserves no build number and creates no archive. The browser entry point for a person is `lift ui`. Its private session URL contains a bearer token.

## Build and inspect

- For a requested local build, use `lift build --project ID --detach --json`. Keep the returned run ID. When retrying the launch itself, reuse the same UUID with `--request-id`.
- Use `lift run inspect RUN --json` for current state and `lift run logs RUN --follow` for progress. Closing a tab or terminal leaves the worker running. Use `lift run cancel RUN` when asked to stop it.
- A failed run records its stage and error. A checked run has a verified archive. An imported receipt records an earlier upload and cannot serve as the input to a new upload.

## Deliver an existing archive

Match the intended app, version, build and commit in the run before delivery. A request to build or preview ends at the local archive. For an authorized upload, `lift testflight --from RUN` promotes that exact checked archive. Running bare `lift testflight` starts a new build and delivery.

If an upload loses its acknowledgement, use `lift delivery status RUN` and `lift delivery reconcile RUN` to recover the outcome before another attempt. `lift delivery processing RUN` queries Apple after acknowledgement. Tester changes, App Review submission and release tagging each have their own command and scope.
