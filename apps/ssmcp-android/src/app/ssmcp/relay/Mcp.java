package app.ssmcp.relay;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.FilterInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Base64;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;

/** One authenticated MCP endpoint. Only access drafts can create pending requests. */
final class Mcp implements AutoCloseable {
    static final class Unauthorized extends IOException {
        Unauthorized() { super("登录已失效，请重新登录"); }
    }

    static final class Incompatible extends IOException {
        Incompatible(){super("中继与应用没有共同支持的 MCP 版本");}
    }
    enum Diagnosis { AUTH, PERMISSION, APPROVAL, VERSION, LAYOUT, UNAVAILABLE, NETWORK, CERTIFICATE, OTHER }
    static Diagnosis diagnose(Throwable error){
        if(error instanceof Unauthorized)return Diagnosis.AUTH;
        if(error instanceof Denied)return Diagnosis.PERMISSION;
        if(error instanceof HumanAction)return Diagnosis.APPROVAL;
        if(error instanceof Incompatible)return Diagnosis.VERSION;
        if(error instanceof FhsUnavailable)return Diagnosis.LAYOUT;
        if(error instanceof Unavailable)return Diagnosis.UNAVAILABLE;
        if(error instanceof javax.net.ssl.SSLException)return Diagnosis.CERTIFICATE;
        if(error instanceof java.net.UnknownHostException || error instanceof java.net.SocketException
                || error instanceof java.net.SocketTimeoutException)return Diagnosis.NETWORK;
        return Diagnosis.OTHER;
    }
    static final class FhsUnavailable extends IOException {
        FhsUnavailable(){super("此中继未开放完整只读 Linux 目录布局 / Full read-only Linux layout is unavailable on this relay");}
    }
    static final class Denied extends IOException { Denied(){super("当前账户无权访问此资源");} }
    static final class Unavailable extends IOException { Unavailable(){super("中继或设备暂时不可用");} }

    static final class HumanAction extends IOException {
        final String url;
        HumanAction(String url) {
            super("需要在中继上确认访问权限");
            this.url = url;
        }
    }

    private static final class Expired extends IOException {
        Expired() { super("会话已失效，请刷新"); }
    }
    private static final String MODERN = "2026-07-28";
    private static final String[] LEGACY = {"2025-11-25", "2025-06-18", "2025-03-26"};
    // Presentation helpers use the same exact supported protocol constants.
    static boolean modernProtocol(String v){return MODERN.equals(v);}
    static boolean legacyProtocol(String v){return Arrays.asList(LEGACY).contains(v);}
    private static final String MCP = "io.modelcontextprotocol/";
    private static final String DISCOVER = "server/discover";

    private static final class Handshake extends IOException {
        final String version;
        Handshake(String version) { this.version = version; }
    }

    private static String commonVersion(JSONArray versions) throws IOException {
        Set<String> offered = new HashSet<>();
        if (versions != null) {
            for (int i = 0; i < versions.length(); i++) offered.add(versions.optString(i));
        }
        if (offered.contains(MODERN)) return MODERN;
        for (String v : LEGACY) if (offered.contains(v)) return v;
        throw new Incompatible();
    }

    private static JSONObject clientInfo() throws JSONException {
        return new JSONObject().put("name", "ssmcp-android").put("version", "0.2.5");
    }

    private static final int PREVIEW = 65536;
    private static final int MAX_REPLY = 2 * 1024 * 1024;
    private static final int MAX_ITEMS = 8192;
    private final URI endpoint;
    private final String bearer,accountIdentity;
    private String session;
    private String version;
    private JSONObject info;
    private JSONArray toolList;
    private Boolean fhsLayout;
    private int serial;
    private boolean closed;

