package app.ssmcp.relay;

import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import org.json.JSONObject;

// JVM loopback test. Run with assertions enabled and org.json on the classpath.
public final class McpNegotiationTest {
    private static final String VERSION = "2026-07-28";
    private static final String PREFIX = "io.modelcontextprotocol/";

    public static void main(String[] args) throws Exception {
        assert Mcp.diagnose(new Mcp.FhsUnavailable())==Mcp.Diagnosis.LAYOUT;
        assert Mcp.diagnose(new java.net.UnknownHostException())==Mcp.Diagnosis.NETWORK;
        assert Mcp.diagnose(new java.net.SocketTimeoutException())==Mcp.Diagnosis.NETWORK;
        assert Mcp.diagnose(new javax.net.ssl.SSLException("fixture"))==Mcp.Diagnosis.CERTIFICATE;
        assert Mcp.diagnose(new Mcp.HumanAction("https://example.invalid/approval"))==Mcp.Diagnosis.APPROVAL;
        for (String mode : Arrays.asList("modern", "old", "suggest", "mismatch", "denied", "unauthorized", "unavailable", "no-common")) {
            check(mode);
        }
    }

    private static void check(String mode) throws Exception {
        HttpServer server = HttpServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
        List<String> methods = new ArrayList<>();
        String legacy = mode.equals("suggest") ? "2025-06-18" : "2025-11-25";
        server.createContext("/mcp", exchange -> {
            try {
                if (exchange.getRequestMethod().equals("DELETE")) {
                    methods.add("DELETE");
                    exchange.sendResponseHeaders(204, -1);
                    return;
                }
                JSONObject rpc = new JSONObject(new String(exchange.getRequestBody().readAllBytes(), StandardCharsets.UTF_8));
                String method = rpc.getString("method");
                methods.add(method);
                JSONObject params = rpc.getJSONObject("params");
                JSONObject reply = new JSONObject().put("jsonrpc","2.0").put("id",rpc.opt("id"));
                JSONObject result = new JSONObject();
                boolean probe = method.equals("server/discover");
                boolean modern = mode.equals("modern");
                if (modern || probe) {
                    assert method.equals(exchange.getRequestHeaders().getFirst("Mcp-Method"));
                    assert VERSION.equals(exchange.getRequestHeaders().getFirst("MCP-Protocol-Version"));
                    assert !exchange.getRequestHeaders().containsKey("Mcp-Session-Id");
                    assert VERSION.equals(params.getJSONObject("_meta").getString(PREFIX+"protocolVersion"));
                    params.getJSONObject("_meta").getJSONObject(PREFIX+"clientCapabilities");
                }
                int status = 200;
                if (probe && !modern) {
                    if (mode.equals("old") || mode.equals("denied") || mode.equals("unauthorized") || mode.equals("unavailable")) {
                        exchange.sendResponseHeaders(mode.equals("old") ? 400 : mode.equals("unauthorized") ? 401 : mode.equals("unavailable") ? 503 : 403, -1);
                        return;
                    }
                    status = 400;
                    String offered = mode.equals("no-common") ? "2099-01-01" : legacy;
                    reply.put("error", new JSONObject().put("code", mode.equals("mismatch") ? -32020 : -32022)
                            .put("data", new JSONObject().append("supported",offered)));
                } else if (method.equals("initialize") || probe) {
                    result.put("capabilities", new JSONObject().put("tools",new JSONObject()));
                    JSONObject serverInfo = new JSONObject().put("name","ssmcp-filesystem").put("version","1");
                    if (modern) {
                        result.append("supportedVersions", VERSION).put("_meta",new JSONObject().put(PREFIX+"serverInfo",serverInfo));
                    } else {
                        assert legacy.equals(params.getString("protocolVersion"));
                        exchange.getResponseHeaders().set("Mcp-Session-Id","session");
                        result.put("protocolVersion",legacy).put("serverInfo",serverInfo);
                    }
                } else {
                    if (!modern) {
                        assert "session".equals(exchange.getRequestHeaders().getFirst("Mcp-Session-Id"));
                        assert legacy.equals(exchange.getRequestHeaders().getFirst("MCP-Protocol-Version"));
                    }
                    if (method.equals("notifications/initialized")) {
                        exchange.sendResponseHeaders(202, -1);
                        return;
                    }
                    if (method.equals("tools/list")) result.append("tools",new JSONObject().put("name","shell"));
                    else {
                        assert method.equals("tools/call");
                        if (modern) assert "shell".equals(exchange.getRequestHeaders().getFirst("Mcp-Name"));
                        JSONObject meta = params.optJSONObject("_meta");
                        if ("ls".equals(params.getJSONObject("arguments").getString("command"))) {
                            assert "text".equals(meta.getString("ssmcp.dev/terminal"));
                            result.append("content", new JSONObject().put("type","text").put("text","foo/"));
                        } else {
                            assert meta == null || !meta.has("ssmcp.dev/terminal");
                            result.put("structuredContent",new JSONObject().put("path","/").put("entries",new org.json.JSONArray()));
                        }
                    }
                }
                if (modern) result.put("resultType","complete");
                if (status == 200) reply.put("result",result);
                byte[] payload = reply.toString().getBytes(StandardCharsets.UTF_8);
                exchange.getResponseHeaders().set("Content-Type","application/json");
                exchange.sendResponseHeaders(status,payload.length);
                exchange.getResponseBody().write(payload);
            } finally {
                exchange.close();
            }
        });
        server.start();
        boolean fail = Arrays.asList("mismatch","denied","unauthorized","unavailable","no-common").contains(mode);
        try (Mcp client = new Mcp("http://127.0.0.1:" + server.getAddress().getPort() + "/mcp","fixture")) {
            assert client.initialize().getString("protocolVersion").equals(mode.equals("modern") ? VERSION : legacy);
            assert client.list("/").length() == 0;
            JSONObject lines = client.terminal(new JSONObject().put("command","ls"));
            assert TerminalOutput.render(lines,"ls").equals("foo/");
            assert !fail;
        } catch (IOException ex) {
            if (!fail) throw ex;
            Mcp.Diagnosis expected=mode.equals("denied")?Mcp.Diagnosis.PERMISSION:
                    mode.equals("unauthorized")?Mcp.Diagnosis.AUTH:
                    mode.equals("unavailable")?Mcp.Diagnosis.UNAVAILABLE:
                    mode.equals("no-common")?Mcp.Diagnosis.VERSION:Mcp.Diagnosis.OTHER;
            assert Mcp.diagnose(ex)==expected : mode;
        } finally {
            server.stop(0);
        }
        List<String> expected = fail ? Arrays.asList("server/discover")
                : mode.equals("modern") ? Arrays.asList("server/discover","tools/list","tools/call","tools/call")
                : Arrays.asList("server/discover","initialize","notifications/initialized","tools/list","tools/call","tools/call","DELETE");
        assert methods.equals(expected) : methods;
        System.out.println(mode + " OK");
    }
}
