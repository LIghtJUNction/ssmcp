## Control a harness with p2mcp

p2mcp forwards the harness's model requests to you. Complete the loop: receive a request, respond with native tool calls, read their results, and continue the same conversation.

### Locate or launch one conversation

List the controller directory and read the executable schemas needed for the task:

```text
ls /_users/DEVICE/p2mcp
read /_users/<owner>/DEVICE/p2mcp/list_sessions
exec /_users/<owner>/DEVICE/p2mcp/list_sessions {"workspace":"/absolute/PROJECT","active":true}
```

Match the exact workspace and task preview before taking control. Reuse the intended conversation unless the user requested a new one. A single active request can still belong to another task. `list_models` is useful only when the configured model itself needs discovery or diagnosis.

An empty active list can mean that the harness is executing a tool or retrying. If its conversation ID is known, receive from that conversation with a bounded wait. Otherwise, query the same workspace without the active filter and check the intended process before creating a replacement.

After confirming that no reusable harness exists and the task permits a new session, launch the configured harness on that device using a published execution capability:

```sh
p2mcp wrap codex -C /absolute/PROJECT "AUTHORIZED TASK"
```

Use a real PTY or an installed terminal for an interactive harness, retain its process identity, and preserve its configured permissions. A non-interactive task may use the harness's advertised batch mode. After an uncertain launch, check the process and filtered sessions before launching again. Inspect `wrap --help` or the harness's help only when its invocation is unknown.

### Read the request without dumping the tool catalog

Start with the selected active request:

```text
exec /_users/<owner>/DEVICE/p2mcp/receive {"request_id":"REQUEST_ID","include_tools":false}
exec /_users/<owner>/DEVICE/p2mcp/inspect_request {"request_id":"REQUEST_ID","path":"/tools","limit":16384}
```

Read the native instructions and relevant messages. Inspect only the tool definitions needed for the next action. `inspect_request` uses a JSON Pointer inside the native request; `/tools` is not inside the receive envelope. Follow `next_offset` with the same request and path when a page is incomplete; use `/tools/INDEX` after locating an entry. Partial inspection does not produce a context cursor. For a large message history, inspect `/input` (or the protocol\'s actual message field) and its entries in bounded pages. Reuse a receive cursor only after the preceding context has been retained or reconstructed.

Retain the complete receive result and its `cursor`. Prefer `structuredContent`, parsing text only when it is absent. Keep raw results available without printing both copies, the entire tool catalog, or binary data into the conversation. Do not omit instructions or tool results needed to choose the next action.

### Respond, inspect results, and repeat

Use the actual native tool name and schema. For a request that advertises `exec_command`, a minimal read-only call is:

```text
exec /_users/<owner>/DEVICE/p2mcp/respond {"request_id":"REQUEST_ID","text":"I will inspect the project.","tool_calls":[{"id":"UNIQUE_CALL_ID","name":"exec_command","type":"function","arguments":{"cmd":"pwd","workdir":"/absolute/PROJECT","yield_time_ms":1000,"max_output_tokens":1000}}]}
exec /_users/<owner>/DEVICE/p2mcp/receive {"conversation_id":"CONVERSATION_ID","cursor":"CURSOR","include_tools":false,"wait_ms":10000}
```

Generate a fresh tool-call ID and preserve an advertised namespace. Function tools use `arguments`; custom tools use `type: "custom"` and raw `input`. Do not substitute a shell command for a native tool whose schema differs.

Keep `conversation_id` across turns. Each response or retry can create a new `request_id`; respond to the newly returned active request. `session_id` is a legacy request-ID alias, not the conversation ID. Use `session_hash` by itself when choosing the short-ID form.

Inspect exit codes and actual outputs before proceeding. `delivered: true` means the response reached the harness. Continue until the requested task is complete and checked, then send final text through `respond`. If a request ended, receive the next active request in the same conversation; never repeat a completed mutation merely to recover control. Omit `cursor` to recover a full view when the preceding context has been lost.