    Mcp(String endpoint, String bearer) { this(endpoint,bearer,""); }
    Mcp(String endpoint, String bearer,String identity) {
        this.endpoint = URI.create(endpoint);
        String host = this.endpoint.getHost();
        String scheme = this.endpoint.getScheme();
        boolean loopback = "http".equalsIgnoreCase(scheme) && "127.0.0.1".equals(host);
        if (host == null || (!loopback && !"https".equalsIgnoreCase(scheme))
                || this.endpoint.getRawUserInfo() != null || this.endpoint.getRawFragment() != null
                || this.endpoint.getRawQuery() != null || this.endpoint.getPort() == 0
                || this.endpoint.getPort() > 65535 || !this.endpoint.equals(this.endpoint.normalize())) {
            throw new IllegalArgumentException("请输入中继的 HTTPS 地址");
        }
        if (bearer == null || !bearer.matches("[!-~]+")) {
            throw new IllegalArgumentException("请输入有效的 MCP 访问令牌");
        }
        this.bearer = bearer;
        if(!identity.isEmpty()&&!AccountIdentity.valid(identity))throw new IllegalArgumentException("Invalid account identity");
        accountIdentity=identity;
    }

    synchronized JSONObject initialize() throws Exception {
        if (closed) throw new IOException("已断开中继");
        if (info != null) return info;
        try {
            JSONObject result;
            try {
                version = MODERN;
                result = post(DISCOVER, new JSONObject());
                String agreed = commonVersion(result.optJSONArray("supportedVersions"));
                if (!MODERN.equals(agreed)) throw new Handshake(agreed);
                JSONObject meta = result.optJSONObject("_meta");
                JSONObject server = meta == null ? null : meta.optJSONObject(MCP + "serverInfo");
                result.put("protocolVersion", agreed).put("serverInfo", server == null ? new JSONObject() : server);
            } catch (Handshake legacy) {
                version = null;
                result = post("initialize", new JSONObject().put("protocolVersion", legacy.version)
                        .put("capabilities", new JSONObject()).put("clientInfo", clientInfo()));
                String agreed = result.optString("protocolVersion");
                if (!Arrays.asList(LEGACY).contains(agreed)) {
                    throw new Incompatible();
                }
                version = agreed;
            }
            result.getJSONObject("capabilities");
            if (!MODERN.equals(version)) post("notifications/initialized", new JSONObject());
            info = result;
            return result;
        } catch (Exception error) {
            release();
            throw error;
        }
    }

    synchronized JSONArray tools() throws Exception {
        if (toolList == null) toolList = pages("tools");
        return toolList;
    }

    synchronized JSONArray resources() throws Exception {
        return pages("resources");
    }

    private boolean supports(String feature) throws Exception {
        return initialize().getJSONObject("capabilities").optJSONObject(feature) != null;
    }

    private JSONArray pages(String feature) throws Exception {
        JSONArray all = new JSONArray();
        if (!supports(feature)) return all;
        Set<String> seen = new HashSet<>();
        JSONObject params = new JSONObject();
        int total = 0;
        for (int i = 0; i < 32; i++) {
            JSONObject page = call(feature + "/list", params);
            JSONArray items = page.getJSONArray(feature);
            total += items.toString().length();
            if (total > MAX_REPLY || all.length() + items.length() > MAX_ITEMS) {
                throw new IOException("资源列表过大");
            }
            for (int j = 0; j < items.length(); j++) all.put(items.getJSONObject(j));
            String cursor = page.optString("nextCursor", "");
            if (page.isNull("nextCursor") || cursor.isEmpty()) return all;
            if (!seen.add(cursor)) break;
            params.put("cursor", cursor);
        }
        throw new IOException("中继返回的分页过多或重复");
    }

    // MCP resource URIs are opaque identifiers. Never open them as network URLs.
    synchronized String resource(String uri) throws Exception {
        if (!supports("resources")) throw new IOException("请从设备目录浏览挂载资源");
        JSONArray parts = call("resources/read", new JSONObject().put("uri", uri)).getJSONArray("contents");
        StringBuilder preview = new StringBuilder();
        for (int i = 0; i < parts.length(); i++) {
            JSONObject part = parts.getJSONObject(i);
            if (i > 0) preview.append('\n');
            if (part.opt("text") instanceof String) preview.append(part.getString("text"));
            else preview.append("无法预览二进制资源");
            if (preview.length() > PREVIEW) break;
        }
        return preview(preview.toString(), false);
    }

    synchronized boolean isRelayFilesystem() throws Exception {
        return "ssmcp-filesystem".equals(initialize().getJSONObject("serverInfo").optString("name"));
    }

