package app.ssmcp.relay;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.*;
import java.net.*;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Base64;
import java.util.HashMap;
import java.util.Map;
import java.util.function.Consumer;
import javax.net.ssl.HttpsURLConnection;
import static java.nio.charset.StandardCharsets.UTF_8;

/** Meter OAuth for an MCP consumer. Publisher credentials are never requested. */
final class Login implements AutoCloseable {
    private static final String MANAGEMENT = "ssmcp_management_endpoint";
    private static final String CALLBACK = "/callback";
    private final String endpoint;
    private volatile ServerSocket listener;
    private volatile boolean cancelled;

    private final boolean preferPasskey;
    Login(String endpoint) { this(endpoint,false); }
    Login(String endpoint,boolean preferPasskey){ this.endpoint=endpoint;this.preferPasskey=preferPasskey; }

    @Override public synchronized void close() {
        cancelled = true;
        notifyAll();
        ServerSocket s = listener;
        if (s != null) try { s.close(); } catch (IOException ignored) {}
    }

    private void checkActive() throws IOException {
        if (cancelled) throw new IOException("已取消登录");
    }

    // Match authorities before opening the browser and again before sending a refresh token.
    private static String origin(String address) throws IOException {
        URI u;
        try { u = URI.create(address); }
        catch (IllegalArgumentException e) { throw new IOException("中继地址无效"); }
        if (!"https".equals(u.getScheme()) || u.getHost() == null || u.getUserInfo() != null
                || u.getRawQuery() != null || u.getRawFragment() != null
                || u.getPort() == 0 || u.getPort() > 65535 || !u.equals(u.normalize())) {
            throw new IOException("需要有效的 HTTPS 中继地址");
        }
        return "https://" + u.getRawAuthority();
    }

    private static String same(String base, String address) throws IOException {
        if (!origin(address).equals(base)) throw new IOException("授权服务器与中继地址不匹配");
        return address;
    }

    private static String management(String base, JSONObject source) throws IOException {
        if (!source.has(MANAGEMENT)) return null;
        String endpoint = same(base, field(source, MANAGEMENT));
        switch (endpoint.substring(base.length())) {
            case "/client-oauth/mobile":
            case "/oauth/mobile":
            case "/ssmcp/oauth/mobile":
                return endpoint;
            default: throw new IOException("不支持此管理接口地址");
        }
    }

