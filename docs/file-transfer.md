# Transfer files between devices and HTTP clients

Use `transfer` in the root MCP shell to copy a file between your connected devices. The receiver authorizes both paths. Compatible publishers try a direct LAN connection and use their existing relay tunnels if necessary. MCP carries only job metadata. Use `upload` or `download` when an HTTP client supplies or receives the file bytes. Both workflows support files up to 8 GiB and require explicitly configured native mounts.

For ordinary OAuth sessions, a transfer URL is a temporary capability: possession of it permits the specific upload or download. It lasts for at most 15 minutes and stops working sooner if its original authorization expires or access is revoked. Keep it private and use the exact returned URL. The original MCP bearer token is never returned with it.

WAG workload sessions return `requires_authorization: true`. Every request to that transfer URL, including `HEAD` and `DELETE`, must include `Authorization: Bearer <the access token that created the URL>`. Another workload token and a newly exchanged token cannot use it. After token renewal, create a new transfer URL. Current workload policy is checked again when the URL is used. See [workload authorization](workload-authorization.md).

## Automatic compression

The native relay and publisher automatically negotiate LZ4 for file data on each device connection. This covers uploads, downloads, both tunnel legs of a relayed copy and delivery from `receive_file`. Direct LAN segments carry the original bytes over TLS. A peer without support uses the original protocol. HTTP clients keep sending and receiving the original bytes. No configuration changes are needed.

The sender checks the actual data and sends a compressed block only if it saves at least 5%. Blocks smaller than 1 KiB go through unchanged. After a poor result the sender skips up to seven blocks before sampling again, limiting CPU use on archives and media. A literal block carries a one-byte tag on a negotiated connection.

File sizes, SHA-256 digests, HTTP ranges, resume offsets, progress and traffic accounting all refer to the original bytes. Compression is lossless and keeps no dictionary between blocks.

## Configure transfers