    /** Only the actual authorized relay root's advertised full projection permits FHS. */
    synchronized boolean layout() throws Exception {
        if(fhsLayout!=null)return fhsLayout;
        if(!isRelayFilesystem())return fhsLayout=false;
        requireFilesystem();
        JSONObject reply=call("tools/call",shellRequest("layout"));
        if(reply.optBoolean("isError")){
            JSONObject data=reply.optJSONObject("structuredContent");
            if(data!=null&&"human_action_required".equals(data.optString("status"))&&managementLink(data.optString("url"),true))throw new HumanAction(data.getString("url"));
            if(data!=null&&(data.optInt("errno")==13||"permission_denied".equals(data.optString("status"))))throw new Denied();
            JSONArray content=reply.optJSONArray("content");
            JSONObject first=content==null?null:content.optJSONObject(0);
            String text=first==null?"":first.optString("text");
            if(FhsLayout.explicitLegacyError(text))return fhsLayout=false;
            throw new IOException("目录布局查询失败 / Layout capability query failed");
        }
        return fhsLayout=FhsLayout.full(reply.optJSONObject("structuredContent"));
    }

    private JSONObject fhsCall(String path,boolean read) throws Exception {
        if(path==null||!path.startsWith("/")||path.length()>4096)throw new IOException("无效路径");
        if(!path.equals("/"))for(String part:path.substring(1).split("/",-1))
            if(!segment(part)||part.indexOf('\\')>=0)throw new IOException("无效路径");
        if(!layout())throw new FhsUnavailable();
        JSONObject request=new JSONObject().put("schema",2).put("view","fhs")
                .put("op",read?"read":"ls").put("path",path);
        if(read)request.put("encoding","base64").put("offset",0).put("limit",PREVIEW);
        JSONObject result;
        try{result=post("tools/call",shellRequest("layout read "+request));}
        catch(Expired expired){
            // The new session must negotiate the same explicit capability before replaying a read.
            clear();initialize();
            if(!layout())throw new FhsUnavailable();
            result=post("tools/call",shellRequest("layout read "+request));
        }
        JSONObject data=result.optJSONObject("structuredContent");
        if(result.optBoolean("isError")){
            if(data!=null&&"human_action_required".equals(data.optString("status"))
                    && managementLink(data.optString("url"),true))throw new HumanAction(data.getString("url"));
            if(data!=null&&(data.optInt("errno")==13||"permission_denied".equals(data.optString("status"))))throw new Denied();
            JSONArray content=result.optJSONArray("content");
            JSONObject first=content==null?null:content.optJSONObject(0);
            String text=first==null?"":first.optString("text");
            if("read-only virtual layout is not enabled".equals(text)||"virtual layout file reads are not enabled".equals(text)
                    ||"read-only layout mount root is not enabled".equals(text))throw new FhsUnavailable();
            if(data!=null&&data.optInt("errno")==2)throw new IOException("目录不存在 / Directory not found");
            if(data!=null&&data.optInt("errno")==5)throw new Unavailable();
            throw new IOException("只读目录操作失败，请检查资源权限和设备状态 / Read-only layout operation failed");
        }
        if(data==null||!path.equals(data.optString("path")))throw new IOException("中继返回的路径不一致");
        return data;
    }

    synchronized JSONArray listFhs(String path) throws Exception {
        JSONObject data=fhsCall(path,false);
        if(!"directory".equals(data.optString("kind")))throw new IOException("中继返回了无效的目录");
        JSONArray entries=data.getJSONArray("entries");
        if(entries.length()>4096)throw new IOException("目录过大");
        Set<String> seen=new HashSet<>();
        for(int i=0;i<entries.length();i++){
            JSONObject item=entries.getJSONObject(i);
            if(!(item.opt("name") instanceof String))throw new IOException("中继返回了无效的目录项");
            String name=item.getString("name"),kind=item.optString("kind");
            String child=FhsLayout.child(path,name);
            if(!seen.add(name)||!child.equals(item.optString("path"))
                    ||!("directory".equals(kind)||"file".equals(kind)))throw new IOException("中继返回了无效的目录项");
            // Display metadata, never route a projected path into a legacy permission mutation.
            item.remove("can_manage");
            if(item.has("access_url")&&!managementLink(item.optString("access_url"),false))item.remove("access_url");
        }
        return entries;
    }

