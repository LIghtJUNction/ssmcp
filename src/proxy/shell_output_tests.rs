//! Benign fixtures through the MCP request handler and terminal projection.
use super::*;
use crate::config::native::NativeMount;

const LIMIT: usize = 256 * 1024;

fn fixture(stdout: usize, stderr: usize, code: i32) -> String {
    format!(
        "exec /python {}",
        json!({"args":["-c",format!(
            "import sys; sys.stdout.write('O'*{stdout}); sys.stderr.write('E'*{stderr}); sys.exit({code})"
        )]})
    )
}

fn proxy() -> Arc<Proxy> {
    Proxy::new(Mounts::from([
        ("/".into(), Mount::Directory),
        (
            "/python".into(),
            Mount::Native(Arc::new(
                NativeMount::open(
                    &std::fs::canonicalize("/usr/bin/python3").unwrap(),
                    false,
                    false,
                )
                .unwrap(),
            )),
        ),
    ]))
}

async fn request(proxy: &Arc<Proxy>, command: &str, text: bool) -> Value {
    let mut meta = mcp::metadata("output-fixture");
    if text {
        meta[mcp::terminal::KEY] = json!("text");
    }
    let rpc = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"shell","arguments":{"command":command},"_meta":meta
    }});
    let request = Request::builder()
        .method("POST")
        .uri("/")
        .header(mcp::PROTOCOL_HEADER, mcp::MODERN)
        .header(mcp::METHOD, "tools/call")
        .header(mcp::NAME, "shell")
        .body(axum::body::Body::from(rpc.to_string()))
        .unwrap();
    let response = Sessions::new()
        .forward(proxy, "fixture", request, None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let rpc: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(rpc.get("error").is_none(), "{rpc}");
    rpc["result"].clone()
}

#[tokio::test]
async fn output_metadata_survives_single_compound_and_mock_renderer() {
    let proxy = proxy();
    let quiet = "exec /python {\"args\":[\"-c\",\"pass\"]}";
    for (out, err, code) in [
        (0, 0, 0),
        (LIMIT, 32, 0),
        (LIMIT + 1, 32, 7),
        (32, LIMIT + 1, 0),
        (LIMIT + 1, LIMIT + 1, 7),
        (LIMIT * 4, LIMIT * 4, 0),
    ] {
        let single = fixture(out, err, code);
        for command in [&single, &format!("{quiet}; {single}")] {
            let result = request(&proxy, command, false).await;
            let data = &result["structuredContent"];
            assert_eq!(data["exitCode"], code, "{command}");
            assert_eq!(result["isError"], code != 0);
            for (stream, size, letter) in [("stdout", out, "O"), ("stderr", err, "E")] {
                assert_eq!(data[stream], letter.repeat(size.min(LIMIT)));
                assert_eq!(
                    data[format!("{stream}Truncated")]
                        .as_bool()
                        .unwrap_or(false),
                    size > LIMIT
                );
                let content = result["content"][0]["text"].as_str().unwrap();
                assert_eq!(
                    content.contains(&format!("{stream} (truncated to 256 KiB):")),
                    size > LIMIT
                );
            }
            let rendered = request(&proxy, command, true).await;
            assert!(rendered.get("structuredContent").is_none());
            assert_eq!(rendered["isError"], code != 0);
            let text = rendered["content"][0]["text"].as_str().unwrap();
            assert_eq!(text.contains("[stdout truncated to 256 KiB]"), out > LIMIT);
            assert_eq!(text.contains("[stderr truncated to 256 KiB]"), err > LIMIT);
            assert_eq!(text.contains("[exit 7]"), code == 7);
            assert!(text.starts_with(&"O".repeat(out.min(LIMIT))));
            assert!(text.contains(&"E".repeat(err.min(LIMIT))));
        }
    }
}

#[tokio::test]
async fn output_metadata_preserves_gates_pipes_and_aggregate_errors() {
    let proxy = proxy();
    let quiet = "exec /python {\"args\":[\"-c\",\"pass\"]}";
    for (operator, expected_code) in [("&&", 7), ("||", 0), (";", 0)] {
        let result = request(
            &proxy,
            &format!("{} {operator} {quiet}", fixture(LIMIT + 1, 32, 7)),
            false,
        )
        .await;
        assert_eq!(result["structuredContent"]["exitCode"], expected_code);
        assert_eq!(result["structuredContent"]["stdoutTruncated"], true);
    }
    let piped = request(
        &proxy,
        &format!(
            "{} | exec /python {}",
            fixture(LIMIT + 1, 0, 0),
            json!({"args":["-c","import sys; sys.stdout.write(sys.stdin.read())"]})
        ),
        false,
    )
    .await;
    assert_eq!(piped["structuredContent"]["stdout"], "O".repeat(LIMIT));
    assert_eq!(piped["structuredContent"]["stdoutTruncated"], true);
    assert_eq!(piped["structuredContent"]["exitCode"], 0);
    let overflow = request(
        &proxy,
        &format!(
            "{}; {}",
            fixture(LIMIT / 2 + 1, 0, 0),
            fixture(LIMIT / 2 + 1, 0, 0)
        ),
        false,
    )
    .await;
    assert_eq!(overflow["isError"], true);
    assert_eq!(
        overflow["content"][0]["text"],
        "mounted command output exceeds 256 KiB per stream"
    );
}

#[tokio::test]
async fn output_metadata_uses_byte_limits_for_benign_unicode() {
    let proxy = proxy();
    // 87381 three-byte characters plus ASCII straddle the byte cap.
    for (tail, expected, truncated) in [("X", "X", false), ("XY", "X", true), ("界", "", true)] {
        let command = format!(
            "exec /python {}",
            json!({"args":["-c",format!(
                "import sys; sys.stdout.write('界'*87381 + '{tail}')"
            )]})
        );
        for command in [
            &command,
            &format!("exec /python {{\"args\":[\"-c\",\"pass\"]}}; {command}"),
        ] {
            let result = request(&proxy, command, false).await;
            let data = &result["structuredContent"];
            assert_eq!(data["stdout"], format!("{}{expected}", "界".repeat(87381)));
            assert_eq!(
                data["stdout"].as_str().unwrap().len(),
                262143 + expected.len()
            );
            assert_eq!(
                data["stdoutTruncated"].as_bool().unwrap_or(false),
                truncated
            );
            assert_eq!(data["exitCode"], 0);
        }
    }
}
