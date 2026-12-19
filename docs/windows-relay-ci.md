# Windows relay integration coverage

The [Windows relay VM](../.github/workflows/windows-relay-vm.yml) job uses a
disposable Windows 2025 runner and starts the real CLI plus daemon under a
verified non-admin local Windows account. The TLS relay is loopback-only and
credentials are short-lived synthetic fixture grants. It uses no real account,
deployed relay, customer data, or release credentials. The test branch may
run the job without changing the default branch or publishing a package.

| Mode | Publisher / consumer | Cross-account and lifetime | Qualification |
| --- | --- | --- | --- |
| Native | Real `ssmcp` publisher and route-terminal consumer, CMD and PowerShell | Unrelated account and delegated/share paths denied; stale route removed after publisher disconnect, same owner reconnects and unrelated account is still denied | Automated on Windows |
| Meter | Ordinary publisher/consumer behavior is a separate contract; not exercised by this VM fixture | Owner-managed Windows terminal is intentionally unavailable with Meter in the reviewed source | No Meter success claimed |
| Worker | No disposable Worker instance wired into this job | No owner-terminal assertion; do not infer this protocol from normal relay operation | Not exercised |

The native test seeds grants and deliberately terminates the publisher to
observe route cleanup. The owner command exits normally and its exit code is
asserted. This is not a proof of browser/device-code issuance, operator-driven
grant revocation, GUI behavior, or a graceful Windows service shutdown. A
future Meter/Worker lane must use temporary fixture accounts and a disposable
relay, and must exercise positive and negative behavior independently before
advertising support.

The existing native fixture baseline is [Windows run 50492296412](https://github.com/LIghtJUNction/ssmcp/actions/runs/50492296412);
that run predates the reconnect case.