    synchronized String readFhs(String path) throws Exception {
        JSONObject data=fhsCall(path,true);
        byte[] bytes;
        if(!(data.opt("base64") instanceof String))throw new IOException("中继返回了无效的文件内容");
        try{bytes=Base64.getDecoder().decode(data.getString("base64"));}
        catch(IllegalArgumentException bad){throw new IOException("中继返回了无效的文件内容");}
        long size=FhsLayout.nonnegativeInteger(data,"size"),next=FhsLayout.nonnegativeInteger(data,"next_offset");
        Object eof=data.opt("eof");
        if(FhsLayout.nonnegativeInteger(data,"offset")!=0||next!=bytes.length||bytes.length>PREVIEW
                ||next!=Math.min(size,(long)PREVIEW)||!(eof instanceof Boolean)||((Boolean)eof)!=(next==size))
            throw new IOException("中继返回了无效的文件范围");
        try{
            String text=StandardCharsets.UTF_8.newDecoder().decode(java.nio.ByteBuffer.wrap(bytes)).toString();
            if(text.indexOf(0)<0)return preview(text,next<size);
        }catch(java.nio.charset.CharacterCodingException binary){/* no binary or incomplete UTF-8 preview */}
        throw new IOException("只读布局仅预览 UTF-8 文本 / Read-only layout previews UTF-8 text only");
    }

    synchronized JSONArray list(String path) throws Exception {
        JSONObject data = browse(path, false);
        JSONArray entries = data.getJSONArray("entries");
        if (entries.length() > MAX_ITEMS) throw new IOException("目录过大");
        for (int i = 0; i < entries.length(); i++) {
            JSONObject entry = entries.getJSONObject(i);
            String name = entry.getString("name");
            String child = ("/".equals(path) ? "/" : path + "/") + name;
            if (!segment(name) || !child.equals(entry.optString("path", child))) {
                throw new IOException("中继返回了无效的目录项");
            }
            entry.put("path", child);
            if (entry.has("access_url") && !managementLink(entry.optString("access_url"), false)) {
                entry.remove("access_url");
            }
        }
        return entries;
    }

    synchronized String read(String path) throws Exception {
        JSONObject data = browse(path, true);
        if (!(data.opt("text") instanceof String)) throw new IOException("无法预览二进制文件");
        return preview(data.getString("text"), !data.optBoolean("eof", true));
    }

    private static String preview(String text, boolean more) {
        if (text.length() <= PREVIEW && !more) return text;
        int end = Math.min(PREVIEW, text.length());
        if (end > 0 && Character.isHighSurrogate(text.charAt(end - 1))) end--;
        return text.substring(0, end) + "\n\n… 仅显示开头部分";
    }

    private static boolean segment(String name) {
        return !name.isEmpty() && !name.equals(".") && !name.equals("..")
                && name.indexOf('/') < 0 && name.indexOf(0) < 0;
    }

    // Replaying an expired POST could duplicate a write or a command.
    synchronized JSONObject shell(JSONObject args) throws Exception {
        requireFilesystem();
        return post("tools/call",new JSONObject().put("name","shell").put("arguments",args));
    }

    // Opt in only for interactive calls. Older relays ignore this display preference.
    synchronized JSONObject terminal(JSONObject args) throws Exception {
        requireFilesystem();
        JSONObject params = new JSONObject().put("name", "shell").put("arguments", args)
                .put("_meta", new JSONObject().put(TerminalOutput.FORMAT, "text"));
        return post("tools/call", params);
    }

    private void requireFilesystem() throws Exception {
        JSONArray tools = tools();
        boolean shell = false;
        for (int i = 0; i < tools.length(); i++) {
            if ("shell".equals(tools.getJSONObject(i).optString("name"))) shell = true;
        }
        String server = initialize().getJSONObject("serverInfo").optString("name");
        if (!shell || !("ssmcp-filesystem".equals(server) || "ssmcpd".equals(server)
                || "ssmcp".equals(server))) throw new IOException("此中继未提供 SSMCP 文件浏览");
    }

