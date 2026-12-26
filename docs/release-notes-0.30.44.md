# ssmcp 0.30.44

- Fix device-to-device transfer segment index (`/_users/<owner>/<device>/...`) for negotiated `stream_sha256` and LAN direct eligibility.
- Reject legacy `~`-prefixed device names and reserved segments in `batch` preflight validation.
