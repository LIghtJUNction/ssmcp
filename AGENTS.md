# Repository instructions

## Required user reply and wait

For a chat-enabled SSMCP session, deliver every user-facing progress update and answer through `say` / `ssmcp.ui.message`, or use `ssmcp.ui.reply` for the exact authenticated thread input. Text emitted only inside an external assistant tag is not a delivered SSMCP reply and must not replace these tools.

After delivering an answer, call the current authenticated `ui.wait` helper and wait for a real user response. Preserve the returned wait/request identity across observation windows. A timeout means no reply was received; it is not confirmation. Only the final outer receipt with the matching user messages establishes ordinary input delivery. If ending the task, follow the currently advertised finish-decision contract and its exact consumed human decision. Do not invent a response or start a model to supply one.

Worker-to-coordinator reports use collaboration messages and the exact worker claim; after reporting, return to `worker.wait` rather than opening a human-input wait.

## Returning to work and requesting voluntary offline

A main or worker with new human work or a claim returns to `working` immediately. Wait for the real idle deadline (default five minutes) before Dreaming. Verify 30 continuous minutes of the same Dreaming episode before asking to go offline. The default 30-second maintenance action has its own budget. Keep a single pending request and block quietly; after a Human No wait a full new 30 minutes before asking again. Only the explicit local Human Yes for this member and episode permits voluntary offline. Main uses its verified finish receipt. Workers use the coordinator's specifically addressed human question and original answer reference, remaining available if that evidence is missing. Do not bypass this policy with retirement, release, leave or lease expiration. See [worker lifecycle](https://github.com/LIghtJUNction/ssmcp/blob/b50d98d6b4baabc0e89a4f0aa422f66461c8c0f9/docs/workers.md#voluntary-offline-requests).

## Generated artifacts

Commit source code, text reports, manifests, and test inputs. Store generated screenshots, recordings, archives, compiled binaries, and acceptance bundles in Google Drive or GitHub Release assets; do not add them to Git, including with `git add -f`.

Text evidence records should include the source commit, exact checks performed, artifact hashes, and external artifact location. Existing required runtime assets are source inputs and must not be deleted as generated evidence.

After a coordinated history cleanup, create new work from the cleaned branch. Transfer unpublished changes as reviewed text patches or new commits on that branch; do not merge or push the old ancestry back into the repository.

Generated documentation media under `docs/assets`, `docs/qa`, and `docs/reports` follow the same external-storage rule. Preserve runtime inputs in their owning projects. The portal brand mark is a source asset in the standalone SSHarness repository. Keep historical build commits and artifact hashes truthful when Git history changes; use a reviewed source-equivalence mapping instead of rewriting old release manifests.

## Deployment cleanup

For Android module updates, follow [Maintenance files](packaging/magisk/README.md#maintenance-files). Use the privileged command's own `$TMPDIR` for short tasks. For manual work that spans a publisher restart, keep all staging and rollback files in the one directory returned by `control.sh update-begin`. Save the receipt off-device, verify the new service or restore the prior one, then run `control.sh update-finish` with the original path. When upgrading an older module without this command, use the module manager. Do not reuse archived deployment scripts that create per-release directories under `/data/adb` or the state root.

On other platforms, use temporary staging with cleanup on exit. Keep the last working rollback until the replacement is verified. Check references before removing old versions. Leave user files and unrelated recovery data intact.

## Main branch workflow

Use `main` as the only ongoing development branch. Commit reviewed source changes and push them directly to `main` in small steps, then continue local validation and corrective commits on `main`. Routine iterations do not require a feature branch or pull request.

Preserve unrelated uncommitted work. When an existing checkout is busy or dirty, create a detached worktree under the primary checkout’s `.ssmcp/worktrees/` from the current `origin/main`. Keep temporary task directories under its `.ssmcp/tmp/`. When using `ssmcp worktree create origin/main`, retain its ID and run `ssmcp worktree release ID` only after every user of that checkout has finished. Push with a normal fast-forward, and reconcile any new upstream commits without overwriting another contributor's work. Remove this task's temporary local branches only after confirming that `main` contains their commits.

Local tests remain the acceptance gate. A source push does not mean that a release was published or a running client or server was updated.