    private JSONObject browse(String path, boolean read) throws Exception {
        if (path == null || !path.startsWith("/") || path.length() > 4096) throw new IOException("无效路径");
        if (!path.equals("/")) {
            for (String part : path.substring(1).split("/", -1)) {
                if (!segment(part)) throw new IOException("无效路径");
            }
        }
        requireFilesystem();

        // SSMCP treats a JSON object as a single argument even for operator-bearing filenames.
        // Reading an executable shows its descriptor. Execution requires a separate user action.
        JSONObject file = new JSONObject().put("path", path);
        if (read) file.put("offset", 0).put("limit", PREVIEW).put("encoding", "text");
        String command = (read ? "read " : "ls ") + file;
        JSONObject args = new JSONObject().put("command", command);
        JSONObject result = call("tools/call", new JSONObject().put("name", "shell").put("arguments", args));
        JSONObject data = result.optJSONObject("structuredContent");
        JSONArray content = result.optJSONArray("content");
        JSONObject first = content == null ? null : content.optJSONObject(0);
        String text = first == null ? "" : first.optString("text");
        if (result.optBoolean("isError")) {
            if (data != null && "human_action_required".equals(data.optString("status"))
                    && managementLink(data.optString("url"), true)) throw new HumanAction(data.getString("url"));
            if (text.contains("UTF-8")) throw new IOException("无法预览非 UTF-8 文件");
            if (text.contains("offline")) throw new IOException("设备已离线，请刷新设备列表");
            throw new IOException("无法访问，请检查设备状态和资源权限");
        }
        if (data == null) {
            if (first == null || !(first.opt("text") instanceof String)) throw new IOException("资源响应无效");
            data = read ? new JSONObject().put("text", text).put("path", path) : parse(text);
        }
        if (!path.equals(data.optString("path"))) throw new IOException("中继返回的路径不一致");
        return data;
    }

    private JSONObject shellRequest(String command) throws JSONException {
        return new JSONObject().put("name","shell")
                .put("arguments",new JSONObject().put("command",command));
    }
    // Only create a human-reviewed draft. Never retry a potentially mutating RPC.
    synchronized JSONObject requestAccess(JSONObject item,JSONObject request) throws Exception {
        requireFilesystem();
        String path=item.getString("path");
        if(!item.optBoolean("can_manage",false) || !managementLink(item.optString("access_url"),false)
                || !"ssmcp-filesystem".equals(initialize().getJSONObject("serverInfo").optString("name"))
                || !path.startsWith("/") || !path.equals(request.getString("path")))
            throw new IOException("中继未开放此资源的权限管理");
        String kind=request.getString("kind");
        JSONObject draft=new JSONObject().put("kind",kind).put("path",path);
        switch(kind){
            case "permissions":draft.put("mode",request.getString("mode"));break;
            case "grant":
                draft.put("permissions",request.getString("permissions"))
                        .put("expires_in",request.getLong("expires_in"))
                        .put("user",request.getString("user"));
                break;
            case "revoke":draft.put("user",request.getString("user"));break;
            default:throw new IOException("不支持此类权限请求");
        }
        JSONObject help=call("tools/call",shellRequest("help"));
        JSONArray lines=help.optJSONArray("content");
        String capabilities=lines==null||lines.optJSONObject(0)==null?"":lines.optJSONObject(0).optString("text");
        if(help.optBoolean("isError")||!capabilities.contains("access JSON"))
            throw new IOException("此中继暂不支持从应用发起共享");
        JSONObject reply=post("tools/call",shellRequest("access "+draft));
        JSONObject result=reply.optJSONObject("structuredContent");
        if(result==null && !reply.optBoolean("isError")){
            JSONArray parts=reply.optJSONArray("content");
            if(parts!=null&&parts.optJSONObject(0)!=null)result=parse(parts.optJSONObject(0).optString("text"));
        }
        if(result==null||!"human_action_required".equals(result.optString("status")))
            throw new IOException("未收到确认请求，请核对连接名和管理权限");
        String id=result.optString("action_id"),url=result.optString("url");
        if(!id.matches("[0-9a-f]{32}") || !managementLink(url,true) ||
                !URI.create(url).getRawPath().endsWith("/"+id) || result.optLong("expires_at")<=System.currentTimeMillis()/1000L)
            throw new IOException("中继返回的确认链接无效或已过期");
        return result;
    }

