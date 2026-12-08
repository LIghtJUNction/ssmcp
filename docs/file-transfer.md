# Transfer files over HTTPS

Use the root MCP shell to request a transfer URL, then send the file bytes with an HTTP client. This keeps binary data out of MCP JSON arguments and allows files up to 8 GiB. The receiver and the selected publisher must both support the transfer commands.

For ordinary OAuth sessions, a transfer URL is a temporary capability: possession of it permits the specific upload or download. It lasts for at most 15 minutes and stops working sooner if its original authorization expires or access is revoked. Keep it private and use the exact returned URL. The original MCP bearer token is never returned with it.

WAG workload sessions return `requires_authorization: true`. Every request to that transfer URL, including `HEAD` and `DELETE`, must include `Authorization: Bearer <the access token that created the URL>`. Another workload token and a newly exchanged token cannot use it. After token renewal, create a new transfer URL. Current workload policy is checked again when the URL is used. See [workload authorization](workload-authorization.md).

## Mount a directory explicitly

Transfers use configured native file or directory mounts. They do not expose arbitrary filesystem paths and do not work through a CLI mount such as `/bash`.

Create the directory on the publisher and add it to that publisher's configuration:

```toml
[mounts]
"/files" = "dir:~/Transfers"
```

The directory must already exist. Use `ls /_hosts/DEVICE` to find the device and its actual mount name. The current transfer commands require an absolute path under your own `/_hosts/DEVICE/...` namespace and must be called from the root shell. Relative paths, `resume` commands, shared `/_users` paths, and sub-root MCP endpoints are not supported.

Read-only mounts permit downloads and reject uploads. Existing file access rules, password locks, and traffic accounting still apply. A successful request to create a URL does not freeze those permissions; they are checked again when the URL is used.

## Upload

First determine the local file's byte length and SHA-256. Send this command to the root MCP shell, replacing the path, size, and hash with your actual values:

```text
upload {"path":"/_hosts/DEVICE/files/archive.bin","size":17825792,"sha256":"<64 lowercase hexadecimal characters>","overwrite":false}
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
download {"path":"/_hosts/DEVICE/files/archive.bin"}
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

Build the client and receiver, then run:

```sh
python3 tests/file-transfer.py --bin-dir /path/to/debug
```

The fixture starts isolated loopback TLS services with synthetic credentials. It checks a 17 MiB single-request upload, full and ranged downloads, resumption, interrupted bodies, size and digest failures, concurrent file changes, cancellation, read-only mounts, path restrictions, expired issuing credentials, and mount reloads. It reports which checks actually passed; it does not contact production services. Transfer-token lifetime and Meter-specific permission behavior have separate unit or access-service checks.

To include live lock and parent-directory permission changes with the real Meter access service, supply its built binary. This creates synthetic local accounts and confirms their synthetic actions inside the isolated fixture:

```sh
python3 tests/file-transfer.py --bin-dir /path/to/debug --meter /path/to/meter
```
