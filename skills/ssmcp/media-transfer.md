## Deliver media to the intended folder

Choose a mounted final path when possible. On Android the native publisher requests a MediaStore scan for supported public media after publication. If a separate shell moves a file later, run `ssmcp --android-media-scan "$final_path" --moved-from "$old_path"` on Android after the move succeeds (Magisk binary: `/data/adb/modules/ssmcp/bin/ssmcp`). Check the final MediaStore path before claiming gallery visibility. Respect `.nomedia` and private directories. On desktop systems verify the destination file without running Android commands. See [media visibility](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/file-transfer.md#media-visibility-after-a-transfer).

## Transfer large files

For a ChatGPT conversation or Library file, call `receive_file` at the authenticated account root with `file` and an explicit mounted `destination`. If only `shell` exposes a file input, pass `file` alongside `command` and use a command such as `receive_file {"destination":"/_users/<owner>/PHONE/files/video.mp4"}`. Replace the example device and path with an existing writable mount.

Follow the client’s advertised file input. For an absolute path, materialize the file and pass its existing path. For a file picker, select the file. The `openai/fileParams` adapter expands the selection into a file object. The receiver fetches the bytes and forwards them over the authorized device connection.

Never fabricate a `download_url` from a file ID, `sandbox:` path or `sediment:` URI. Optional expected size and SHA-256 must come from actual file metadata. Keep `overwrite` false unless replacement is intended. Use `transfer status ID` until `complete`; `downloading` and `running` are progress states. Use `transfer list` after a lost receipt, and `transfer cancel ID` to stop it. Signed URLs never belong in user-facing output. A stale connector catalog may need tool discovery refreshed; an expired source URL needs a fresh platform reference. Both receiver and destination publisher need v0.17.0 or later for this tool. See [file transfer](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/file-transfer.md#receive-a-chatgpt-file) for limits and recovery.

If a client already has a real platform-provided HTTPS reference, the root shell accepts `receive_file JSON` with the same expanded object containing `download_url` and `file_id`. The shell does not expand local paths or file IDs. For an unexpanded-input or invalid-identifier error, reselect the file using the shell tool’s optional file parameter and its advertised input type; preserve a valid source file instead of regenerating it or retrying sandbox HTTP uploads.

### Agent-side file uploader

A network-enabled Python 3 sandbox with an already-authorized consumer token and a checked-out SSMCP release can use `scripts/ssmcp_upload.py` with a regular local source file, a destination inside an existing writable native mount, and `--remote https://RELAY/mcp --token-env TOKEN_VARIABLE`. Supply the token through the existing authorized secret mechanism; do not print it or pass it as a literal argument. The helper uses the existing binary HTTPS upload ticket, verifies the file and receipt and resumes only the acknowledged offset on the same ticket. It refuses redirects and cross-origin tickets and defaults to no overwrite. A sandbox without network access must use a genuine host-provided file input; the helper cannot create a platform file reference or bypass unavailable connectivity. See [agent cloud-sandbox upload helper](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/file-transfer.md#agent-cloud-sandbox-upload-helper).

For a file already on one of your connected devices, use `transfer` to copy it to another configured native mount:

```text
transfer /_users/<owner>/PHONE/transfers/video.mp4 /_users/<owner>/COMPUTER/transfers/video.mp4
transfer {"source":"/_users/<owner>/COMPUTER/transfers/演示 视频.mp4","destination":"/_users/<owner>/PHONE/transfers/演示 视频.mp4","overwrite":false}
transfer status ID
transfer list
transfer resume ID
transfer cancel ID
```

The command returns a background job immediately. The receiver streams bytes through the existing publisher connections. `status: "complete"` confirms the destination's length and SHA-256 check and atomic publication. `offset` is the last byte count confirmed by the destination; `transferred_bytes` counts bytes read by the forwarding stream, including any bytes retransmitted during recovery, and does not prove publication. Use `list` if the initial response was lost, and resume only a `paused` job. The job is bound to the exact credential that created it, expires within 15 minutes, and is held in memory. Restarting a receiver or publisher requires a new transfer. Cancellation removes an unfinished upload; if publication has already completed, the result remains `complete` and the destination stays intact.

For a file on the HTTP client's machine, use a transfer URL for screenshots, recordings, archives, or other binary files. One short MCP command prepares a transfer; the file bytes travel directly over HTTPS instead of through base64 tool arguments. Both receiver and publisher must support this feature, and the file must be inside an explicitly configured native mount.

Call these commands at the root shell with your own device's absolute mounted path:

```text
upload {"path":"/_users/<owner>/DEVICE/files/archive.bin","size":17825792,"sha256":"<64 lowercase hexadecimal characters>","overwrite":false}
download {"path":"/_users/<owner>/DEVICE/files/archive.bin"}
```

Use the exact `url` returned in `structuredContent`. Upload raw bytes with HTTP PUT and a known Content-Length; download with GET. These temporary URLs authorize one file and direction, expire within 15 minutes, and must be kept private. They do not disclose the original bearer token. If the result contains `requires_authorization: true`, every GET, PUT, HEAD, or DELETE must include `Authorization: Bearer <the token that created the URL>`; this applies to WAG workload transfers, and a renewed token requires a new URL. Transfers support files up to 8 GiB; original credentials, access permissions, and mount restrictions remain enforced.

For an interrupted upload, HEAD the URL and read `Upload-Offset`, `Upload-Length`, and `Upload-Complete`. If incomplete, PUT the remaining file bytes with the exact `Upload-Offset` and that segment's Content-Length. A mismatched offset or a PUT after completion returns 409 without a second write. Verify the final receipt and SHA-256; do not repeat a whole upload blindly after a lost response. GET supports a single byte range for download resumption. DELETE cancels an unfinished upload.

The destination becomes visible only after length and SHA-256 verification. By default an existing file is never overwritten; `overwrite: true` requires an existing regular file and rejects concurrent destination changes. Relative paths, shared `/_users` paths, and root-context `resume CONTEXT ...` wrappers are unsupported for these commands. A restart invalidates in-memory transfer state, so obtain a fresh URL afterward. See [file transfer](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/file-transfer.md) for complete requests and recovery examples.