    private boolean managementLink(String url, boolean action) {
        try {
            URI link = URI.create(url);
            return endpoint.getScheme().equalsIgnoreCase(link.getScheme())
                    && endpoint.getHost().equalsIgnoreCase(link.getHost())
                    && endpoint.getPort() == link.getPort()
                    && link.getRawUserInfo() == null && link.getRawFragment() == null
                    && link.getRawPath().matches(action
                        ? "/(?:ssmcp/)?_/actions/[A-Za-z0-9_-]+" : "/(?:ssmcp/)?_/resource");
        } catch (IllegalArgumentException bad) {
            return false;
        }
    }

    private JSONObject call(String method, JSONObject params) throws Exception {
        try {
            return post(method, params);
        } catch (Expired expired) {
            // Only read-only methods reach this point. Retry once after a lost transport session.
            clear();
            initialize();
            String feature = method.substring(0, method.indexOf('/'));
            if (!supports(feature)) throw new IOException("中继功能已变更，请刷新");
            if (method.equals("tools/call")) requireFilesystem();
            return post(method, params);
        }
    }

    private HttpURLConnection open(boolean delete) throws IOException {
        HttpURLConnection c = (HttpURLConnection) endpoint.toURL().openConnection();
        c.setInstanceFollowRedirects(false);
        c.setUseCaches(false);
        c.setConnectTimeout(delete ? 2000 : 8000);
        c.setReadTimeout(delete ? 2000 : 16000);
        c.setRequestMethod(delete ? "DELETE" : "POST");
        c.setRequestProperty("Accept", "application/json, text/event-stream");
        c.setRequestProperty("Authorization", "Bearer " + bearer);
        if(!accountIdentity.isEmpty())c.setRequestProperty(AccountIdentity.HEADER,accountIdentity);
        if (session != null) c.setRequestProperty("Mcp-Session-Id", session);
        if (version != null) c.setRequestProperty("MCP-Protocol-Version", version);
        return c;
    }

    private static String headerValue(String name) {
        if (name.matches("[ -~]+") && name.equals(name.trim())
                && !(name.startsWith("=?base64?") && name.endsWith("?="))) return name;
        return "=?base64?" + Base64.getEncoder().encodeToString(name.getBytes(StandardCharsets.UTF_8)) + "?=";
    }

    private JSONObject post(String method, JSONObject params) throws Exception {
        boolean modern = MODERN.equals(version);
        boolean probe = DISCOVER.equals(method);
        boolean notify = method.equals("notifications/initialized");
        int id = ++serial;
        if (modern) {
            JSONObject meta = params.optJSONObject("_meta");
            if (meta == null) meta = new JSONObject();
            params.put("_meta", meta.put(MCP + "protocolVersion", version)
                    .put(MCP + "clientInfo", clientInfo()).put(MCP + "clientCapabilities", new JSONObject()));
        }
        JSONObject rpc = new JSONObject().put("jsonrpc", "2.0").put("method", method).put("params", params);
        if (!notify) rpc.put("id", id);
        byte[] body = rpc.toString().getBytes(StandardCharsets.UTF_8);
        if (body.length > 1024 * 1024) throw new IOException("请求过大");
        HttpURLConnection c = open(false);
        try {
            c.setDoOutput(true);
            c.setRequestProperty("Content-Type", "application/json");
            if (modern) {
                c.setRequestProperty("Mcp-Method", method);
                if ("tools/call".equals(method)) c.setRequestProperty("Mcp-Name", headerValue(params.getString("name")));
                if ("resources/read".equals(method)) c.setRequestProperty("Mcp-Name", headerValue(params.getString("uri")));
            }
            c.setFixedLengthStreamingMode(body.length);
            try (OutputStream stream = c.getOutputStream()) { stream.write(body); }
            int status = c.getResponseCode();
            if (status == 401) throw new Unauthorized();
            if (status == 402) throw new IOException("中继流量额度不足");
            if (status == 403) throw new Denied();
            if (status == 404 && session != null) throw new Expired();
            if (status == 503) throw new Unavailable();
            boolean refused = probe && (status == 400 || status == 404 || status == 405);
            if (!refused && (status < 200 || status >= 300)) throw new IOException("中继请求失败 · HTTP " + status);
            if (notify) return null;
            if (method.equals("initialize")) {
                String value = c.getHeaderField("Mcp-Session-Id");
                if (value != null && !value.matches("[!-~]{1,4096}")) throw new IOException("会话标识无效");
                session = value;
            }
            String type = c.getContentType();
            boolean sse = type != null && type.toLowerCase(Locale.ROOT).startsWith("text/event-stream");
            InputStream stream = refused ? c.getErrorStream() : c.getInputStream();
            if (refused && stream == null) throw new Handshake(LEGACY[0]);
            if (stream == null) throw new IOException("中继没有返回 MCP 数据");
            JSONObject reply;
            try (BufferedReader reader = new BufferedReader(
                    new InputStreamReader(new Limited(stream), StandardCharsets.UTF_8))) {
                reply = receive(reader, sse, id);
            } catch (JSONException bad) {
                if (refused) throw new Handshake(LEGACY[0]);
                throw bad;
            }
            if ((!refused || !reply.isNull("id"))
                    && (!"2.0".equals(reply.optString("jsonrpc")) || reply.optLong("id", -1) != id)) {
                throw new IOException("MCP 响应与请求不匹配");
            }
            if (probe) {
                JSONObject error = reply.optJSONObject("error");
                int code = error == null ? 0 : error.optInt("code");
                if (code == -32020 || code == -32021) throw new IOException("中继拒绝了 MCP 请求头或客户端能力");
                if (code == -32022) {
                    JSONObject data = error.optJSONObject("data");
                    String agreed = commonVersion(data == null ? null : data.optJSONArray("supported"));
                    if (MODERN.equals(agreed)) throw new IOException("中继返回的 MCP 版本不一致");
                    throw new Handshake(agreed);
                }
                // Only discovery can switch protocols. A tool invocation is never replayed for negotiation.
                if (refused || code == -32601 || code == -32600) throw new Handshake(LEGACY[0]);
            }
            if (reply.has("error")) throw new IOException("中继未能完成 " + method);
            JSONObject result = reply.getJSONObject("result");
            if (result.has("resultType") && !"complete".equals(result.optString("resultType")))
                throw new IOException("中继尚未返回完整的 MCP 结果");
            return result;
        } catch (JSONException bad) {
            throw new IOException("MCP 响应格式无效");
        } finally {
            c.disconnect();
        }
    }