    private static String random() {
        byte[] bytes = new byte[32];
        new SecureRandom().nextBytes(bytes);
        return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes);
    }

    private static String form(String... pairs) throws IOException {
        StringBuilder data = new StringBuilder();
        for (int i = 0; i < pairs.length; i += 2) {
            if (i > 0) data.append('&');
            data.append(pairs[i]).append('=').append(URLEncoder.encode(pairs[i + 1], "UTF-8"));
        }
        return data.toString();
    }

    private static JSONObject request(String url, String body, boolean registration) throws IOException {
        HttpsURLConnection c = (HttpsURLConnection) new URL(url).openConnection();
        try {
            c.setInstanceFollowRedirects(false);
            c.setUseCaches(false);
            c.setConnectTimeout(10000);
            c.setReadTimeout(15000);
            c.setRequestProperty("Accept", "application/json");
            if (body != null) {
                c.setDoOutput(true);
                c.setRequestMethod("POST");
                c.setRequestProperty("Content-Type", registration
                        ? "application/json" : "application/x-www-form-urlencoded");
                byte[] data = body.getBytes(UTF_8);
                c.setFixedLengthStreamingMode(data.length);
                try (OutputStream out = c.getOutputStream()) { out.write(data); }
            }
            int status = c.getResponseCode();
            if (status < 200 || status >= 300) {
                if (url.endsWith("/client-oauth/complete")) {
                    if (status == 410) throw new IOException("GitHub 验证已过期，请重新登录");
                    if (status == 403) throw new IOException("GitHub 未批准登录，请使用中继所有者账号");
                    if (status >= 500 || status == 429) throw new RetryLater();
                }
                if (registration && (status == 400 || status == 403 || status == 404)) {
                    throw new IOException("此中继暂不接受 Android 登录，请使用中继网页或 MCP 访问令牌");
                }
                if (body != null && (status == 400 || status == 401))
                    throw new IOException("登录授权已失效，请重新登录");
                throw new IOException("无法完成中继登录 (HTTP " + status + ")");
            }
            try (InputStream stream = c.getInputStream()) {
                ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                byte[] chunk = new byte[4096];
                int count;
                while ((count = stream.read(chunk)) > 0) {
                    if (bytes.size() + count > 128 * 1024) throw new IOException("授权响应过大");
                    bytes.write(chunk, 0, count);
                }
                return new JSONObject(bytes.toString("UTF-8"));
            } catch (JSONException e) {
                // Parser exceptions may echo the contents of a token response.
                throw new IOException("无法识别中继的授权响应");
            }
        } finally { c.disconnect(); }
    }

    private static String field(JSONObject value, String name) throws IOException {
        Object raw = value.opt(name);
        if (!(raw instanceof String) || ((String) raw).isEmpty()
                || ((String) raw).contains("\n") || ((String) raw).contains("\r"))
            throw new IOException("授权响应缺少有效的 " + name);
        return (String) raw;
    }

    private static final class RetryLater extends IOException {}

    private synchronized void pause(int seconds) throws IOException {
        checkActive();
        try { wait(seconds * 1000L); }
        catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new IOException("已取消登录");
        }
        checkActive();
    }

    // The browser need not return to the relay after GitHub confirms the device.
    private String complete(String issuer, String state, String body) throws IOException {
        long until = System.nanoTime() + 600_000_000_000L;
        int failures = 0;
        while (System.nanoTime() < until) {
            checkActive();
            JSONObject reply;
            try {
                reply = request(issuer + "/complete", body, false);
                failures = 0;
            } catch (SocketException | InterruptedIOException | UnknownHostException | RetryLater transientError) {
                if (++failures > 5) throw new IOException("无法连接中继，请检查网络后重试");
                pause(Math.min(15, 1 << failures));
                continue;
            }
            checkActive();
            String status = field(reply, "status");
            if ("pending".equals(status)) {
                int delay = reply.optInt("interval", 5);
                if (delay < 1 || delay > 600) throw new IOException("中继返回的等待时间无效");
                pause(delay);
                continue;
            }
            if (!"approved".equals(status) || !state.equals(reply.optString("state"))
                    || !issuer.equals(reply.optString("iss"))) throw new IOException("登录确认与本次请求不匹配");
            return field(reply, "code");
        }
        throw new IOException("GitHub 验证已过期，请重新登录");
    }

    JSONObject signIn(Consumer<String> openBrowser, Runnable returnToApp, Consumer<String> onActivation) throws Exception {
        checkActive();
        String base = origin(endpoint);
        String path = URI.create(endpoint).getRawPath();
        if (!path.equals("/mcp") && !path.startsWith("/mcp/"))
            throw new IOException("需要中继的 MCP 地址");
        JSONObject resource = request(base + "/.well-known/oauth-protected-resource" + path, null, false);
        JSONArray servers = resource.optJSONArray("authorization_servers");
        if (!endpoint.equals(resource.optString("resource")) || servers == null || servers.length() != 1)
            throw new IOException("中继返回的资源地址或授权服务器不匹配");
        String issuer = same(base, servers.optString(0));
        String suffix = issuer.substring(base.length());
        if (suffix.endsWith("/")) suffix = suffix.substring(0, suffix.length() - 1);
        checkActive();
        JSONObject metadata = request(base + "/.well-known/oauth-authorization-server" + suffix, null, false);
        if (!issuer.equals(metadata.optString("issuer"))) throw new IOException("授权服务器身份不匹配");
        String authorize = same(base, field(metadata, "authorization_endpoint"));
        String register = same(base, field(metadata, "registration_endpoint"));
        String token = same(base, field(metadata, "token_endpoint"));
        boolean handoff = issuer.equals(base + "/client-oauth")
                && (issuer + "/complete").equals(metadata.optString("ssmcp_completion_endpoint"));
        // Management consent covers the account and is unavailable on a scoped MCP resource.
        String management = path.equals("/mcp") ? management(base, metadata) : null;
        boolean account=management!=null && metadata.optBoolean("ssmcp_account_management");
        boolean providerPasskey="oidc".equals(metadata.optString("ssmcp_passkey_provider"));
        if(preferPasskey&&!metadata.optBoolean("ssmcp_passkeys")&&!providerPasskey)
            throw new IOException("此中继未声明通行密钥支持，请使用普通登录");
        String scope = management == null ? "mcp" : "mcp ssmcp.manage";
        String state = random(), verifier = random();
        String challenge = Base64.getUrlEncoder().withoutPadding().encodeToString(
                MessageDigest.getInstance("SHA-256").digest(verifier.getBytes(UTF_8)));
        String redirect, client, code;
        Map<String,String> response;
        try (ServerSocket socket = new ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))) {
            listener = socket;
            checkActive();
            redirect = "http://127.0.0.1:" + socket.getLocalPort() + CALLBACK;
            JSONObject registration = new JSONObject()
                    .put("client_name", "SSMCP Android")
                    .put("redirect_uris", new JSONArray().put(redirect))
                    .put("token_endpoint_auth_method", "none")
                    .put("grant_types", new JSONArray().put("authorization_code").put("refresh_token"))
                    .put("response_types", new JSONArray().put("code"));
            JSONObject result = request(register, registration.toString(), true);
            client = field(result, "client_id");
            JSONArray redirects = result.optJSONArray("redirect_uris");
            if (!"none".equals(result.optString("token_endpoint_auth_method", "none"))
                    || (redirects != null && (redirects.length() != 1 || !redirect.equals(redirects.optString(0)))))
                throw new IOException("此中继不支持应用回调登录");
            checkActive();
            openBrowser.accept(authorize + "?" + form("response_type", "code", "client_id", client,
                    "redirect_uri", redirect, "state", state, "code_challenge", challenge,
                    "code_challenge_method", "S256", "scope", scope, "resource", endpoint)
                    + (account ? "&ssmcp_account=1" : "")
                    + (preferPasskey ? "&ssmcp_passkey=1&login_hint=passkey" : "")
                    + (handoff ? "&ssmcp_completion=loopback" : ""));
            try {
                response = callback(socket, state, issuer, handoff);
            } catch (SocketTimeoutException expired) {
                throw new IOException("登录已过期，请重新登录");
            }
        } finally { listener = null; }
        checkActive();
        if (response.containsKey("ssmcp_pending")) {
            onActivation.accept(activation(response));
            code = complete(issuer, state, form("client_id", client, "code_verifier", verifier,
                    "resource", endpoint, "redirect_uri", redirect, "receipt", response.get("ssmcp_pending")));
        } else {
            code = response.get("code");
        }
        checkActive();
        returnToApp.run();
        JSONObject session = new JSONObject().put("resource", endpoint).put("issuer", issuer)
                .put("client_id", client).put("token_endpoint", token);
        if (management != null) session.put(MANAGEMENT, management);
        if (metadata.optBoolean("ssmcp_passkeys")) session.put("passkeys",true);
        if (providerPasskey) session.put("delegated_passkeys",true);
        return exchange(session, form("grant_type", "authorization_code", "code", code,
                "code_verifier", verifier, "redirect_uri", redirect));
    }

    // The caller serializes refreshes per relay and atomically persists the returned session.
    static JSONObject refresh(JSONObject previous) throws Exception {
        return exchange(previous, form("grant_type", "refresh_token", "refresh_token",
                field(previous, "refresh_token")));
    }

    private static JSONObject exchange(JSONObject session, String grant) throws Exception {
        String resource = field(session, "resource"), base = origin(resource);
        same(base, field(session, "issuer"));
        String destination = same(base, field(session, "token_endpoint"));
        String management = management(base, session);
        if (management != null) grant += "&" + form("scope", "mcp ssmcp.manage");
        JSONObject reply = request(destination, grant + "&" + form(
                "client_id", field(session, "client_id"), "resource", resource), false);
        long ttl = reply.optLong("expires_in", 0);
        String scope = reply.optString("scope", "mcp");
        boolean valid = scope.equals("mcp") || (management != null
                && (scope.equals("mcp ssmcp.manage") || scope.equals("ssmcp.manage mcp")));
        if (ttl < 1 || !"Bearer".equalsIgnoreCase(reply.optString("token_type"))
                || !valid)
            throw new IOException("未获得有效的 MCP 授权");
        String refresh = reply.has("refresh_token") ? field(reply, "refresh_token") : field(session, "refresh_token");
        JSONObject updated = new JSONObject(session.toString()).put("access_token", field(reply, "access_token"))
                .put("refresh_token", refresh).put("expires_at", System.currentTimeMillis() / 1000 + ttl);
        updated.remove("management_token");
        if (management != null && !reply.isNull("management_token"))
            updated.put("management_token", field(reply, "management_token"));
        return updated;
    }

    private static String activation(Map<String,String> params) {
        return "https://github.com/login/device?user_code=" + params.get("user_code");
    }

    private static Map<String,String> callback(ServerSocket server, String state, String issuer, boolean handoff) throws IOException {
        long until = System.nanoTime() + 600_000_000_000L;
        String expectedHost = "127.0.0.1:" + server.getLocalPort();
        while (System.nanoTime() < until) {
            server.setSoTimeout((int) Math.max(1, (until - System.nanoTime()) / 1_000_000));
            Map<String, String> params;
            try (Socket socket = server.accept()) {
                socket.setSoTimeout(1800);
                params = parse(socket.getInputStream(), expectedHost);
                if (!state.equals(params.get("state")) || (params.containsKey("iss") && !issuer.equals(params.get("iss"))))
                    continue;
                if (params.containsKey("ssmcp_pending")) {
                    if (!handoff || !issuer.equals(params.get("iss")) || params.containsKey("code")
                            || params.containsKey("error") || !params.get("ssmcp_pending").matches("[A-Za-z0-9_-]{43}")
                            || !params.getOrDefault("user_code", "").matches("[a-zA-Z0-9-]{1,64}")) continue;
                    // Only the public GitHub user code leaves this socket. Never forward
                    // arbitrary URLs, state, the receipt or the proof of possession.
                    String redirect = "HTTP/1.1 303 See Other\r\nLocation: " + activation(params)
                            + "\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n"
                            + "Content-Length: 0\r\nConnection: close\r\n\r\n";
                    try { socket.getOutputStream().write(redirect.getBytes(UTF_8)); } catch (IOException ignored) {}
                    return params;
                }
                if (!params.containsKey("error") && params.getOrDefault("code","").isEmpty()) continue;
                String message = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'>"
                        + "<meta name=color-scheme content='light dark'><title>SSMCP</title><h2>SSMCP</h2>"
                        + (params.containsKey("error") ? "<p>登录未完成，请关闭此页返回应用。</p>"
                        : "<p>正在返回 SSMCP。如果没有自动返回，请关闭此页。</p>");
                String response = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n"
                        + "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n"
                        + "Content-Security-Policy: default-src 'none'\r\nConnection: close\r\n\r\n" + message;
                try { socket.getOutputStream().write(response.getBytes(UTF_8)); } catch (IOException ignored) {}
            } catch (SocketTimeoutException | SocketException | IllegalArgumentException ignored) {
                if (server.isClosed()) throw new IOException("已取消登录");
                continue; // Ignore malformed requests and browser preconnects.
            }
            if (params.containsKey("error")) throw new IOException("浏览器未批准登录");
            String code = params.get("code");
            if (code != null && !code.isEmpty()) return params;
        }
        throw new IOException("登录已超时，请重试");
    }

    private static Map<String, String> parse(InputStream stream, String expectedHost) throws IOException {
        BufferedInputStream in = new BufferedInputStream(stream);
        StringBuilder lines = new StringBuilder();
        Map<String, String> params = new HashMap<>();
        while (lines.length() < 16384) {
            int c = in.read();
            if (c < 0) return params;
            lines.append((char) c);
            int n = lines.length();
            if (c != '\n' || n < 4 || !lines.substring(n - 4).equals("\r\n\r\n")) continue;
            String[] headers = lines.toString().split("\r\n");
            String[] start = headers[0].split(" ");
            if (start.length != 3 || !start[0].equals("GET") || !start[1].startsWith(CALLBACK + "?")) return params;
            boolean host = false;
            for (String h : headers) {
                if (!h.regionMatches(true, 0, "Host:", 0, 5)) continue;
                if (host || !expectedHost.equals(h.substring(5).trim())) return params;
                host = true;
            }
            if (!host) return params;
            for (String field : start[1].substring(CALLBACK.length() + 1).split("&")) {
                int pos = field.indexOf('=');
                if (pos < 1) continue;
                String name = URLDecoder.decode(field.substring(0, pos), "UTF-8");
                String value = URLDecoder.decode(field.substring(pos + 1), "UTF-8");
                if (params.put(name, value) != null) throw new IllegalArgumentException();
            }
            return params;
        }
        return params;
    }
}
