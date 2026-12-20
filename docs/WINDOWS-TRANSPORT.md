# Windows transport and recovery

Use this guide to diagnose a [Windows ARM64 worker](OPERATIONS.md#windows-arm64).
Start with the job's `vm.log` and `lease.json` for a local run, or `receipt.json`
for a controller job or probe. For a local job, use
[`vm-runner-receipt --diagnostics`](LOCAL-VERIFICATION.md#read-one-local-receipt)
to find the failing phase.

| Evidence                                                                | What to check                                                                                                             |
| ----------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `windowsGuestReadinessTransport`                                        | The configured ARM64 guest reached a logged-in, unlocked desktop and responded to guest control before the boot deadline. |
| `windowsGuestInspectionTransport`                                       | The guest could read workspace, OS and licensing state.                                                                   |
| `windowsGuestInspectionProfileMismatch`                                 | The named profile field mismatched, for example the configured OS build.                                                  |
| `windowsHelper`                                                         | The runner verified the helper's protocol and exact pinned SHA-256 under the job lease.                                   |
| `sourceArchive`                                                         | A completed upload identifies the validated and extracted ZIP.                                                            |
| `windowsNativeExecutionFailure`                                         | The last local execution transport error was an exit (with `exitStatus`) or timeout.                                      |
| `guestRunnerLaunchRequests`                                             | Actions runner launch submissions for this exact job.                                                                     |
| `windowsStopAttempt`, `windowsStopTimeoutRecovered`, `restoredBaseline` | Check the recorded stop, any completion after a timeout and the exact baseline restored during cleanup.                   |

Readiness and guest inspection diagnostics record `exit255Count`,
`timeoutCount` and whether a later response was `recovered`. The latest
completed markers are summarized in `failureStages`. An `unobserved` attempt
returned no recognized marker. Transport buffering can hide guest progress.

## Local native commands

A native command uses exact argv, an explicit deadline and the configured guest
environment. Exit 255 or a transport timeout can leave its outcome unknown.
The runner stops the plan after a lost response rather than issuing the
command again. It records what was observed, attempts to retain available
artifacts, and restores the owned baseline. Acceptance requires a successful
command response and the project's matching evidence. Rerun in a fresh job
only after teardown completes.

## Source transfer

The guest checks the leased ZIP's size, digest and members before extraction.
Windows accepts regular files and directories up to the 64 MiB archive and
expanded size limits. Use [the source ZIP writer](LOCAL-VERIFICATION.md#local-windows-arm64-acceptance)
to check selected paths before starting a local plan. It rejects links, path
escapes, duplicate names, Windows aliases and VM Runner's reserved ownership names.

After a lost transfer response, the runner checks the original archive and
lease. It acknowledges a verified completion. It retries only bounded,
identical submissions where the transport proves the relevant state is
absent or checks the exact previously written bytes. A partial or foreign
workspace, helper installation or extraction fails closed and needs baseline
restoration. Private Git sources use their own transfer lease and verify the
manifest and each mirror before publishing Git configuration.

## Runner setup and ownership

For Actions, the controller admits the exact pinned helper and runner archive
before launching the one-job runner. The helper supervises the runner under
the job lease. An ownership-checked Session 0 probe reads its state. The runner
itself uses the logged-in desktop. If the launch response is lost, a fresh
absence check is required before resubmitting the identical launch nonce and
inputs. The controller submits up to three times within the shared 30-second
launch budget. A partial claim is inspected within a separate 60-second
confirmation window and requires baseline restoration if it stays incomplete. Keep the registration
and VM recovery with the controller that holds the job receipt.

## Baseline recovery

The runner records a stop attempt before asking Parallels to stop. It observes
the same VM for up to 180 seconds to confirm both the stopped state and exit of
the recorded process. After a recorded attempt or an observed stop in progress, recovery
checks those conditions without submitting another stop. An unconfirmed stop
leaves cleanup required and preserves the original job result and artifacts.

After a successful snapshot switch, the runner records the restored baseline.
Recovery verifies ownership, stopped state and the selected snapshot before
reusing that record. If the restore result was lost during interruption,
recovery can need to restore that exact owned VM again. An identity change
blocks execution and destructive cleanup. Keep the journal and logs and follow
[controller recovery](OPERATIONS.md#start-and-recover-the-controller).

Finish pending artifact recovery with the original controller and reviewed
helper before switching releases. For a terminal Actions job, the controller
may collect enabled artifacts only after verifying the exact GitHub job and
runner exit, then restores the baseline and removes the runner. When the
receipt cannot authorize artifact collection, recovery preserves the recorded
job result and still performs verified VM cleanup.

## Acceptance checks

[Source CI](../.github/workflows/check.yml) tests transport and ownership using
host fixtures and builds/tests the native ARM64 helper. To validate a real
worker, run a [local acceptance plan](LOCAL-VERIFICATION.md#local-windows-arm64-acceptance)
and confirm baseline restoration. For an enrolled Actions profile, verify
runner deregistration and the GitHub conclusion in the
[native lifecycle check](OPERATIONS.md#native-lifecycle-check).