The defaults work without a configuration change. Set these publisher options in the [fragment directory for the active TOML](configuration.d.md#paths-and-loading-order): for example, `config.d/30-transfer.toml` beside `config.toml`, or `work.d/30-transfer.toml` beside a selected `work.toml`. The same settings apply to all destinations of that publisher. Use `compression = "off"` to disable file compression on this connection. Set `streaming_sha256 = false` to require the original precomputed digest.

```toml
[transfer]
compression = "auto"
streaming_sha256 = true
```

On a native relay, add the following table to the active `ssmcpd` TOML file. The relay reads a single file. The two programs support different keys.

```toml
[transfer]
streaming_sha256 = true
auto_resume = true
lan_direct = true
adaptive_segments = true
segment_mib = 8
```

The initial segment size is in MiB and must be an integer from 1 to 32. Set `adaptive_segments = false` for a fixed size. With `auto_resume = false`, interrupted deliveries wait for manual resume. Streaming requires the relay and both publishers to enable it. SHA-256 verification remains mandatory in either mode.

Run `ssmcp -F FILE --check-config` on a publisher and `ssmcpd -F FILE --check-config` on a relay. The relay check parses the configuration and validates transfer settings without opening ports or loading credentials. Restart the changed service to apply connection settings. Upgrade binaries before adding the table. Remove it before rolling back to an older release.

## Mount a directory explicitly

Transfers use configured native file or directory mounts. They do not expose arbitrary filesystem paths. An executable such as `/bash` does not grant file-transfer access to the rest of its host.

Create the directory on the publisher and add it to that publisher's configuration:

```toml
[mounts]
"/files" = { source = "~/Transfers", mode = "0700" }
```

The directory must already exist. Use `ls /_users/<owner>` to find your device and its actual mount name. Transfer commands require an absolute path under your own `/_users/<owner>/<device>/...` namespace (legacy `/_users/<owner>/DEVICE/...` is deprecated) and must be called from the root shell. Relative paths, root-context `resume CONTEXT ...` wrappers, cross-account `/_users` paths, and sub-root MCP endpoints are not supported.

Source files need read permission. Uploads require the corresponding file permission and parent directory write/search permission. Existing file access rules, password locks, and traffic accounting still apply. A successful request to create a URL does not freeze those permissions; they are checked again when the URL is used.

## Media visibility after a transfer

Choose the final destination inside an approved mount before transferring the file. A completed transfer confirms the bytes on disk. It does not confirm that a gallery or music player has indexed them.

On Android, the native publisher requests a media scan after a successful atomic write or upload of a supported photo, video or audio file. It resolves the mount to its real path on shared storage, targets the owning Android user for emulated storage and skips hidden paths, Android app directories and folders marked with `.nomedia`. Staged bytes and incremental appends do not trigger a scan. A second scan follows after about two seconds to cover late filesystem visibility. Both passes recheck the current file and exclusions. Requests use bounded background queues with a five-second timeout for each helper process. If the queue is full or Android denies the request, the file stays in place.

A later move by a separate shell or file manager is outside the transfer. After a successful move, run this on the Android device with the **new** path. The Magisk module installs the executable at `/data/adb/modules/ssmcp/bin/ssmcp`.

```sh
ssmcp --android-media-scan "/sdcard/Download/演示 01.mp4" --moved-from "/sdcard/Download/SSMCP/Incoming/演示 01.mp4"
```

The optional `--moved-from` asks Android to refresh the missing old path so it can remove a stale index entry. The old directory must still exist. Omit this option to refresh a single existing file. If visibility matters, verify its final location in MediaStore or the target app. Desktop publishers send best-effort notifications for supported media files after atomic publication. Hidden path components and directories marked with `.nomedia` are skipped. The platform decides when the result appears. These notifications never import files into a photo library or clear application caches.

- Windows sends a create or update event to the Shell for local drive paths that fit the Shell path limit.
- macOS asks Spotlight to index the file with `mdimport -i`.
- Linux sends a KIO directory refresh signal through `/usr/bin/dbus-send` on an existing non-root session bus. Other file managers and indexers can use their normal filesystem watchers. No session bus is started.

## Receive a ChatGPT file

The authenticated account root exposes `receive_file` alongside `shell`. Call `receive_file` with a selected `file` and an explicit mounted `destination`. If the client offers a file input on `shell`, pass the file separately and put the destination in the `receive_file JSON` command. Both tools declare `openai/fileParams` for `file`.

ChatGPT expands the selection into a file reference and a temporary HTTPS URL. The receiver fetches the bytes and delivers them over the existing device connection. The model sandbox needs no network route to SSMCP, and the device needs no inbound port.

Use the file input type advertised by the connected client. When the tool asks for an absolute local path, first materialize the selected conversation or Library file if necessary, then pass the existing filesystem path. A client that exposes a file picker or file-reference input supplies that selected reference instead. ChatGPT expands the client input into the object below before sending it to SSMCP.

A bare file ID, `sandbox:` link or `sediment:` URI cannot replace a local path in a client that asks for a filesystem file. The receiver requires the expanded object; it does not read paths from the caller's filesystem. Never invent or reconstruct a signed URL. If the connected tool catalog is stale, refresh the connector's tool discovery.

After client expansion, the arguments for the dedicated `receive_file` tool look like this.

```json
{
  "destination": "/_users/<owner>/PHONE/files/video.mp4",
  "expected_size": 7875209,
  "expected_sha256": "<known SHA-256 when available>",
  "overwrite": false,
  "file": {
    "download_url": "<platform-provided temporary HTTPS URL>",
    "file_id": "<platform-provided file ID>"
  }
}
```

`file.mime_type` and `file.file_name` are optional metadata. The destination is always an explicit mounted file path; a supplied file name cannot select or escape it. `expected_size` and `expected_sha256` are optional independent checks, not values the caller should guess. Omit unknown fields. The example contains placeholders and is not an executable request.

A client that already holds an actual HTTPS file reference may use the equivalent root shell command `receive_file JSON`. It accepts the same expanded argument object and executes the same authorization and transfer code. Client-side file expansion applies to the optional top-level file argument, not to JSON embedded inside the command string.

If `file` arrives as a bare string or lacks the required string fields, the receiver reports that the client did not expand the input. Use the shell tool with its client-advertised optional file input. Platform identifiers are opaque provenance metadata, not authorization or paths. Since v0.18.4, identifiers of up to 4096 UTF-8 bytes (including empty strings) are accepted; ordinary file IDs remain recognizable in job receipts, while other values are replaced with a SHA-256 fingerprint. Missing or non-string required fields still require a fresh client reference. Errors never echo the file input or signed source URL. Reuse the existing source file when correcting the call.

The initial result is a background job receipt. Use the existing root shell:

```text
transfer status ID
transfer list
transfer cancel ID
```

The `downloading` stage counts source bytes in `received_bytes`. After the receiver has a bounded private temporary file and its computed length and SHA-256, `running` delivers it to the publisher. `offset` continues to mean destination-confirmed bytes. Only `complete` proves that the destination published the file. The receipt identifies `kind: "receive_file"` and the source file ID or its fingerprint, without exposing the signed download URL.

`source_verified` means the downloaded digest matched the caller's supplied expected SHA-256. Without an expected digest, SSMCP still computes SHA-256 and verifies the receiver-to-device transfer, but does not claim an independent comparison against the original source.

The receiver checks destination permissions and the native mount before downloading, then checks them again during delivery. File size, hash, no-overwrite, symlink, read-only and WAG policies remain enforced. HTTPS on port 443 is required; URL credentials, fragments, private/reserved IPs and redirects are rejected. DNS results are checked and pinned to the connection, TLS certificates are validated, and caller credentials are never forwarded to the source.

Expired source URLs require a fresh platform-provided reference and a new job. A failed source download is not resumed from an unverified partial file. If delivery pauses after a successful download, `transfer resume ID` can reuse the private temporary source within the same 15-minute job lifetime. Cancellation, terminal failures and normal expiry release temporary storage. Unix staging bodies are unlinked immediately; Windows staging bodies use delete-on-close. The receiver reserves at most two import slots globally and one per account, including paused deliveries; at the 8 GiB file limit, these slots bound receiver staging bodies to 16 GiB. Receiver restart loses in-memory jobs and publisher restart invalidates transfer tickets.

This command requires the receiver and destination publisher to support this filesystem protocol and upload preflight. An incompatible destination is rejected before the external fetch. Existing `upload`, `download` and device `transfer` remain available. This release implements OpenAI's file parameter adapter; it does not advertise the draft `io.modelcontextprotocol/files` capability.

Official interface: [OpenAI file APIs](https://developers.openai.com/plugins/reference#file-apis). Protocol status: [MCP files extension draft](https://github.com/modelcontextprotocol/experimental-ext-file-uploads/blob/main/specification/draft/file-uploads.md).

## Automatic relay choice from the CLI

The local `ssmcp route SOURCE DESTINATION` command compares configured and authorized receivers; `ssmcp transfer SOURCE DESTINATION` submits a copy job on the selected receiver. An already trusted local LAN receiver can be preferred. Receiver selection and LAN delivery are independent. A public receiver can coordinate a LAN copy. See [routing and authorization](routing.md), including separate MCP consumer login and failover behavior.

## Copy between connected devices

Both paths identify your own devices and native mounts. The source must be a regular file; the destination is a file path inside a writable mount. For example, copy a phone recording to a computer, or reverse the two device names to copy a computer file to the phone:

```text
transfer /_users/<owner>/PHONE/files/video.mp4 /_users/<owner>/COMPUTER/files/video.mp4
```

Use JSON for paths containing spaces or when replacing an existing file is intended:

```text
transfer {"source":"/_users/<owner>/COMPUTER/files/演示 视频.mp4","destination":"/_users/<owner>/PHONE/files/演示 视频.mp4","overwrite":false}
```

SSMCP 0.25 tries direct delivery by default for copies between distinct devices. The public relay checks the original credential, both publisher sessions and mount permissions for each range. The source binds a temporary listener on a private IPv4 interface. Only on-link peers on the same subnet are eligible. The relay sends the destination a fresh certificate and a one-use key through the authenticated tunnel. The destination pins the certificate and proves possession of the key over TLS 1.3. The source can send only the selected range. No permanent listening port or local relay is required.

If either device lacks support, the LAN is isolated, or a segment is interrupted, the relay checks the staged offset and forwards the remaining bytes over the existing tunnels. A failed direct connection is not retried for the same job. Set `lan_direct = false` on the native receiver to force tunnel delivery. External URLs and `receive_file` keep their existing routes.

Check the completed job's `transport` field. The values `lan`, `mixed` and `relay` indicate all, some or none of the file bytes traveled directly. `lan_bytes` counts direct bytes acknowledged by the destination. Control traffic, including the final digest, still crosses the relay. The meter accounts for bytes passing through the relay.

When both publishers and the relay advertise streaming support, the source hashes each new byte as it is read. The destination keeps the file private until the source snapshot is rechecked and both SHA-256 values match. Empty files use the same final check. With an older publisher, the source computes SHA-256 before transfer. For relayed segments, the receiver streams the source GET body into a staged destination PUT. It connects the existing authenticated tunnel streams without making an HTTP request to the receiver's own public URL. File bytes stay out of MCP JSON. The original credential, current permissions, password locks, read-only restrictions, and traffic accounting apply to both sides. A source needs read permission; the destination needs the corresponding create or write permission and permission to create in its parent directory.

The initial result contains an `id` and a job `status`. It acknowledges a background task, not a completed file copy. Query that ID to obtain the result:

```text
transfer status ID
transfer list
```

`list` returns the jobs available to the exact credential used for the current request, which also lets a client recover a job ID after losing the initial response. Knowing another job's ID does not authorize access. A renewed token must start a new job, including when it represents the same WAG workload.

| Status | Meaning |
| --- | --- |
| `preparing` | The receiver is checking the source and preparing the destination. |
| `running` | Devices are copying file data. |
| `paused` | An attempt was interrupted. Check `retry_in_ms` for a scheduled retry or resume manually. |
| `cancelling` | Cancellation has been requested and its result is being resolved. |
| `complete` | The destination confirmed the full length, SHA-256, and publication. |
| `failed` | The job cannot continue; correct the reported cause before starting a new job. |
| `cancelled` | The unfinished destination upload was cancelled. |

The result includes `source`, `destination`, `overwrite`, `size`, `sha256`, `offset`, `transferred_bytes`, `error`, and `expires_in`. When `stream_sha256` is true, the digest stays null until final verification. An offset equal to the file length can still indicate a staged file. `offset` is a destination-confirmed byte count from a receipt or HEAD response; it can lag behind an active stream. `transferred_bytes` includes acknowledged direct bytes and bytes read by the forwarding stream, including any bytes retransmitted during recovery. It is not a disk-write or completion receipt. Treat only `complete` as successful publication.

Each leg in `wire.source` and `wire.destination` records `uncompressed_bytes`, `payload_bytes` and `compressed_blocks`. These count the data direction of GET and PUT WebSocket payloads, including internal HTTP headers and retries. They exclude WebSocket framing, TLS and reverse traffic. The external HTTPS fetch in `receive_file` has no source WebSocket leg. Compare payload and uncompressed counts on the same leg. Quota accounting is unchanged.

The relay starts with 8 MiB segments. It doubles the next range below 750 ms and halves it above 3 s, within 1–32 MiB. One PUT is in flight at a time. The relay reduces the range after interruptions. This keeps tunnel buffers bounded and preserves ordered writes.

### Resume or cancel a device copy

If preparation stops before the device request was sent because a publisher or the access service is temporarily unavailable, use the same paused job after recovery. An explicit authorization denial is terminal. In standalone mode, a device absent from the issuing account's namespace is reported as unavailable; a paused job cannot see or copy files from another account just because it has a device with the same name. If the relay sent the preparation request but did not get a usable receipt, it does not reissue that request automatically because the publisher may already have staged a file.

After an upload ticket has been issued, transient delivery errors can trigger up to six automatic retries per run, waiting 1, 2, 4, 8, 16 and 30 seconds. `retry_count` counts retries started. `retry_in_ms` is null when none is scheduled. Manual resume can skip a pending delay. Cancellation stops automatic retries. An expired authorization, a changed publisher session or a failed digest check requires a new job.

For a paused job, use the same issuing credential and job ID:

```text
transfer resume ID
```

If the destination was already prepared, the receiver reads its actual offset with HEAD and requests the corresponding source range. A job paused before preparation instead starts with the unfinished preparation step. It checks the total length and hash before continuing. Keep the source unchanged until completion. The receiver does not restart the upload from zero after an uncertain response; an already completed upload is reported as complete.

To stop a job:

```text
transfer cancel ID
```

Cancellation removes the unfinished staged upload through the existing transfer endpoint. If the destination has already committed, the job reports completion and retains the published file. Default `overwrite: false` protects an existing destination; explicit `overwrite: true` also checks for concurrent changes before replacing the prepared destination.

For streaming device copies, the hard deadline is six hours. Each publisher discards its ticket after 15 minutes without data progress. The original authorization must remain valid. Legacy jobs, external transfer URLs and `receive_file` retain the 15-minute deadline. The receiver retains at most 1,024 job records overall and 64 per owner, evicting older terminal records when needed. These records are in memory. A receiver restart loses the job. A publisher restart invalidates its prepared ticket; a job that already depended on that ticket needs a new job. If the receiver retained a job that paused before obtaining a ticket, recover the publisher and resume that same job. The `resume` operation recovers interrupted HTTP attempts while the original services and tickets remain available.

## Agent cloud-sandbox upload helper

Use the existing `receive_file` MCP tool directly when the ChatGPT or other
file-aware host advertises a platform file input. The host uploads the actual
sandbox file and expands its file reference; do not send a bare path to a raw
MCP endpoint. This is the route for a sandbox with no network access. Check its
returned job with `transfer status ID` until it reports `complete`.

A network-enabled sandbox with Python 3 and the already-authorized MCP consumer
credential can use the dependency-free [agent upload helper](../scripts/ssmcp_upload.py).
It handles the existing `upload` ticket and binary HTTPS transfer automatically,
without loading the whole file into RAM, inventing an additional server tool, or
publishing the sandbox as a device:

```sh
# Supply SSMCP_MCP_TOKEN through the environment's authorized secret mechanism.
python3 scripts/ssmcp_upload.py /mnt/data/report.pdf /_users/<owner>/DEVICE/files/report.pdf \
  --remote https://mcp.example.com/mcp --token-env SSMCP_MCP_TOKEN
```

The script opens the regular file once (rejecting final symlinks and a
replacement race), hashes that handle, submits the metadata to the
authenticated account-root MCP endpoint, and sends the file bytes over HTTPS.
The destination must be on an approved native device mount; publishing
credentials are insufficient. It verifies the returned ticket and completion
receipt, leaves existing files alone by default, and prints a small JSON receipt
without the bearer token or signed transfer URL. If a PUT is interrupted, it
checks HEAD and resumes the same ticket at the acknowledged offset. It never
replays a failed/uncertain MCP ticket request against a second route. If
completion remains uncertain, the command exits nonzero rather than promising
delivery. `--overwrite` is an explicit opt-in, and `--expected-size` and
`--expected-sha256` can independently check the generated file.

For a long local-file upload, add `--progress`. This emits bounded JSON lines
on stderr only; stdout still contains the final JSON receipt. The SDK accepts
`Uploader(..., progress=True)` for the same local-file telemetry. `hashing` and
`reading_for_send` report bytes processed locally, not remote acknowledgement.
`prepared` marks the one validated ticket; `retrying_same_ticket` reports the last
acknowledged offset. `server_confirmed` is the offset acknowledged by a valid
PUT receipt or HEAD on that same ticket, and `complete` is emitted only when the
original transfer has verified its size and SHA-256. A retry can return the read
counter to the confirmed offset. There is no extra status polling or network
request, and progress contains no file path, bearer credential, transfer URL,
file bytes, or digest. Progress output is best effort: if stderr closes, the
original transfer and verified stdout receipt remain authoritative. On failure,
the command still exits nonzero; a local read
counter reaching the total alone does not prove publication. Existing clients
that omit `--progress` are unchanged. This is local-file telemetry; a platform
`receive_file` job still uses its own `transfer status ID` result.

The helper deliberately requires a certificate-verified HTTPS account-root
`/mcp` endpoint and the same HTTPS origin for its transfer URL. It refuses
redirects, URL credentials, fragments and cross-origin tickets rather than
risk sending a capability or workload token to another host. Use the canonical
public relay address if a deployment advertises a different host. It does not
perform OAuth login or bypass a restricted sandbox's networking. Use the token
already granted to this consumer (including a WAG workload token when
applicable); the MCP call uses its consumer token; file PUT/HEAD requests
include that same token only when the issued ticket explicitly requires it.

A Python host can use the same helper as an SDK from a repository checkout:

```python
from scripts.ssmcp_upload import Uploader
import os

client = Uploader("https://mcp.example.com/mcp", os.environ["SSMCP_MCP_TOKEN"])
receipt = client.upload_file("/mnt/data/report.pdf", "/_users/<owner>/DEVICE/files/report.pdf")
```

If the calling host already holds a genuine expanded file reference supplied
by its file platform, pass that mapping, rather than a local path, to the same
`upload_file` method. It calls `receive_file` and returns `job_id` instead of
claiming immediate publication. Use `client.transfer_status(receipt["job_id"])`
to check the original job. This branch does not create or infer a platform URL;
the file-aware MCP host remains responsible for uploading and expanding its
file input. A no-network sandbox must invoke its host's MCP tool, not this
network client. The two paths are selected by the supplied source type, not
by attempting one and silently falling back after it fails.

## Upload

First determine the local file's byte length and SHA-256. Send this command to the root MCP shell, replacing the path, size, and hash with your actual values:

```text
upload {"path":"/_users/<owner>/DEVICE/files/archive.bin","size":17825792,"sha256":"<64 lowercase hexadecimal characters>","overwrite":false}
```

The small JSON result contains `url`, `method: "PUT"`, `size`, `sha256`, `offset`, and `expires_in`. Send the bytes directly to that URL:

```sh
curl --fail-with-body --request PUT \
  --header 'Content-Type: application/octet-stream' \
  --upload-file archive.bin \
  "$TRANSFER_URL"
```

`TRANSFER_URL` is the exact URL returned by the MCP command. Ordinary OAuth transfer URLs need no additional bearer token. For a WAG result with `requires_authorization: true`, add the issuing access token to every HTTP request shown below, for example `--header "Authorization: Bearer $WAG_ACCESS_TOKEN"` with curl. Do not send base64, multipart form data, or the local filename as the request body. Supply a known `Content-Length`; `curl --upload-file` sets it for an ordinary file.

The response reports `status: "partial"` or `status: "complete"`, the stored `offset`, the total `size`, and the expected SHA-256. The destination is published only after the declared size and hash match. An incomplete or failed transfer leaves the previous destination unchanged. A zero-byte upload still requires a zero-length PUT so that the receiver can confirm completion.

The default `overwrite: false` refuses to replace an existing destination, including a file created by another writer after the transfer URL was issued. Use `overwrite: true` only when replacing an existing regular file is intended. The publisher records that file's identity and metadata at preparation; it refuses to commit if another writer changes the destination before completion.

### Resume an interrupted upload

Query the same URL before retrying:

```sh
curl --fail-with-body --head "$TRANSFER_URL"
```

If the previous PUT is still finishing, HEAD can return 409. Wait briefly and query again before choosing the resume offset. A successful response includes:

| Header | Meaning |
| --- | --- |
| `Upload-Offset` | Number of bytes stored for this upload. |
| `Upload-Length` | Declared complete file length. |
| `Upload-Complete` | `true` after the verified file has been published; otherwise `false`. |

When the upload is incomplete, send the remaining bytes with `Upload-Offset` set to the value returned by HEAD and `Content-Length` set to the size of this remaining segment. For example, this Python program resumes using a local file without reading the whole file into memory:

```python
from contextlib import closing
import http.client
import os
from urllib.parse import urlsplit

source = "archive.bin"
url = urlsplit(os.environ["TRANSFER_URL"])
if url.scheme != "https" or url.username or url.password or url.fragment:
    raise ValueError("Use the exact HTTPS transfer URL")
target = url.path + ("?" + url.query if url.query else "")

with closing(http.client.HTTPSConnection(url.hostname, url.port or 443)) as connection:
    connection.request("HEAD", target)
    response = connection.getresponse()
    if response.status != 200:
        raise RuntimeError(f"HEAD failed: {response.status}")
    offset = int(response.getheader("Upload-Offset"))
    total = int(response.getheader("Upload-Length"))
    complete = response.getheader("Upload-Complete") == "true"
    response.read()

    if os.path.getsize(source) != total:
        raise ValueError("Local file length changed; prepare a new transfer")
    if not complete:
        with open(source, "rb") as file:
            file.seek(offset)
            connection.request(
                "PUT", target, body=file,
                headers={
                    "Content-Type": "application/octet-stream",
                    "Content-Length": str(total - offset),
                    "Upload-Offset": str(offset),
                },
            )
            response = connection.getresponse()
            result = response.read().decode()
            if response.status != 200:
                raise RuntimeError(f"PUT failed: {response.status}: {result}")
            print(result)
```

The local file must remain the same file that was hashed when the upload was prepared. An incorrect offset returns HTTP 409 and does not append the segment. A PUT on an already completed upload also returns 409; use HEAD to determine whether a response was lost after successful completion.

To cancel an incomplete transfer and remove its temporary data:

```sh
curl --fail-with-body --request DELETE "$TRANSFER_URL"
```

A cancelled active upload returns 204. If its final commit is already in progress, DELETE returns 409; inspect HEAD after it finishes. Cancelling a completed upload returns a receipt with `cancelled: false` and removes the transfer capability, without deleting the published file.

Expiry also removes unfinished transfer state. Receiver or publisher restarts invalidate their in-memory transfer state; request a fresh URL after a restart. Restart recovery is separate from resuming an interrupted HTTP request while the services remain running.

## Download

Request a URL from the root shell:

```text
download {"path":"/_users/<owner>/DEVICE/files/archive.bin"}
```

The result gives the exact HTTPS URL, `method: "GET"`, byte length, SHA-256, and expiry. Download the raw bytes:

```sh
curl --fail-with-body --output archive.bin "$TRANSFER_URL"
```

Verify the downloaded size and SHA-256 against the preparation result. If the source file changes after preparation, GET and range requests return HTTP 409; request a new URL for the changed file. To resume a partial download:

```sh
curl --fail-with-body --continue-at - --output archive.bin "$TRANSFER_URL"
```

The endpoint supports a single HTTP byte range. A valid range returns HTTP 206 with `Content-Range`; an invalid or multiple range request returns 416. A resumed local file must contain the unchanged prefix from this same transfer.

## Limits and failure behavior

- Each file is at most 8 GiB. Streaming bounds memory use; the publisher still needs disk space for the complete temporary upload.
- A transfer stays inside its configured native mount. Parent traversal, symlinks, non-regular files, and internal temporary-file paths are rejected.
- URLs identify one direction and one file. They cannot be used to choose another path or an arbitrary remote URL.
- Uploads verify both length and SHA-256 before publication. Creating a destination requires a filesystem operation that can commit without replacing another file; unsupported filesystems fail rather than copying a partial result into the final filename.
- Original credentials, access decisions, and mount restrictions are rechecked when the URL is used. Expiry, cancellation, changed permissions, or a publisher configuration change can invalidate a transfer.
- Small text edits, log tails, and short inline data can continue using `read`, `write`, `create`, and `append`. Their existing MCP payload limits remain unchanged.

## Reproduce the integration checks

On Linux, build the client and receiver, then run:

```sh
python3 tests/file-transfer.py --bin-dir /path/to/debug
python3 tests/device-transfer.py --bin-dir /path/to/debug
python3 tests/device-transfer.py --bin-dir /path/to/debug --lan
```

The Linux `--lan` fixture uses unprivileged network namespaces, iproute2 and netem. It checks both directions, breaks the data link mid-range and verifies the relayed remainder and final SHA-256.

The device-copy fixture starts two real publishers and an isolated TLS receiver. It exercises bidirectional 17 MiB copies, empty files, Unicode paths, destination protection, credential isolation, lost initial responses, and cancellation. Supply `--meter /path/to/meter` to exercise WAG policy and workload isolation with the real authorization service.

The URL-transfer fixture starts isolated loopback TLS services with synthetic credentials. It checks a 17 MiB single-request upload, full and ranged downloads, resumption, interrupted bodies, size and digest failures, concurrent file changes, cancellation, read-only mounts, path restrictions, expired issuing credentials, and mount reloads. It reports which checks actually passed; it does not contact production services. Transfer-token lifetime and Meter-specific permission behavior have separate unit or access-service checks.

To include live lock and parent-directory permission changes with the real Meter access service, supply its built binary. This creates synthetic local accounts and confirms their synthetic actions inside the isolated fixture:

```sh
python3 tests/file-transfer.py --bin-dir /path/to/debug --meter /path/to/meter
```
