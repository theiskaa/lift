# Install Echo’s maintainer gate

Echo keeps its release gate in the maintainer’s gitignored `internal/scripts` directory. To run Lift’s Echo example in another clone, provision the gate from an existing maintainer checkout. Use a full Echo clone matching the source revision for the first check.

From the Lift repository, substitute your two Echo checkout paths.

```sh
python3 examples/echo/provision-gate.py ~/dev/projects/porthole ~/dev/echo-clean
lift testflight --check --project examples/echo --checkout ~/dev/echo-clean
```

To run just the gate before building a Lift archive, run `sh internal/scripts/check.sh` in the destination checkout. Echo’s gate needs its macOS and iOS Xcode SDKs and an installed iPad simulator runtime. The unsigned simulator and device checks are part of the gate. The subsequent Lift archive uses the project’s configured signing environment.

`gate-files.txt` lists the gate, self-tests, 357 rule fixture files, rule lists and baseline, measurement script and icon tool sources. The installer copies those files with their original contents and permission bits. Credentials, profiles, archives and caches stay outside the inventory. Existing matching files are accepted. A differing destination file or symlink fails preflight before installation, and each new file is published without overwriting concurrent edits. It is safe to rerun an interrupted installation.

When the maintainer changes the gate’s dependencies, review the inventory against the new gate and its transitive dependencies. An unfamiliar rule case or fixture produces an error naming the inventory to review. Source content remains in the maintainer checkout. Someone provisioning a Mac for the first time needs access to that checkout.

The installer was exercised against a fresh local clone at Echo commit `f8b665d3`. The second invocation installed zero files. Echo’s full gate passed on the second run, including 95 rule cases and all three simulator test bundles. The first run failed a time-sensitive `PictureLeftOutTests` assertion. That test passed on its own and in the full retry.
