# Opt-in owner terminal verification

The Windows CLI owner terminal mode is separate from ordinary publishing and
MCP access. It is not yet a default for either receiver mode.

- With native OAuth and no Meter, only an explicit
  `[server] owner_terminal_enabled = true` enables this receiver feature.
- With Meter, a native flag is rejected. Only an explicit
  `[meter] owner_terminal_enabled = true` and exact current publisher/consumer
  role consents can enable forwarding. The same signed-in owner and still
  connected pinned publisher are required. Input is reserved before publisher
  dispatch and responses use the existing metered frame path. No unmetered
  fallback, delegated grant, workload authorization, or ordinary OAuth
  credential may substitute for either Meter terminal grant.
- The Windows publisher must deliberately select the shell. The controller's
  dedicated `--meter-owner-profile` uses a separate private local credential
  record, an exact issuer and pinned registered IDs in distinct roles, and an
  exact native loopback callback for browser consent. It does not change
  ordinary CLI records. Do not embed an operator fixture profile in a release.

A durable workflow belongs in this repository, not a temporary testing
repository. Review publication of the source explicitly first. Pin both
source commits and pinned Actions versions; build them with test-only
credentials in Linux/WSL and native Windows on an isolated hosted runner;
check the native user is not elevated. The Linux bootstrap may generate a
fixture CA and control receipt in the WSL private workspace. Use only the
CA and scoped fixture receipt with the ACL-protected Windows harness. Never
save the receipt, operator config, key or OAuth response to artifacts/logs.
Native bootstrap and WSL loopback success do not substitute for the exact
Windows + Meter end-to-end result. Pipeline success does not enable production.