    private static JSONObject parse(String body) throws IOException {
        try {
            return new JSONObject(body);
        } catch (JSONException bad) {
            throw new IOException("中继未返回有效的 MCP 数据");
        }
    }

    private static JSONObject receive(BufferedReader reader, boolean sse, int id) throws IOException, JSONException {
        StringBuilder data = new StringBuilder();
        String line;
        while ((line = reader.readLine()) != null) {
            if (!sse) {
                data.append(line).append('\n');
            } else if (line.startsWith("data:")) {
                data.append(line.substring(line.startsWith("data: ") ? 6 : 5)).append('\n');
            } else if (line.isEmpty() && data.length() > 0) {
                JSONObject event = new JSONObject(data.toString());
                if (!event.has("method") && event.optLong("id", -1) == id) return event;
                data.setLength(0);
            }
        }
        return new JSONObject(data.toString());
    }

    // Bound decompressed bytes before readLine allocates a potentially large line.
    private static final class Limited extends FilterInputStream {
        private int remaining = MAX_REPLY;
        private final long start = System.nanoTime();
        Limited(InputStream in) { super(in); }
        private void check(int count) throws IOException {
            if (System.nanoTime() - start > 30000000000L) throw new IOException("中继响应超时");
            if (count > 0 && (remaining -= count) < 0) throw new IOException("中继返回的数据过大");
        }
        @Override public int read() throws IOException {
            int value = super.read();
            check(value < 0 ? 0 : 1);
            return value;
        }
        @Override public int read(byte[] b, int off, int len) throws IOException {
            int count = super.read(b, off, Math.min(len, remaining + 1));
            check(count);
            return count;
        }
    }

    private void clear() {
        session = null;
        version = null;
        info = null;
        toolList = null;
        fhsLayout = null;
    }

    private void release() {
        if (session != null) {
            HttpURLConnection c = null;
            try {
                c = open(true);
                c.getResponseCode();
            } catch (IOException ignored) {
                // Servers also expire idle sessions.
            } finally {
                if (c != null) c.disconnect();
            }
        }
        clear();
    }

    @Override public synchronized void close() {
        closed = true;
        release();
    }
}
